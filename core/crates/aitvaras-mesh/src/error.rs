use crate::DeviceId;

/// Why a mesh call failed. Every variant is returned quickly: nothing in the
/// mesh waits longer than the caller's deadline.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MeshError {
    /// The device can't be reached right now (no address answered, or it
    /// failed recently and is in its back-off).
    #[error("device {0} is offline")]
    Offline(DeviceId),
    /// The device refused this one: it isn't paired there (any more).
    #[error("device {0} is not paired")]
    NotPaired(DeviceId),
    /// This device doesn't trust the other one (any more), so it asked
    /// nothing. Says nothing about how the other one stands to it.
    #[error("device {0} is not paired here")]
    NotTrusted(DeviceId),
    /// The device answered with a key that isn't the pinned one, or refused
    /// ours. Treated like an attack: no data is exchanged.
    #[error("device {0} could not be authenticated")]
    Authentication(DeviceId),
    /// The caller's deadline passed.
    #[error("the request timed out")]
    Timeout,
    /// The message is larger than [`crate::MAX_MESSAGE_BYTES`].
    #[error("message too large ({size} bytes, at most {max})")]
    TooLarge { size: usize, max: usize },
    /// The peer broke the protocol or reset the request.
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("pairing failed: {0}")]
    Pairing(#[from] PairingError),
    /// Key generation, TLS configuration or socket setup failed locally.
    #[error("local setup failed: {0}")]
    Setup(String),
    #[error("secret store: {0}")]
    SecretStore(String),
}

/// Why pairing failed. The messages are deliberately coarse: a wrong secret
/// and an expired window look the same to the joining device.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairingError {
    #[error("no pairing window is open")]
    WindowClosed,
    #[error("the pairing secret did not match")]
    WrongSecret,
    #[error("the pairing link is not valid")]
    InvalidLink,
    #[error("the other device did not prove the pairing secret")]
    ListenerNotProven,
    /// The listener knows this device's key was removed for good (D11).
    /// Said only to a device that proved the secret.
    #[error("this device was removed and needs a new key")]
    Removed,
}
