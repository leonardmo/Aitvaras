//! Screens and actions across devices (D6, D29; devices-and-sync.md,
//! "Chats across devices").
//!
//! - [`wire`]: the app messages inside the peer protocol.
//! - [`host`]: serving this device's screens and actions to paired ones.
//! - [`client`]: subscribing to another device's screens, acting there,
//!   syncing, and relaying a sign-in's browser callback.
//! - [`commands`]: commands the user runs from a chat on another device.
//! - [`join`]: letting a new device in.
//! - [`devices`]: the Devices screens.

pub(crate) mod activity;
pub(crate) mod attachments;
pub(crate) mod changes;
pub mod client;
pub(crate) mod commands;
pub mod devices;
pub mod files;
pub mod group;
pub mod host;
pub(crate) mod jobs;
pub mod join;
pub mod keys;
pub(crate) mod models;
pub(crate) mod news;
pub(crate) mod outbox;
pub(crate) mod rekey;
pub mod wire;

use std::sync::Arc;

use aitvaras_mesh::{DeviceId, DeviceIdentity, MemoryMesh, Mesh, MeshError, PairingLink, QuicMesh};
use aitvaras_peer::AppHandler;
use async_trait::async_trait;

use crate::remote::client::RemoteClient;
use crate::remote::host::ScreenHost;
use crate::remote::wire::{AppMessage, Reply};

/// The mesh as the core uses it: calls, plus pairing and unpairing.
#[async_trait]
pub trait Network: Mesh {
    /// Pairs with the device that showed `link` (D9).
    async fn pair(&self, link: &PairingLink) -> Result<(), MeshError>;
    /// Stops trusting `id` and drops its connections.
    fn revoke(&self, id: &DeviceId);
    /// Stops trusting `id` for good: no pairing brings its key back.
    fn remove(&self, id: &DeviceId) {
        self.revoke(id);
    }
    /// [`Network::remove`], telling the device who removed it if it's
    /// connected. Nothing waits for that.
    fn dismiss(&self, id: &DeviceId, _by: &str) {
        self.remove(id);
    }
    /// What the last device to dismiss this one said.
    fn farewells(&self) -> Option<tokio::sync::watch::Receiver<aitvaras_mesh::Farewell>> {
        None
    }
    /// From now on a pairing only lets a key wait, until it is pinned.
    fn hold_pairings(&self);
    /// Lets `id` connect without trusting it.
    fn wait(&self, id: DeviceId);
    /// Every device that paired and isn't trusted yet.
    fn waiting(&self) -> Vec<DeviceId>;
    /// Goes on with a new key that no other device trusts yet, trusting
    /// none of them either.
    fn replace_identity(&self, _identity: DeviceIdentity) -> Result<(), MeshError> {
        Err(MeshError::Setup("this mesh keeps its key".into()))
    }
    /// Trusts `id`, unless it was removed for good (D9): a device paired
    /// with any of the user's devices.
    fn pin(&self, id: DeviceId);
    /// Every device trusted now.
    fn pinned(&self) -> Vec<DeviceId>;
    /// Where other devices can reach this one; empty when it doesn't
    /// listen.
    fn listen_addrs(&self) -> Vec<std::net::SocketAddr> {
        Vec::new()
    }
    /// Whether this device listens only while it needs to (a Mac, D9);
    /// then [`Network::set_listening`] decides.
    fn listens_on_demand(&self) -> bool {
        false
    }
    /// The port others are told; `None` for a mesh without one.
    fn port(&self) -> Option<u16> {
        None
    }
    /// Whether the port was given for this run and stays.
    fn has_fixed_port(&self) -> bool {
        false
    }
    /// The one address it was started on, when not every network.
    fn bound_to(&self) -> Option<std::net::IpAddr> {
        None
    }
    /// Answers only on these addresses of this device; empty for all.
    fn set_reach(&self, _only: Vec<std::net::IpAddr>) {}
    /// Answers on `port` too, and tells the others that one from now on.
    fn set_port(&self, _port: u16) -> Result<(), MeshError> {
        Ok(())
    }
    fn set_listening(&self, _listen: bool) -> Result<(), MeshError> {
        Err(MeshError::Setup("listening is fixed for this mesh".into()))
    }
    /// Opens the pairing window (ten minutes, one use).
    fn open_pairing(&self) -> Result<PairingLink, MeshError>;
    fn close_pairing(&self);
    /// When the open pairing window ends; `None` once it was used or
    /// closed.
    fn pairing_window(&self) -> tokio::sync::watch::Receiver<Option<tokio::time::Instant>>;
    /// Remembers where `id` can be reached.
    fn set_addrs(&self, id: DeviceId, addrs: Vec<std::net::SocketAddr>);
    /// Closes every connection and stops answering, so other devices see
    /// this one leave at once.
    async fn close(&self) {}
}

#[async_trait]
impl Network for QuicMesh {
    async fn pair(&self, link: &PairingLink) -> Result<(), MeshError> {
        QuicMesh::pair(self, link).await
    }
    fn revoke(&self, id: &DeviceId) {
        QuicMesh::revoke(self, id);
    }
    fn remove(&self, id: &DeviceId) {
        QuicMesh::remove(self, id);
    }
    fn replace_identity(&self, identity: DeviceIdentity) -> Result<(), MeshError> {
        QuicMesh::replace_identity(self, identity)
    }
    fn dismiss(&self, id: &DeviceId, by: &str) {
        QuicMesh::dismiss(self, id, by);
    }
    fn farewells(&self) -> Option<tokio::sync::watch::Receiver<aitvaras_mesh::Farewell>> {
        Some(QuicMesh::farewells(self))
    }
    fn hold_pairings(&self) {
        self.trust().hold_pairings();
    }
    fn wait(&self, id: DeviceId) {
        self.trust().wait(id);
    }
    fn waiting(&self) -> Vec<DeviceId> {
        self.trust().waiting()
    }
    fn pin(&self, id: DeviceId) {
        self.trust().pin(id);
    }
    fn pinned(&self) -> Vec<DeviceId> {
        self.trust().pinned()
    }
    fn listen_addrs(&self) -> Vec<std::net::SocketAddr> {
        if self.is_listening() {
            self.reachable_addrs().unwrap_or_default()
        } else {
            Vec::new()
        }
    }
    fn port(&self) -> Option<u16> {
        QuicMesh::port(self).ok()
    }
    fn has_fixed_port(&self) -> bool {
        QuicMesh::has_fixed_port(self)
    }
    fn bound_to(&self) -> Option<std::net::IpAddr> {
        QuicMesh::bound_to(self)
    }
    fn set_reach(&self, only: Vec<std::net::IpAddr>) {
        QuicMesh::set_reach(self, only);
    }
    fn set_port(&self, port: u16) -> Result<(), MeshError> {
        QuicMesh::set_port(self, port)
    }
    fn listens_on_demand(&self) -> bool {
        QuicMesh::listens_on_demand(self)
    }
    fn set_listening(&self, listen: bool) -> Result<(), MeshError> {
        QuicMesh::set_listening(self, listen)
    }
    fn open_pairing(&self) -> Result<PairingLink, MeshError> {
        Ok(QuicMesh::open_pairing(self, self.reachable_addrs()?))
    }
    fn close_pairing(&self) {
        QuicMesh::close_pairing(self);
    }
    fn pairing_window(&self) -> tokio::sync::watch::Receiver<Option<tokio::time::Instant>> {
        QuicMesh::pairing_window(self)
    }
    fn set_addrs(&self, id: DeviceId, addrs: Vec<std::net::SocketAddr>) {
        self.set_peer_addrs(id, addrs);
    }
    async fn close(&self) {
        QuicMesh::close(self).await;
    }
}

#[async_trait]
impl Network for MemoryMesh {
    async fn pair(&self, link: &PairingLink) -> Result<(), MeshError> {
        MemoryMesh::pair(self, link).await
    }
    fn revoke(&self, id: &DeviceId) {
        self.trust().revoke(id);
    }
    fn remove(&self, id: &DeviceId) {
        self.trust().remove(id);
    }
    fn replace_identity(&self, identity: DeviceIdentity) -> Result<(), MeshError> {
        MemoryMesh::replace_identity(self, identity);
        Ok(())
    }
    fn dismiss(&self, id: &DeviceId, by: &str) {
        MemoryMesh::dismiss(self, id, by);
    }
    fn farewells(&self) -> Option<tokio::sync::watch::Receiver<aitvaras_mesh::Farewell>> {
        Some(MemoryMesh::farewells(self))
    }
    fn hold_pairings(&self) {
        self.trust().hold_pairings();
    }
    fn wait(&self, id: DeviceId) {
        self.trust().wait(id);
    }
    fn waiting(&self) -> Vec<DeviceId> {
        self.trust().waiting()
    }
    fn pin(&self, id: DeviceId) {
        self.trust().pin(id);
    }
    fn pinned(&self) -> Vec<DeviceId> {
        self.trust().pinned()
    }
    fn open_pairing(&self) -> Result<PairingLink, MeshError> {
        Ok(MemoryMesh::open_pairing(self))
    }
    fn close_pairing(&self) {
        MemoryMesh::close_pairing(self);
    }
    fn pairing_window(&self) -> tokio::sync::watch::Receiver<Option<tokio::time::Instant>> {
        MemoryMesh::pairing_window(self)
    }
    fn set_addrs(&self, _id: DeviceId, _addrs: Vec<std::net::SocketAddr>) {}
}

/// The answer to a message this version doesn't know. Never changed: a newer
/// device reads it.
const UNKNOWN_MESSAGE: &str = "malformed app message";

/// Hands app messages to the host (requests from other devices) or the
/// client (batches for this device's remote subscriptions).
#[derive(Debug)]
pub(crate) struct AppRouter {
    pub(crate) host: Option<Arc<ScreenHost>>,
    pub(crate) client: Arc<RemoteClient>,
    pub(crate) mover: Arc<crate::moves::Mover>,
    pub(crate) mirrorer: Arc<crate::mirrors::Mirrorer>,
}

impl AppRouter {
    /// Whether `from` may use this device now. Nobody can use a phone.
    async fn may_use(&self, from: DeviceId) -> bool {
        self.host.is_some() && crate::access::may_use(self.client.store(), from).await
    }
}

#[async_trait]
impl AppHandler for AppRouter {
    async fn handle(
        &self,
        from: DeviceId,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let message: AppMessage =
            serde_json::from_value(body).map_err(|_| UNKNOWN_MESSAGE.to_owned())?;
        let allows = crate::access::allows(&message);
        if !allows
            && !self.may_use(from).await
            && !match self.client.core.upgrade() {
                Some(core) => core.reports_to_creator(from, &message).await,
                None => false,
            }
        {
            let error = crate::access::not_allowed();
            return serde_json::to_value(Reply::Failed { error }).map_err(|e| e.to_string());
        }
        let reply = match message {
            m @ (AppMessage::WorkerOptions { .. }
            | AppMessage::OfferWorker { .. }
            | AppMessage::ClaimWorker { .. }) => {
                self.client
                    .core
                    .upgrade()
                    .ok_or("closing")?
                    .serve_workers(from, m)
                    .await?
            }
            AppMessage::Subchat { word } => {
                self.client
                    .core
                    .upgrade()
                    .ok_or("closing")?
                    .serve_subchat(from, word)
                    .await
            }
            AppMessage::ChatAddress { project, chat } => {
                self.client
                    .core
                    .upgrade()
                    .ok_or("closing")?
                    .chat_address(from, project, chat)
                    .await?
            }
            AppMessage::OfferMail { offer, nonce } => {
                self.client
                    .core
                    .upgrade()
                    .ok_or("closing")?
                    .accept_mail(Some(from), offer, nonce, false)
                    .await?
            }
            AppMessage::OfferRestrictedMail { offer, nonce } => {
                self.client
                    .core
                    .upgrade()
                    .ok_or("closing")?
                    .accept_mail(Some(from), offer, nonce, true)
                    .await?
            }
            AppMessage::FetchMail { offer, nonce } => {
                self.client
                    .core
                    .upgrade()
                    .ok_or("closing")?
                    .fetch_mail(from, offer, nonce)
                    .await?
            }
            AppMessage::ProjectHistory {
                project,
                caller,
                request,
                restricted,
            } => {
                let core = self.client.core.upgrade().ok_or("device shutting down")?;
                core.serve_history(from, project, caller, request, restricted)
                    .await?
            }
            AppMessage::ProjectPresence { project } => {
                let core = self.client.core.upgrade().ok_or("device shutting down")?;
                core.serve_presence(from, project)
                    .await
                    .map_err(|_| "presence unavailable".to_owned())?
            }
            AppMessage::SomeoneThere => {
                let core = self.client.core.upgrade().ok_or("closing")?;
                core.serve_someone_there(from).await
            }
            AppMessage::UserThere => {
                let core = self.client.core.upgrade().ok_or("closing")?;
                core.serve_user_there(from)
            }
            AppMessage::OfferFile { offer } => {
                let core = self.client.core.upgrade().ok_or("closing")?;
                match core.receive_file(from, offer).await {
                    Ok(reply) => reply,
                    Err(error) => Reply::Failed { error },
                }
            }
            AppMessage::FileChunk { id, offset } => {
                let core = self.client.core.upgrade().ok_or("closing")?;
                match core.sent_file_chunk(from, id, offset).await {
                    Ok(reply) => reply,
                    Err(error) => Reply::Failed { error },
                }
            }
            m @ (AppMessage::Batch { .. } | AppMessage::Ended { .. } | AppMessage::OpsChanged) => {
                self.client.receive(from, m)?
            }
            AppMessage::StagedAttachmentChunk {
                transfer,
                attachment,
                offset,
            } => {
                match self
                    .client
                    .attachment_chunk(from, transfer, attachment, offset)
                    .await
                {
                    Ok(reply) => reply,
                    Err(error) => Reply::Failed { error },
                }
            }
            AppMessage::ChatAttachment { request } if request.mirror => {
                match self.mirrorer.attachment(from, request).await {
                    Ok(reply) => reply,
                    Err(error) => Reply::Failed { error },
                }
            }
            m @ (AppMessage::MoveCheck { .. }
            | AppMessage::MoveOffer { .. }
            | AppMessage::PausedMoveOffer { .. }
            | AppMessage::RestrictedMoveOffer { .. }
            | AppMessage::CodeWanted { .. }
            | AppMessage::FilesWanted { .. }
            | AppMessage::MoveFetch { .. }
            | AppMessage::MoveReady { .. }
            | AppMessage::MoveFailed { .. }
            | AppMessage::MoveOutcome { .. }) => match self.mover.handle(from, m).await {
                Ok(reply) => reply,
                Err(error) => Reply::Failed { error },
            },
            m @ (AppMessage::MirrorHeads { .. }
            | AppMessage::MirrorRows { .. }
            | AppMessage::MirrorsChanged
            | AppMessage::MirrorOwnerOnline { .. }) => match self.mirrorer.handle(from, m).await {
                Ok(reply) => reply,
                Err(error) => Reply::Failed { error },
            },
            m => match &self.host {
                Some(host) => {
                    let reply = host.handle(from, m).await?;
                    // Taken back while it subscribed: the end of what it
                    // watches came before this screen.
                    if !allows && !self.may_use(from).await {
                        host.forget(&from);
                    }
                    reply
                }
                None => return Err("this device doesn't serve screens".into()),
            },
        };
        serde_json::to_value(reply).map_err(|e| e.to_string())
    }
}
