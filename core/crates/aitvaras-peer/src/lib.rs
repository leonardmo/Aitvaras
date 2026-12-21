//! What peers say to each other over the mesh (D8, D9).
//!
//! - [`protocol`]: the messages, with a protocol version on every request
//!   and a `Hello` exchange first (D9, "Versions").
//! - [`server`]: answers requests: op-log replication, status, and remote
//!   calls, which pass this peer's own policy (D14).
//! - [`client`]: the calling side, used by apps and tests.
//!
//! The mesh authenticates every sender ([`aitvaras_mesh::Incoming::from`]);
//! nothing in a message body is trusted as identity.

pub mod book;
pub mod client;
pub mod protocol;
pub mod server;

pub use book::{Peers, write_atomic};
pub use client::{PeerClient, SyncSummary};
pub use protocol::{
    Compatibility, JoinInfo, PROTOCOL, ProtocolError, ProtocolVersion, StatusReport, ToolModel,
    ToolProbe, UpdateStatus, compatibility,
};
pub use server::{AppHandler, JoinHandler, NOT_ALLOWED, PeerHost, PeerServer, UPDATE_TOOL};
