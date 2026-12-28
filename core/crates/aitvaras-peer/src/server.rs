//! Answers other peers' requests (the server side of [`crate::protocol`]).
//!
//! The sender is always the key the mesh connection proved
//! ([`aitvaras_mesh::Incoming::from`]), so an unpaired or revoked device
//! never gets here: the mesh refuses it in the handshake or drops its
//! connection. One that paired and still waits for the user's OK does, and
//! is answered only to `Hello` and `Join`: every other request is checked
//! against the devices this one accepts (D9). Side effects still pass this peer's own policy: an update
//! request becomes an approval card here, answered by a paired device.

use aitvaras_contain::Caught;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_mesh::DeviceId as MeshDeviceId;
use aitvaras_model::{ApprovalScope, CardId, CardState, InvocationId, Mode, Provenance, Trigger};
use aitvaras_policy::{DecisionError, Engine, ToolCall};
use aitvaras_store::Store;
use aitvaras_store::access;
use aitvaras_store::approvals;
use aitvaras_store::devices::{self, Standing};
use aitvaras_store::replication::{clock_off_devices, ops_missing, version_vector};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use crate::protocol::{
    Compatibility, Envelope, JoinInfo, PROTOCOL, ProtocolError, Request, Response, StatusReport,
    VersionOnly, WireOp, compatibility, vector_from_wire, vector_to_wire,
};

/// The tool an update request runs through the policy. Registered by the
/// peer that can update itself (`aitvarasd`).
pub const UPDATE_TOOL: &str = "device.update";

/// The answer to a device that is paired but may not use this one.
pub const NOT_ALLOWED: &str = "This device isn't allowed to use that one. Allow it on that \
                               device's page in Settings.";

/// Ops per sync batch before the size budget.
const BATCH_OPS: usize = 256;
/// Serialized batch size kept well under the mesh's message limit.
const BATCH_BYTES: usize = aitvaras_mesh::MAX_MESSAGE_BYTES / 2;
/// How long a `StartUpdate` waits for its card to exist.
const CARD_WAIT: Duration = Duration::from_secs(5);

/// What only the hosting app knows: its version and its status.
pub trait PeerHost: Send + Sync + fmt::Debug {
    fn app_version(&self) -> String;
    /// May block on files or the store: the server calls it off the async
    /// threads.
    fn status(&self) -> StatusReport;
}

/// Answers [`Request::App`]: screens and actions, which live above this
/// crate (`aitvaras-viewmodels`). `from` is the authenticated sender.
#[async_trait::async_trait]
pub trait AppHandler: Send + Sync + fmt::Debug {
    async fn handle(
        &self,
        from: MeshDeviceId,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, String>;
}

/// Answers [`Request::Join`], from a device that may not be accepted.
#[async_trait::async_trait]
pub trait JoinHandler: Send + Sync + fmt::Debug {
    async fn join(&self, from: MeshDeviceId, info: JoinInfo) -> Result<JoinInfo, String>;
}

pub struct PeerServer {
    store: Store,
    engine: Arc<Engine>,
    host: Arc<dyn PeerHost>,
    app: Option<Arc<dyn AppHandler>>,
    join: Option<Arc<dyn JoinHandler>>,
    usable: bool,
}

impl fmt::Debug for PeerServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerServer").finish_non_exhaustive()
    }
}

impl PeerServer {
    pub fn new(store: Store, engine: Arc<Engine>, host: Arc<dyn PeerHost>) -> Self {
        PeerServer {
            store,
            engine,
            host,
            app: None,
            join: None,
            usable: true,
        }
    }

    /// Also lets devices that paired ask to be accepted.
    #[must_use]
    pub fn with_join(mut self, join: Arc<dyn JoinHandler>) -> Self {
        self.join = Some(join);
        self
    }

    /// Also answers app messages (screens and actions) with `app`.
    #[must_use]
    pub fn with_app(mut self, app: Arc<dyn AppHandler>) -> Self {
        self.app = Some(app);
        self
    }

    /// With `false` (a phone) no device can use this one, whatever its list
    /// says (D35).
    pub fn usable(mut self, usable: bool) -> Self {
        self.usable = usable;
        self
    }

    /// Answers one request from `from`. Never panics on garbage: a body that
    /// doesn't parse gets an error reply.
    pub async fn handle(&self, from: MeshDeviceId, body: &[u8]) -> Vec<u8> {
        let response = self.respond(from, body).await;
        Envelope::new(response).encode()
    }

    async fn respond(&self, from: MeshDeviceId, body: &[u8]) -> Response {
        let Ok(version) = serde_json::from_slice::<VersionOnly>(body) else {
            return error("not a peer message");
        };
        let compat = compatibility(PROTOCOL, version.protocol);
        let request = match serde_json::from_slice::<Envelope<Request>>(body) {
            Ok(envelope) => envelope.body,
            Err(_) if compat == Compatibility::UpdateNeeded => {
                return Response::UpdateNeeded { protocol: PROTOCOL };
            }
            Err(_) => return error("malformed request"),
        };
        if compat == Compatibility::UpdateNeeded && !matches!(request, Request::Hello { .. }) {
            return Response::UpdateNeeded { protocol: PROTOCOL };
        }
        if !matches!(request, Request::Hello { .. } | Request::Join(_)) {
            let (store, id) = (self.store.clone(), from.to_hex());
            match blocking(move || store.read(|conn| devices::standing(conn, &id))).await {
                Ok(Standing::Paired) => {}
                Ok(_) => return Response::NotAccepted,
                Err(e) => return error(&e.to_string()),
            }
        }
        let result = match request {
            Request::Hello { .. } => Ok(Response::Hello {
                app_version: self.host.app_version(),
                // Seen from the caller: our version relative to theirs.
                compatibility: compatibility(version.protocol, PROTOCOL),
            }),
            Request::SyncPull { vector } => self.pull(&vector).await,
            Request::SyncPush { ops } => self.push(ops).await,
            Request::Status => self.status(from).await.map(Response::Status),
            // Both run something here, or let it run (D35).
            Request::StartUpdate | Request::Decide { .. } if !self.may_use(from).await => {
                Err(ProtocolError::Remote(NOT_ALLOWED.into()))
            }
            Request::StartUpdate => self.start_update(from).await,
            Request::Decide { card, approve } => self.decide(from, CardId(card), approve).await,
            Request::Join(info) => match &self.join {
                Some(join) => join
                    .join(from, info)
                    .await
                    .map(Response::Join)
                    .map_err(ProtocolError::Remote),
                None => Ok(Response::NotAccepted),
            },
            Request::App { body } => match &self.app {
                Some(app) => app
                    .handle(from, body)
                    .await
                    .map(|body| Response::App { body })
                    .map_err(ProtocolError::Remote),
                None => Err(ProtocolError::Remote(
                    "this device doesn't offer screens".into(),
                )),
            },
        };
        result.unwrap_or_else(|e| error(&e.to_string()))
    }

    /// Whether the user lets `from` use this device; unreadable is a no.
    async fn may_use(&self, from: MeshDeviceId) -> bool {
        if !self.usable {
            return false;
        }
        let (store, id) = (self.store.clone(), from.to_hex());
        blocking(move || store.read(|conn| access::may_use(conn, &id)))
            .await
            .unwrap_or(false)
    }

    async fn status(&self, from: MeshDeviceId) -> Result<StatusReport, ProtocolError> {
        self.store.retry_sync_quarantine().await?;
        let store = self.store.clone();
        let host = self.host.clone();
        // The host may probe files or read the store for its report.
        let (authors, mut report) =
            blocking(move || Ok((store.read(clock_off_devices)?, host.status()))).await?;
        report.app_version = self.host.app_version();
        report.os = Some(crate::protocol::os_name().to_owned());
        report.sync_device = Some(self.store.device_hex());
        let may_use = self.may_use(from).await;
        report.may_use = Some(may_use);
        if !may_use {
            // What could run here says nothing to a device that may not.
            report.tools.clear();
        }
        report.clock_off_devices = authors
            .into_iter()
            .map(|device| format!("{:032x}", device.0))
            .collect();
        Ok(report)
    }

    async fn pull(
        &self,
        vector: &[crate::protocol::WireTimestamp],
    ) -> Result<Response, ProtocolError> {
        let theirs = vector_from_wire(vector)?;
        self.store.retry_sync_quarantine().await?;
        let store = self.store.clone();
        let (ops, more, ours) = blocking(move || {
            store.read(|conn| {
                let (ops, more) = ops_missing(conn, &theirs, BATCH_OPS)?;
                Ok((ops, more, version_vector(conn)?))
            })
        })
        .await?;
        let mut wire = Vec::with_capacity(ops.len());
        let mut size = 0;
        let mut more = more;
        for op in &ops {
            let w = WireOp::from(op);
            size += serde_json::to_vec(&w).map(|b| b.len()).unwrap_or(0);
            // Always send at least one op, so a big one can't stall sync.
            if size > BATCH_BYTES && !wire.is_empty() {
                more = true;
                break;
            }
            wire.push(w);
        }
        Ok(Response::SyncBatch {
            ops: wire,
            more,
            vector: vector_to_wire(&ours),
        })
    }

    async fn push(&self, wire: Vec<WireOp>) -> Result<Response, ProtocolError> {
        let ops = wire
            .iter()
            .map(TryInto::try_into)
            .collect::<Result<Vec<_>, _>>()?;
        let applied = self.store.write(move |ctx| ctx.merge_remote(&ops)).await?;
        Ok(Response::Pushed { applied })
    }

    /// Runs the update tool through the policy in the background and
    /// answers with its card once it exists. The tool itself runs only
    /// after a paired device approves that card.
    async fn start_update(&self, from: MeshDeviceId) -> Result<Response, ProtocolError> {
        let invocation = InvocationId::new(self.store.ids().as_ref());
        let call = ToolCall {
            tool: UPDATE_TOOL.to_owned(),
            input: json!({}),
            project: None,
            provenance: Provenance {
                input: Some(format!("request from device {}", short(&from))),
                trigger: Trigger::User,
                ..Provenance::default()
            },
            // The executing peer picks the mode, never the caller: an
            // update always asks (`confirmable` in Ask).
            chat_mode: false,
            mode: Mode::Ask,
        };
        let mut changes = self.store.subscribe();
        let engine = self.engine.clone();
        let task = tokio::spawn(async move { engine.invoke(invocation, call).await });

        let deadline = tokio::time::Instant::now() + CARD_WAIT;
        loop {
            let store = self.store.clone();
            let card =
                blocking(move || store.read(|conn| approvals::by_invocation(conn, invocation)))
                    .await?;
            if let Some(card) = card {
                return Ok(Response::CardCreated { card: card.id.0 });
            }
            if task.is_finished() {
                return Err(ProtocolError::Remote(match task.await {
                    Ok(Ok(result)) => result.message_for_agent(),
                    Ok(Err(e)) => e.to_string(),
                    Err(e) => Caught::from(e).to_string(),
                }));
            }
            match tokio::time::timeout_at(deadline, changes.recv()).await {
                Ok(Ok(_) | Err(RecvError::Lagged(_))) => {}
                Ok(Err(RecvError::Closed)) | Err(_) => {
                    return Err(ProtocolError::Remote("no approval card appeared".into()));
                }
            }
        }
    }

    async fn decide(
        &self,
        from: MeshDeviceId,
        card: CardId,
        approve: bool,
    ) -> Result<Response, ProtocolError> {
        let reason = format!("denied on device {}", short(&from));
        let result = if approve {
            self.engine.approve(card, ApprovalScope::Once).await
        } else {
            self.engine.deny(card, Some(reason)).await
        };
        match result {
            Ok(()) => Ok(Response::Decided),
            Err(DecisionError::AlreadyDecided(state)) => Err(ProtocolError::Remote(format!(
                "this card was already answered ({})",
                state_name(&state)
            ))),
            Err(e) => Err(ProtocolError::Remote(e.to_string())),
        }
    }
}

fn state_name(state: &CardState) -> &'static str {
    match state {
        CardState::Pending => "pending",
        CardState::Approved { .. } => "approved",
        CardState::Denied { .. } => "denied",
        CardState::Cancelled => "cancelled",
        CardState::Interrupted => "interrupted",
        CardState::Expired => "expired",
    }
}

fn short(id: &MeshDeviceId) -> String {
    id.to_hex().chars().take(12).collect()
}

fn error(message: &str) -> Response {
    Response::Error {
        message: message.to_owned(),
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
