use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::oneshot;

use crate::{DeviceId, MeshError};

/// Largest request or reply body. Bigger transfers (files) get their own
/// streamed API later.
pub const MAX_MESSAGE_BYTES: usize = 1 << 20;
/// How long connecting to a device may take before it counts as offline.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// After a failed connect, calls to that device fail at once for this long,
/// unless the device connects to us first.
pub const OFFLINE_BACKOFF: Duration = Duration::from_secs(10);

/// How the core talks to other devices. Senders are always authenticated:
/// [`Incoming::from`] is the pinned key the connection proved, never a
/// claim inside the message.
#[async_trait]
pub trait Mesh: Send + Sync + fmt::Debug {
    fn local_id(&self) -> DeviceId;

    /// Sends a request and waits for the reply, at most `deadline`.
    async fn request(
        &self,
        to: DeviceId,
        body: Vec<u8>,
        deadline: Duration,
    ) -> Result<Vec<u8>, MeshError>;

    /// Delivers a message without a reply. Returns once the other device
    /// has received it.
    async fn send(&self, to: DeviceId, body: Vec<u8>, deadline: Duration) -> Result<(), MeshError>;

    /// Signs `message` with this device's key, for data other devices pass
    /// on. `None` when this mesh has no key (some test meshes).
    fn sign(&self, message: &[u8]) -> Option<Signature> {
        let _ = message;
        None
    }
}

/// A signature by this device, with the certificate to check it against
/// the device's id ([`crate::verify`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub certificate: Vec<u8>,
    pub signature: Vec<u8>,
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
