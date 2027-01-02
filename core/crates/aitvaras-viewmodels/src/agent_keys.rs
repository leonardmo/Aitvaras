//! Settings → Agent keys (D48, `docs/features/areas.md`): which Macs and
//! phones approve for the agents' own SSH key, and the servers it is for.
//!
//! A change is a signed statement of this device. Like every change it passes
//! the policy, as [`AGENT_KEYS_TOOL`], and is logged; agents never get the
//! tool, and a call without a statement the user just made does nothing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_ssh_keys::agent::{LoginKey, hardware_signature};
use aitvaras_ssh_keys::{Approver, KeyError, PublicKey, ServerId, Signature};
use aitvaras_store::agent_keys::{self, AgentServer, Says, Statement};
use aitvaras_store::{Change, Store, StoreError, accepted};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::CoreError;
use crate::core::agent_keys::KeyChecks;
use crate::subscription::Screen;

/// The policy tool that says something about the agents' keys.
pub const AGENT_KEYS_TOOL: &str = "servers.agent_keys";

/// This device's login key in its secure hardware, which never gives out the
/// private half. Signing asks the user nothing: alone it opens nothing.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait HardwareKey: Send + Sync {
    /// ECDSA P-256 with SHA-256 over `data`, as DER. `None` when the hardware
    /// doesn't sign.
    fn sign(&self, data: Vec<u8>) -> Option<Vec<u8>>;
}

pub(crate) struct LoginKeyThere {
    pub public: Approver,
    pub key: Arc<dyn HardwareKey>,
}

impl std::fmt::Debug for LoginKeyThere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoginKeyThere")
    }
}

impl LoginKey for LoginKeyThere {
    fn public(&self) -> PublicKey {
        self.public.public()
    }

    fn sign(&self, data: &[u8]) -> Result<Signature, KeyError> {
        let signature = self.key.sign(data.to_vec()).ok_or(KeyError::Key)?;
        hardware_signature(&signature)
    }
}

/// A Mac or phone with an approval key.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ApprovalDevice {
    pub id: String,
    pub name: String,
    pub this_device: bool,
    /// It may approve. Otherwise another one has to confirm it first.
    pub counts: bool,
    /// For `confirm_approval_key`.
    pub key: String,
}

/// A server set up for the agents' key.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct AgentServerRow {
    pub id: String,
    pub name: String,
    /// Who and where: "alex@home.example.net".
    pub place: String,
    /// A test passed, so the switch can be used.
    pub tested: bool,
    /// Agents use their own key there, not the user's.
    pub agents_key: bool,
    /// How long one approval is, in seconds. `None`: until turned off.
    pub seconds: Option<u64>,
    /// A notification each time the key signs in.
    pub notify: bool,
    /// What belongs in `~/.ssh/authorized_keys` there: one line for each
    /// device that may approve.
    pub lines: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct AgentKeysView {
    pub devices: Vec<ApprovalDevice>,
    pub servers: Vec<AgentServerRow>,
    /// This device may approve now.
    pub approves_here: bool,
    /// Only one device may: what losing it means.
    pub warning: Option<String>,
}

/// A server a device knows, before it is added: shown first.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct FoundServer {
    /// Passed on unread to `add_agent_server`.
    pub entry: String,
    pub name: String,
    pub place: String,
    /// Its host keys, as `ssh` shows them.
    pub keys: Vec<String>,
    pub lines: String,
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait AgentKeysListener: Send + Sync {
    fn on_agent_keys(&self, view: AgentKeysView);
}

pub(crate) fn place(server: &AgentServer) -> String {
    let port = match server.port {
        22 => String::new(),
        port => format!(", port {port}"),
    };
    format!("{}@{}{port}", server.account, server.address)
}

/// The lines for `server`, one for each of `devices` that counts.
fn lines(server: &str, devices: &[ApprovalDevice]) -> String {
    let Ok(server) = ServerId::try_from(server.to_owned()) else {
        return String::new();
    };
    let lines = devices.iter().filter(|device| device.counts);
    lines
        .filter_map(|device| {
            let key = Approver::from_text(&device.key).ok()?;
            Some(format!("{}\n", key.line(&server, &device.name)))
        })
        .collect()
}

fn devices(conn: &rusqlite::Connection, me: &str) -> Result<Vec<ApprovalDevice>, StoreError> {
    let keys = agent_keys::approval_keys(conn)?;
    keys.into_iter()
        .map(|key| {
            let name = accepted::accepted(conn, &key.device)?.map(|device| device.name);
            Ok(ApprovalDevice {
                this_device: key.device.eq_ignore_ascii_case(me),
                name: name.filter(|name| !name.is_empty()).unwrap_or_else(|| {
                    // As everywhere else for a device without a name.
                    key.device.chars().take(8).collect()
                }),
                counts: key.counts,
                key: key.key,
                id: key.device,
            })
        })
        .collect()
}

pub(crate) fn view(store: &Store, me: &str) -> Result<AgentKeysView, StoreError> {
    store.read(|conn| {
        let devices = devices(conn, me)?;
        let servers = agent_keys::servers(conn)?
            .into_iter()
            .map(|server| {
                let choice = agent_keys::choice(conn, &server.id)?;
                Ok(AgentServerRow {
                    place: place(&server),
                    tested: choice.is_some(),
                    agents_key: choice.as_ref().is_some_and(|choice| choice.agents_key),
                    seconds: match &choice {
                        Some(choice) => choice.seconds,
                        None => Some(aitvaras_ssh_keys::certificate::USUAL),
                    },
                    notify: choice.is_some_and(|choice| choice.notify),
                    lines: lines(&server.id, &devices),
                    name: server.name,
                    id: server.id,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        let counting: Vec<_> = devices.iter().filter(|device| device.counts).collect();
        let warning = match &counting[..] {
            [only] if !servers.is_empty() => Some(format!(
                "If you lose {}, every server has to be set up again. Turn on a second device.",
                only.name
            )),
            _ => None,
        };
        Ok(AgentKeysView {
            approves_here: counting.iter().any(|device| device.this_device),
            warning,
            servers,
            devices,
        })
    })
}

/// What a device found, for the sheet.
pub(crate) fn found(
    store: &Store,
    me: &str,
    server: &AgentServer,
) -> Result<FoundServer, CoreError> {
    let devices = store.read(|conn| devices(conn, me))?;
    Ok(FoundServer {
        entry: serde_json::to_string(server).map_err(StoreError::from)?,
        name: server.name.clone(),
        place: place(server),
        keys: aitvaras_chat::servers::fingerprints(&server.keys),
        lines: lines(&server.id, &devices),
    })
}

pub(crate) struct AgentKeysScreen {
    pub(crate) listener: Arc<dyn AgentKeysListener>,
    pub(crate) me: String,
}

impl Screen for AgentKeysScreen {
    type Request = ();
    type State = AgentKeysView;
    type Patch = AgentKeysView;

    fn cares(&self, change: Change) -> bool {
        matches!(change, Change::Devices)
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&AgentKeysView>,
        _changes: &[Change],
    ) -> Result<(AgentKeysView, Vec<AgentKeysView>), StoreError> {
        let view = view(store, &self.me)?;
        let patches = match previous {
            Some(previous) if *previous == view => Vec::new(),
            _ => vec![view.clone()],
        };
        Ok((view, patches))
    }

    fn deliver(&self, patches: Vec<AgentKeysView>) {
        for view in patches {
            self.listener.on_agent_keys(view);
        }
    }
}

#[derive(Debug)]
pub(crate) struct AgentKeysTool {
    store: Store,
    /// What the user just said, signed: the call only names it.
    said: Mutex<HashMap<Uuid, Statement>>,
    definition: ToolDefinition,
}

#[derive(Serialize, Deserialize)]
struct Input {
    /// For the log only.
    change: String,
    statement: Uuid,
}

/// The change, as the log has it.
pub(crate) fn words(store: &Store, says: &Says) -> String {
    let device = |id: &str| {
        let read = store.read(|conn| accepted::accepted(conn, id));
        let name = read.ok().flatten().map(|device| device.name);
        name.filter(|name| !name.is_empty())
            .unwrap_or_else(|| "another device".into())
    };
    let server = |id: &str| {
        let read = store.read(|conn| agent_keys::server(conn, id));
        read.ok()
            .flatten()
            .map_or_else(|| "a server".into(), |server| server.name)
    };
    match says {
        Says::Key { key: Some(_) } => "Let this device approve for the agents' key".into(),
        Says::Key { key: None } => "This device doesn't approve for the agents' key".into(),
        Says::Confirm { device: id, .. } => {
            format!("Let {} approve for the agents' key", device(id))
        }
        Says::Server { server, gone: true } => format!("Remove {} from Agent keys", server.name),
        Says::Server { server, .. } => {
            format!("Add {} ({}) to Agent keys", server.name, place(server))
        }
        Says::Choice { server: id, choice } if choice.agents_key => {
            let time = match choice.seconds {
                Some(seconds) => aitvaras_chat::servers::time_words(seconds),
                None => "until turned off".into(),
            };
            format!("Agents use their own key on {} ({time})", server(id))
        }
        Says::Choice { server: id, .. } => format!("Agents use your key on {}", server(id)),
    }
}

impl AgentKeysTool {
    pub fn new(store: Store) -> Arc<Self> {
        Arc::new(AgentKeysTool {
            store,
            said: Mutex::default(),
            definition: ToolDefinition {
                name: AGENT_KEYS_TOOL.to_owned(),
                title: "Change the agents' SSH keys".to_owned(),
                description: "Changes which devices approve for the agents' key and its servers."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "change": {"type": "string"},
                        "statement": {"type": "string"}
                    },
                    "required": ["change", "statement"]
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }

    /// The call's input for `statement`, which waits here for it.
    pub fn say(&self, id: Uuid, statement: Statement) -> Value {
        let change = words(&self.store, &statement.says);
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        said.insert(id, statement);
        serde_json::json!(Input {
            change,
            statement: id
        })
    }

    pub fn take(&self, id: Uuid) -> Option<Statement> {
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        said.remove(&id)
    }
}

#[async_trait]
impl Tool for AgentKeysTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &Value) -> String {
        let change = input["change"].as_str().map(str::to_owned);
        change.unwrap_or_else(|| self.definition.title.clone())
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let input: Input =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let statement = self
            .take(input.statement)
            .ok_or_else(|| ToolError::Failed("Try it again in Settings.".into()))?;
        let summary = words(&self.store, &statement.says);
        self.store
            .write(move |ctx| {
                ctx.say_about_agent_keys(&statement)?;
                ctx.settle_agent_keys(&KeyChecks)
            })
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}
