//! "May use this device" (D35): which of the user's devices may run things
//! on this one. Pairing alone gives sync and chat copies.
//!
//! [`allows`] is the one place that decides what a device that may not use
//! this one can still ask: only what is listed there, and the reports of
//! workers the user started there (`Core::reports_to_creator`). Everything
//! new needs the user's yes until someone adds it.

use std::sync::Arc;

use aitvaras_mesh::DeviceId;
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_store::{Store, StoreError, access};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::remote::wire::{Action, AppMessage, ScreenSpec};

/// The policy tool that changes it.
pub const ACCESS_TOOL: &str = "device.access";

/// One of the user's other devices on a device's page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AccessRow {
    /// Its device id (hex).
    pub device: String,
    pub name: String,
    /// It may use the device whose page this is.
    pub allowed: bool,
    /// The device looking at the page may switch it on. Switching it off
    /// works from every device with a screen.
    pub can_allow: bool,
}

/// Whether a device that may not use this one gets an answer to `message`.
pub(crate) fn allows(message: &AppMessage) -> bool {
    match message {
        // Its own page here, where the switch is.
        AppMessage::Subscribe { screen, .. } => matches!(screen, ScreenSpec::Device),
        AppMessage::Unsubscribe { .. } | AppMessage::Keep { .. } => true,
        AppMessage::Action { action } => matches!(action, Action::SetAccess { .. }),
        // Answers to what this device asked: each is checked against it.
        AppMessage::Batch { .. }
        | AppMessage::Ended { .. }
        | AppMessage::StagedAttachmentChunk { .. }
        | AppMessage::MoveFetch { .. }
        | AppMessage::MoveReady { .. }
        | AppMessage::MoveFailed { .. }
        | AppMessage::MoveOutcome { .. }
        | AppMessage::ClaimWorker { .. }
        | AppMessage::FetchMail { .. } => true,
        // Only for a project the user put on that device; checked there.
        AppMessage::CodeWanted { .. } => true,
        // Sync and read-only copies.
        AppMessage::OpsChanged
        | AppMessage::MirrorHeads { .. }
        | AppMessage::MirrorRows { .. }
        | AppMessage::MirrorsChanged
        | AppMessage::MirrorOwnerOnline { .. } => true,
        AppMessage::ChatAttachment { request } => request.mirror,
        _ => false,
    }
}

pub(crate) fn not_allowed() -> CoreError {
    CoreError::NotAllowed {
        message: aitvaras_peer::NOT_ALLOWED.to_owned(),
    }
}

/// The rows as `viewer` sees them; `None` is the user at this device.
pub(crate) fn rows(
    conn: &rusqlite::Connection,
    me: &str,
    viewer: Option<&str>,
) -> Result<Vec<AccessRow>, StoreError> {
    access::list(conn, me)?
        .into_iter()
        .map(|row| {
            Ok(AccessRow {
                can_allow: access::may_change(conn, viewer, &row.mesh_id, true)?,
                device: row.mesh_id,
                name: if row.name.is_empty() {
                    crate::remote::devices::UNNAMED.to_owned()
                } else {
                    row.name
                },
                allowed: row.allowed,
            })
        })
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Input {
    pub device: String,
    /// Only for the log.
    pub name: String,
    pub allowed: bool,
    /// This device's own id.
    pub me: String,
    /// The device that asked, when it wasn't the user here.
    pub by: Option<String>,
}

/// `device.access`. No gateway tool exposes it, so agents can't call it.
#[derive(Debug)]
pub struct AccessTool {
    store: Store,
    definition: ToolDefinition,
}

impl AccessTool {
    pub fn new(store: Store) -> Arc<Self> {
        Arc::new(AccessTool {
            store,
            definition: ToolDefinition {
                name: ACCESS_TOOL.to_owned(),
                title: "Change which devices may use this one".to_owned(),
                description: "Lets one of your devices run chats on this one, move chats here \
                              and change its settings, or no longer."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "device": {"type": "string"},
                        "name": {"type": "string"},
                        "allowed": {"type": "boolean"}
                    },
                    "required": ["device", "allowed"]
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

#[async_trait]
impl Tool for AccessTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        match serde_json::from_value::<Input>(input.clone()) {
            Ok(input) if input.allowed => format!("Let {} use this device", input.name),
            Ok(input) => format!("Stop {} from using this device", input.name),
            Err(_) => "Change which devices may use this one".to_owned(),
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let input: Input =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let (name, allowed) = (input.name.clone(), input.allowed);
        self.store
            .write(move |ctx| {
                ctx.set_access(&input.me, input.by.as_deref(), &input.device, input.allowed)
            })
            .await
            .map_err(|error| {
                ToolError::Failed(match error {
                    StoreError::Refused(why) => format!("This can't be done here: {why}."),
                    StoreError::NotFound(_) => "That device isn't paired with this one.".into(),
                    other => other.to_string(),
                })
            })?;
        Ok(ToolOutput {
            summary: if allowed {
                format!("{name} may use this device")
            } else {
                format!("{name} may no longer use this device")
            },
            detail: None,
        })
    }
}

/// Whether `device` may use this one; a store that can't be read is a no.
pub(crate) async fn may_use(store: &Store, device: DeviceId) -> bool {
    let store = store.clone();
    tokio::task::spawn_blocking(move || store.read(|conn| access::may_use(conn, &device.to_hex())))
        .await
        .is_ok_and(|read| read.unwrap_or(false))
}
