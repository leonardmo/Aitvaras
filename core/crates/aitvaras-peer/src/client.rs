//! Calls another peer (the client side of [`crate::protocol`]).

use aitvaras_contain::Caught;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_mesh::{DeviceId as MeshDeviceId, Mesh, VersionCheck};
use aitvaras_store::Store;
use aitvaras_store::ops::Op;
use aitvaras_store::replication::{observe, ops_missing, version_vector};
use uuid::Uuid;

use crate::protocol::{
    Compatibility, Envelope, JoinInfo, PROTOCOL, ProtocolError, ProtocolVersion, Request, Response,
    StatusReport, WireOp, compatibility, vector_from_wire, vector_to_wire,
};

/// Ops per push.
const PUSH_OPS: usize = 256;

/// What one [`PeerClient::sync`] moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncSummary {
    /// Ops received that changed a register here.
    pub pulled: usize,
    /// Ops sent beyond the other peer’s advertised version vector.
    pub pushed: usize,
}

pub struct PeerClient {
    mesh: Arc<dyn Mesh>,
    to: MeshDeviceId,
    deadline: Duration,
}

impl fmt::Debug for PeerClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerClient").field("to", &self.to).finish()
    }
}

impl PeerClient {
    pub fn new(mesh: Arc<dyn Mesh>, to: MeshDeviceId, deadline: Duration) -> Self {
        PeerClient { mesh, to, deadline }
    }

    /// Sends `request`, after making sure that the other device's version
    /// fits: one with another major version gets nothing but the `Hello`.
    async fn call(&self, request: Request) -> Result<Response, ProtocolError> {
        if !self.mesh.is_checked(&self.to) {
            let (_, compat, theirs) = self.greet("").await?;
            if compat == Compatibility::UpdateNeeded {
                return Err(ProtocolError::UpdateNeeded(theirs));
            }
        }
        self.exchange(request)
            .await
            .map(|(response, _, _)| response)
    }

    async fn exchange(
        &self,
        request: Request,
    ) -> Result<(Response, ProtocolVersion, VersionCheck), ProtocolError> {
        let (reply, check) = self
            .mesh
            .request_with_check(self.to, Envelope::new(request).encode(), self.deadline)
            .await?;
        let envelope: Envelope<Response> =
            serde_json::from_slice(&reply).map_err(|_| ProtocolError::Malformed("reply".into()))?;
        match envelope.body {
            Response::UpdateNeeded { protocol } => Err(ProtocolError::UpdateNeeded(protocol)),
            Response::NotAccepted => Err(ProtocolError::NotAccepted),
            Response::Error { message } => Err(ProtocolError::Remote(message)),
            other => Ok((other, envelope.protocol, check)),
        }
    }

    async fn greet(
        &self,
        app_version: &str,
    ) -> Result<(String, Compatibility, ProtocolVersion), ProtocolError> {
        let hello = Request::Hello {
            app_version: app_version.to_owned(),
        };
        let (Response::Hello { app_version, .. }, theirs, check) = self.exchange(hello).await?
        else {
            return Err(ProtocolError::Unexpected);
        };
        // Judged here, not by what the other device says.
        let compat = compatibility(PROTOCOL, theirs);
        if compat != Compatibility::UpdateNeeded {
            check.mark();
        }
        Ok((app_version, compat, theirs))
    }

    /// [`PeerClient::hello`] with the other side's protocol, which says
    /// which side is older when the major versions differ.
    pub async fn hello_with_protocol(
        &self,
        app_version: &str,
    ) -> Result<(String, Compatibility, ProtocolVersion), ProtocolError> {
        self.greet(app_version).await
    }

    /// Exchanges versions. Call first on a new connection.
    pub async fn hello(&self, app_version: &str) -> Result<(String, Compatibility), ProtocolError> {
        let (version, compat, _) = self.greet(app_version).await?;
        Ok((version, compat))
    }

    /// Tells the other device where this one stands with it, and hears the
    /// same from it.
    pub async fn join(&self, info: JoinInfo) -> Result<JoinInfo, ProtocolError> {
        match self.call(Request::Join(info)).await? {
            Response::Join(info) => Ok(info),
            _ => Err(ProtocolError::Unexpected),
        }
    }

    pub async fn status(&self) -> Result<StatusReport, ProtocolError> {
        match self.call(Request::Status).await? {
            Response::Status(report) => Ok(report),
            _ => Err(ProtocolError::Unexpected),
        }
    }

    /// Asks the other peer to update itself; returns the approval card that
    /// now waits there.
    pub async fn start_update(&self) -> Result<Uuid, ProtocolError> {
        match self.call(Request::StartUpdate).await? {
            Response::CardCreated { card } => Ok(card),
            _ => Err(ProtocolError::Unexpected),
        }
    }

    pub async fn decide(&self, card: Uuid, approve: bool) -> Result<(), ProtocolError> {
        match self.call(Request::Decide { card, approve }).await? {
            Response::Decided => Ok(()),
            _ => Err(ProtocolError::Unexpected),
        }
    }

    /// Sends an app message (a screen request or an action) and returns
    /// the answer's body.
    pub async fn app(&self, body: serde_json::Value) -> Result<serde_json::Value, ProtocolError> {
        match self.call(Request::App { body }).await? {
            Response::App { body } => Ok(body),
            _ => Err(ProtocolError::Unexpected),
        }
    }

    /// Pulls what this store lacks, then pushes what the other peer lacks.
    pub async fn sync(&self, store: &Store) -> Result<SyncSummary, ProtocolError> {
        let mut summary = SyncSummary::default();
        store.retry_sync_quarantine().await?;
        let reader = store.clone();
        let mut ours = blocking(move || reader.read(version_vector)).await?;
        let theirs = loop {
            let Response::SyncBatch { ops, more, vector } = self
                .call(Request::SyncPull {
                    vector: vector_to_wire(&ours),
                })
                .await?
            else {
                return Err(ProtocolError::Unexpected);
            };
            let ops = ops
                .iter()
                .map(Op::try_from)
                .collect::<Result<Vec<_>, _>>()?;
            if !ops.is_empty() {
                // This cursor is only for pagination. The write must
                // succeed before the next request can use it.
                observe(&mut ours, &ops);
                summary.pulled += store.write(move |ctx| ctx.merge_remote(&ops)).await?;
            }
            if !more {
                break vector_from_wire(&vector)?;
            }
        };

        let mut theirs = theirs;
        loop {
            let reader = store.clone();
            let known = theirs.clone();
            let (ops, more) =
                blocking(move || reader.read(|conn| ops_missing(conn, &known, PUSH_OPS))).await?;
            if ops.is_empty() {
                break;
            }
            observe(&mut theirs, &ops);
            let wire: Vec<WireOp> = ops.iter().map(WireOp::from).collect();
            summary.pushed += wire.len();
            let Response::Pushed { .. } = self.call(Request::SyncPush { ops: wire }).await? else {
                return Err(ProtocolError::Unexpected);
            };
            if !more {
                break;
            }
        }
        Ok(summary)
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, aitvaras_store::StoreError> + Send + 'static,
) -> Result<T, ProtocolError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ProtocolError::Remote(Caught::from(e).to_string()))?
        .map_err(ProtocolError::from)
}
