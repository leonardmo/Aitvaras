//! The messages peers exchange over the mesh, as JSON.
//!
//! Every request travels in an [`Envelope`] with the sender's protocol
//! version, and the first request on a connection is [`Request::Hello`],
//! which answers with the other side's version (D9, "Versions"). A peer
//! whose major version differs gets [`Response::UpdateNeeded`] for
//! everything else, and nothing else is sent to it, so it syncs nothing.
//!
//! A device the receiver doesn't accept yet gets an answer to `Hello` and
//! [`Request::Join`] only (D9).

use aitvaras_store::StoreError;
use aitvaras_store::accepted::{Accepted, DeviceRole, Signed};
use aitvaras_store::ops::{EntityKind, Op};
use aitvaras_store::replication::VersionVector;
use aitvaras_sync::{DeviceId, Timestamp};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// This build's peer protocol. Major changes break compatibility (no sync,
/// "update needed"); minor changes only add things the other side may
/// ignore ("update available" on the older side).
///
/// 2.0: a device is accepted through signed records only. One on 1.x would
/// still trust whatever the list of devices says. It has all of 1.7 too
/// (actions that name a model).
pub const PROTOCOL: ProtocolVersion = ProtocolVersion { major: 2, minor: 0 };

/// This build's operating system as people name it.
pub fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "android" => "Android",
        "ios" => "iOS",
        "windows" => "Windows",
        other => other,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProtocolVersion {
    pub major: u32,
    pub minor: u32,
}

/// How two peers relate, seen from the local one (D9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Compatibility {
    Same,
    /// Same major; the other side is newer, so this one shows "update
    /// available".
    UpdateAvailable,
    /// Same major; the other side is older (it shows "update available").
    OtherIsOlder,
    /// Different major: connect only to say so, sync nothing.
    UpdateNeeded,
}

pub fn compatibility(local: ProtocolVersion, remote: ProtocolVersion) -> Compatibility {
    if local.major != remote.major {
        Compatibility::UpdateNeeded
    } else if remote.minor > local.minor {
        Compatibility::UpdateAvailable
    } else if remote.minor < local.minor {
        Compatibility::OtherIsOlder
    } else {
        Compatibility::Same
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope<T> {
    pub protocol: ProtocolVersion,
    pub body: T,
}

impl<T: Serialize> Envelope<T> {
    pub fn new(body: T) -> Self {
        Envelope {
            protocol: PROTOCOL,
            body,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }
}

/// Only the protocol field, so a message from a newer major version can
/// still be answered with "update needed" even if its body doesn't parse.
#[derive(Deserialize)]
pub(crate) struct VersionOnly {
    pub protocol: ProtocolVersion,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Request {
    /// The first request on a connection: who is there, at which version.
    Hello { app_version: String },
    /// "These are the newest ops I have per author; send what I lack."
    SyncPull { vector: Vec<WireTimestamp> },
    /// Ops the receiver lacks, from the sender's last pull reply.
    SyncPush { ops: Vec<WireOp> },
    /// The receiving peer's status for the Devices page.
    Status,
    /// Asks the receiving peer to update itself. A `confirmable` call: it
    /// becomes an approval card on the receiving peer.
    StartUpdate,
    /// Answers an approval card on the receiving peer.
    Decide { card: Uuid, approve: bool },
    /// An app-level message: screen subscriptions, their patches and user
    /// actions (`aitvaras-viewmodels`, "remote"). Added in 1.2.
    App { body: serde_json::Value },
    /// Where the two devices stand with each other, between devices that
    /// just paired or where one waits for the user's OK.
    Join(JoinInfo),
}

/// One side of [`Request::Join`]; the answer has the other side's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinInfo {
    /// What the sender is and calls itself.
    pub role: DeviceRole,
    pub name: String,
    /// The sender accepts other devices already.
    pub grouped: bool,
    /// The sender accepts the receiver.
    pub accepts: bool,
    /// While the sender doesn't: the names of the devices where the user
    /// can say yes. Nothing else about them.
    #[serde(default)]
    pub approvers: Vec<String>,
    /// What others signed about the sender, so the receiver can check it.
    #[serde(default)]
    pub records: Vec<Signed>,
    /// What the sender signed about the receiver.
    #[serde(default)]
    pub yours: Vec<Signed>,
    /// The devices the sender accepts, for a receiver it accepts that has
    /// no group of its own.
    #[serde(default)]
    pub group: Vec<Accepted>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Response {
    Hello {
        app_version: String,
        compatibility: Compatibility,
    },
    SyncBatch {
        ops: Vec<WireOp>,
        /// More ops remain; pull again.
        more: bool,
        /// The responder's vector, so the requester can push what it lacks.
        vector: Vec<WireTimestamp>,
    },
    Pushed {
        applied: usize,
    },
    Status(StatusReport),
    /// The approval card that now waits on the receiving peer.
    CardCreated {
        card: Uuid,
    },
    Decided,
    /// The answer to [`Request::App`].
    App {
        body: serde_json::Value,
    },
    Join(JoinInfo),
    /// The receiver doesn't accept the sender (yet).
    NotAccepted,
    /// The major versions differ; nothing but `Hello` works.
    UpdateNeeded {
        protocol: ProtocolVersion,
    },
    Error {
        message: String,
    },
}

/// What the Devices page shows for a peer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusReport {
    /// What the peer calls itself (its host name), for the Devices page.
    #[serde(default)]
    pub name: String,
    pub app_version: String,
    pub schema_version: u32,
    /// This peer's author ID in the replicated operation log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_device: Option<String>,
    /// Author IDs whose operations are waiting for this peer's clock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clock_off_devices: Vec<String>,
    /// The peer's operating system, such as "macOS" or "Linux". Added in
    /// 1.3; filled in by the peer server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// Agent CLIs found on this peer, and how to install missing ones.
    pub tools: Vec<ToolProbe>,
    pub update: UpdateStatus,
    /// Whether the asking device may use this peer (D35); filled in by the
    /// peer server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_use: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolProbe {
    pub name: String,
    pub found: bool,
    /// The official install command, when missing.
    pub install: Option<String>,
    /// Where the official instructions are.
    pub docs: String,
    /// The models the CLI listed on this peer, as last read, when it is
    /// found. The receiver checks every value before showing or sending
    /// one back, and the peer checks a chosen model against its own list
    /// again (#282). Added in 1.7.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ToolModel>,
    /// The CLI's version as it prints it, from the read of `models`, so
    /// another device can tell which of two CLIs is newer (#637). An older
    /// peer sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// One model an agent CLI offers on a peer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolModel {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The effort levels it accepts, lowest first.
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
    /// The CLI's default model.
    #[serde(default)]
    pub default: bool,
    /// Listed under "More".
    #[serde(default)]
    pub more: bool,
    /// The name under which the CLI offers it as the newest of a kind
    /// (`opus`), if it does (#637). An older peer sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum UpdateStatus {
    /// Not checked yet, or no newer version.
    #[default]
    UpToDate,
    /// This install updates itself through the button (archive install).
    Available { version: String },
    /// The package manager or the image is in charge: the command to run.
    AvailableManual { version: String, command: String },
    /// This build can't update itself (no update key, unknown install).
    Unsupported { reason: String },
}

/// A timestamp on the wire. The device is hex, so JSON keeps all 128 bits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireTimestamp {
    pub wall: u64,
    pub counter: u32,
    pub device: String,
}

impl From<Timestamp> for WireTimestamp {
    fn from(ts: Timestamp) -> Self {
        WireTimestamp {
            wall: ts.wall_ms,
            counter: ts.counter,
            device: format!("{:032x}", ts.device.0),
        }
    }
}

impl TryFrom<&WireTimestamp> for Timestamp {
    type Error = ProtocolError;

    fn try_from(w: &WireTimestamp) -> Result<Self, Self::Error> {
        if w.device.len() != 32 {
            return Err(ProtocolError::Malformed("device id".into()));
        }
        let device = u128::from_str_radix(&w.device, 16)
            .map_err(|_| ProtocolError::Malformed("device id".into()))?;
        Ok(Timestamp {
            wall_ms: w.wall,
            counter: w.counter,
            device: DeviceId(device),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireOp {
    pub id: Uuid,
    pub ts: WireTimestamp,
    pub kind: String,
    pub entity: Uuid,
    pub field: String,
    pub value: serde_json::Value,
}

impl From<&Op> for WireOp {
    fn from(op: &Op) -> Self {
        WireOp {
            id: op.id,
            ts: op.ts.into(),
            kind: op.kind.as_str().to_owned(),
            entity: op.entity,
            field: op.field.clone(),
            value: op.value.clone(),
        }
    }
}

impl TryFrom<&WireOp> for Op {
    type Error = ProtocolError;

    fn try_from(w: &WireOp) -> Result<Self, Self::Error> {
        // A replicated op must fit the durable log even when it first
        // arrives too far ahead to be applied.
        if i64::try_from(w.ts.wall).is_err() {
            return Err(ProtocolError::Malformed("operation wall time".into()));
        }
        if w.field.is_empty() || w.field.len() > 64 {
            return Err(ProtocolError::Malformed("field name".into()));
        }
        Ok(Op {
            id: w.id,
            ts: (&w.ts).try_into()?,
            kind: EntityKind::parse(&w.kind)
                .map_err(|_| ProtocolError::Malformed("entity kind".into()))?,
            entity: w.entity,
            field: w.field.clone(),
            value: w.value.clone(),
        })
    }
}

pub fn vector_to_wire(vector: &VersionVector) -> Vec<WireTimestamp> {
    let mut wire: Vec<WireTimestamp> = vector.values().map(|ts| (*ts).into()).collect();
    wire.sort_by(|a, b| a.device.cmp(&b.device));
    wire
}

pub fn vector_from_wire(wire: &[WireTimestamp]) -> Result<VersionVector, ProtocolError> {
    let mut vector = VersionVector::new();
    for w in wire {
        let ts = Timestamp::try_from(w)?;
        vector.insert(ts.device, ts);
    }
    Ok(vector)
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("malformed message: {0}")]
    Malformed(String),
    #[error("the other device needs an update first (its protocol {0:?})")]
    UpdateNeeded(ProtocolVersion),
    #[error("the other device is waiting for your OK to let this one in")]
    NotAccepted,
    #[error("the other device answered: {0}")]
    Remote(String),
    #[error("unexpected answer")]
    Unexpected,
    #[error(transparent)]
    Mesh(#[from] aitvaras_mesh::MeshError),
    #[error(transparent)]
    Store(#[from] StoreError),
}
