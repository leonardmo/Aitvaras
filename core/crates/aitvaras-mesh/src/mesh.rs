use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{oneshot, watch};

use crate::{DeviceId, MeshError};

/// Largest request or reply body. Bigger transfers (files) get their own
/// streamed API later.
pub const MAX_MESSAGE_BYTES: usize = 1 << 20;
/// How long connecting to a device may take before it counts as offline.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// After a failed connect, calls to that device fail at once for this long,
/// unless the device connects to us first: a VPN on a phone that just woke
/// up needs some seconds before it passes anything.
pub const OFFLINE_BACKOFF_FIRST: Duration = Duration::from_secs(1);
/// Each further failure doubles it, up to this.
pub const OFFLINE_BACKOFF: Duration = Duration::from_secs(10);

/// How the core talks to other devices. Senders are always authenticated:
/// [`Incoming::from`] is the key the connection proved, pinned or waiting
/// ([`crate::TrustStore`]), never a claim inside the message.
#[async_trait]
pub trait Mesh: Send + Sync + fmt::Debug {
    fn local_id(&self) -> DeviceId;

    /// Sends a request and waits for the reply, at most `deadline`.
    async fn request(
        &self,
        to: DeviceId,
        body: Vec<u8>,
        deadline: Duration,
    ) -> Result<Vec<u8>, MeshError> {
        let (reply, _) = self.request_with_check(to, body, deadline).await?;
        Ok(reply)
    }

    /// Like [`Mesh::request`], and returns the note of the connection the
    /// reply came over, to mark once that reply showed that the versions
    /// fit.
    async fn request_with_check(
        &self,
        to: DeviceId,
        body: Vec<u8>,
        deadline: Duration,
    ) -> Result<(Vec<u8>, VersionCheck), MeshError>;

    /// Delivers a message without a reply. Returns once the other device
    /// has received it.
    async fn send(&self, to: DeviceId, body: Vec<u8>, deadline: Duration) -> Result<(), MeshError>;

    /// Whether the protocol version was checked on the connection to `to`
    /// that is open now ([`VersionCheck::mark`]). A new connection starts
    /// unchecked, since the other device may have been changed meanwhile.
    /// A mesh that keeps no such note is always unchecked.
    fn is_checked(&self, _to: &DeviceId) -> bool {
        false
    }

    /// This device rests (a phone whose app isn't on screen) or is in use
    /// again. Every connected device is told, and keeps the connection up
    /// with far fewer packets while it rests. An older one doesn't know
    /// this and goes on as before.
    fn set_resting(&self, _resting: bool) {}

    /// The devices that said they rest. What can wait for them should:
    /// every packet wakes a phone. A device that isn't connected is not
    /// among them.
    fn resting(&self) -> watch::Receiver<BTreeSet<DeviceId>> {
        watch::channel(BTreeSet::new()).1
    }

    /// Asks every connected device whether it's still there, and ends the
    /// connections that don't answer. For after a sleep or a change of
    /// network, when a connection can be dead without a sign of it.
    async fn check_connections(&self) {}

    /// Signs `message` with this device's key, for data other devices pass
    /// on. `None` when this mesh has no key (some test meshes).
    fn sign(&self, message: &[u8]) -> Option<Signature> {
        let _ = message;
        None
    }
}

/// One connection's note that its protocol version was checked. It belongs
/// to that connection alone: marking it says nothing about one that
/// replaced it meanwhile. Clones share the note.
#[derive(Clone, Debug, Default)]
pub struct VersionCheck(Arc<AtomicBool>);

impl VersionCheck {
    pub fn mark(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(crate) fn is_marked(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// A signature by this device, with the certificate to check it against
/// the device's id ([`crate::verify`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub certificate: Vec<u8>,
    pub signature: Vec<u8>,
}

/// What a device said when it removed this one: who removed it.
pub type Farewell = Option<Dismissal>;

/// A device's goodbye to one that was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dismissal {
    /// Who said it.
    pub from: DeviceId,
    /// The key it was meant for: this device's, then.
    pub to: DeviceId,
    /// The name of the device where the user removed it.
    pub by: String,
}

/// A message from another device. Requests must be answered with
/// [`Incoming::reply`]; dropping one resets the request on the sender's
/// side.
pub struct Incoming {
    pub from: DeviceId,
    pub body: Vec<u8>,
    pub(crate) reply: Option<oneshot::Sender<Vec<u8>>>,
}

impl Incoming {
    pub fn is_request(&self) -> bool {
        self.reply.is_some()
    }

    /// Answers a request. Does nothing for a one-way message.
    pub fn reply(self, body: Vec<u8>) {
        if let Some(tx) = self.reply {
            let _ = tx.send(body);
        }
    }
}

impl fmt::Debug for Incoming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Incoming")
            .field("from", &self.from)
            .field("bytes", &self.body.len())
            .field("request", &self.is_request())
            .finish()
    }
}

pub(crate) fn check_size(body: &[u8]) -> Result<(), MeshError> {
    if body.len() > MAX_MESSAGE_BYTES {
        Err(MeshError::TooLarge {
            size: body.len(),
            max: MAX_MESSAGE_BYTES,
        })
    } else {
        Ok(())
    }
}
