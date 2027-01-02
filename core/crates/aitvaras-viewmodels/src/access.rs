//! "May use this device" (D35): which of the user's devices may run things
//! on this one. Pairing alone gives sync and chat copies.
//!
//! [`allows`] is the one place that decides what a device that may not use
//! this one can still ask: only what is listed there, and the reports of
//! workers the user started there (`Core::reports_to_creator`). Everything
//! new needs the user's yes until someone adds it.
//!
//! A device can ask for the yes (#624). That only shows the user a card on
//! the devices that may give it; the yes stays [`Action::SetAccess`].

use std::sync::Arc;

use aitvaras_mesh::DeviceId;
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_store::accepted::{self, DeviceRole};
use aitvaras_store::{Store, StoreError, access};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use words::folded;
pub use words::{AccessAskCard, AccessAskLine, AccessLine, access_ask_card, access_lines};
pub(crate) use words::{plain_name, wants_to_use};

use crate::remote::wire::{Action, AppMessage, ScreenSpec};

mod words;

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
    /// The code the device shows too, so the user can tell it from one with
    /// the same name. An older peer sends none, and can't be asked.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub code: String,
    /// Another device has this name too.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub same_name: bool,
    /// The other devices where the user can switch it on, by name.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub allow_on: Vec<String>,
    /// The device whose page this is has a screen to switch it on at.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub allow_there: bool,
    /// How asking stands: for the device's own row, and where the user can
    /// answer it.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub ask: Option<AccessAsk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AccessAsk {
    CanAsk,
    /// It asked then; an answer names that time.
    Waits {
        asked_ms: u64,
    },
    TurnedDown,
}

/// Whether a device that may not use this one gets an answer to `message`.
pub(crate) fn allows(message: &AppMessage) -> bool {
    match message {
        // Its own page here, where the switch is.
        AppMessage::Subscribe { screen, .. } => matches!(screen, ScreenSpec::Device { .. }),
        AppMessage::Unsubscribe { .. } | AppMessage::Keep { .. } => true,
        AppMessage::Action { action } => {
            matches!(action, Action::SetAccess { .. } | Action::AskAccess)
        }
        // A yes or no, and only to a device whose chats this one shows.
        AppMessage::UserThere => true,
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
        // A file is only kept, for the user to open (D51): nothing runs. The
        // receiving device checks its own switch. A piece goes only to the
        // device the file is for.
        AppMessage::OfferFile { .. } | AppMessage::FileChunk { .. } => true,
        // Only for a project the user put on that device; checked there.
        AppMessage::CodeWanted { .. } | AppMessage::FilesWanted { .. } => true,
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
    now_ms: u64,
) -> Result<Vec<AccessRow>, StoreError> {
    let group = accepted::group(conn)?;
    let role = |id: &str| {
        group
            .iter()
            .find(|d| d.mesh_id.eq_ignore_ascii_case(id))
            .and_then(|d| d.role)
    };
    let allow_there = role(me) == Some(DeviceRole::Screen);
    access::list(conn, me)?
        .into_iter()
        .map(|row| {
            let id = row.mesh_id;
            let can_allow = access::may_change(conn, viewer, &id, true)?;
            let own = viewer.is_some_and(|viewer| viewer.eq_ignore_ascii_case(&id));
            let allow_on: Vec<String> = if row.allowed || can_allow {
                Vec::new()
            } else {
                let names = access::allow_on(conn, me, &id)?;
                names.iter().map(|name| plain_name(name)).collect()
            };
            let asks = role(&id) == Some(DeviceRole::Screen);
            let ask = match access::ask(conn, &id, now_ms)? {
                Some(access::Ask::Waits { asked_ms }) if own || can_allow => {
                    Some(AccessAsk::Waits { asked_ms })
                }
                Some(access::Ask::TurnedDown) if own && !can_allow => Some(AccessAsk::TurnedDown),
                None if own && asks && !row.allowed && !can_allow => {
                    (allow_there || !allow_on.is_empty()).then_some(AccessAsk::CanAsk)
                }
                _ => None,
            };
            Ok(AccessRow {
                can_allow,
                code: accepted::short_code(&id),
                same_name: group
                    .iter()
                    .any(|d| d.mesh_id != id && folded(&d.name) == folded(&row.name)),
                name: plain_name(&row.name),
                device: id,
                allowed: row.allowed,
                allow_on,
                allow_there: allow_there && !can_allow,
                ask,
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
    /// The request this answers, by its time.
    #[serde(default)]
    pub asked_ms: Option<u64>,
    /// The device only asks for the yes.
    #[serde(default)]
    pub asks: bool,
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
            Ok(input) if input.asks => format!("Note that {} asks to use this device", input.name),
            Ok(input) if input.allowed => format!("Let {} use this device", input.name),
            Ok(input) => format!("Stop {} from using this device", input.name),
            Err(_) => "Change which devices may use this one".to_owned(),
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let input: Input =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let (name, allowed, asks) = (input.name.clone(), input.allowed, input.asks);
        self.store
            .write(move |ctx| {
                if input.asks {
                    return ctx.ask_access(&input.me, &input.device);
                }
                ctx.set_access(
                    &input.me,
                    input.by.as_deref(),
                    &input.device,
                    input.allowed,
                    input.asked_ms,
                )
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
            summary: if asks {
                format!("{name} asks to use this device")
            } else if allowed {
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
