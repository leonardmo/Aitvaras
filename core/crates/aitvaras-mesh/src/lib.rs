//! Device pairing and the encrypted device mesh (D9).
//!
//! Every device has a self-signed Ed25519 certificate. Devices pin each
//! other's certificate by its SHA-256 fingerprint (the [`DeviceId`]) when they
//! pair, and from then on every connection is QUIC with mutual TLS 1.3
//! (`quinn` + `rustls` on `aws-lc-rs`, post-quantum hybrid key exchange
//! only). Nothing here implements cryptography: rustls does the handshake and
//! the signatures, aws-lc-rs the HMAC and hashing. This crate only decides
//! which keys are trusted.
//!
//! The rest of the core talks to other devices through the [`Mesh`] trait.
//! [`QuicMesh`] is the real network; [`MemoryNetwork`] is an in-process stand
//! in for tests of code built on the mesh (sync, remote capability calls).

mod addresses;
mod error;
mod id;
mod identity;
mod memory;
mod mesh;
mod offline;
mod pairing;
mod port;
mod quic;
mod secrets;
mod signing;
mod tls;
mod trust;

pub use addresses::{AddressKind, LocalAddress, local_addresses};
pub use error::{MeshError, PairingError};
pub use id::DeviceId;
pub use identity::{DeviceIdentity, Replacing};
pub use memory::{MemoryMesh, MemoryNetwork};
pub use mesh::{
    CONNECT_TIMEOUT, Dismissal, Farewell, Incoming, MAX_MESSAGE_BYTES, Mesh, OFFLINE_BACKOFF,
    OFFLINE_BACKOFF_FIRST, Signature, VersionCheck,
};
pub use pairing::{PAIRING_WINDOW, PairingLink};
pub use port::is_port_free;
pub use quic::{Pace, QuicConfig, QuicMesh, QuicStats};
pub use secrets::{FileSecretStore, MemorySecretStore, SecretStore};
pub use signing::verify;
pub use trust::TrustStore;
