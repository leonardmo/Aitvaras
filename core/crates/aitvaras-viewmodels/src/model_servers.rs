//! The model servers the user runs, on a device's page (#508;
//! local-models.md, "Model access"): their models, and whether each counts
//! as local.
//!
//! Adding, removing and confirming one are changes on this device, so they
//! pass its policy as [`MODEL_SERVERS_TOOL`] and are logged. Agents never
//! get the tool: they can propose to add or remove a server (D16), and only
//! the user can say that one is their own machine.

use std::sync::Arc;

use aitvaras_model::model_server::ServerAddress;
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_models::servers::Listed;
use aitvaras_models::{Coding, Model, ModelServers, Refused, ServerKind, Trust};
use aitvaras_store::{Store, StoreError, model_servers};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The policy tool that changes the list.
pub const MODEL_SERVERS_TOOL: &str = "model.servers";

const OLLAMA: &str = "Ollama";
/// Where this device's own Ollama is looked for.
pub const OLLAMA_ADDRESS: &str = "http://127.0.0.1:11434";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ModelServerKind {
    Ollama,
    LlamaCpp,
    LmStudio,
    /// Another OpenAI-compatible server.
    Other,
}

/// What a server's models count as, and whether the user's word matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ModelServerTrust {
    /// On this device, and it says itself which models run here.
    ThisDevice,
    /// The user confirmed that it is their own machine.
    Confirmed,
    /// Counts as cloud until the user confirms it.
    Unconfirmed,
    /// Confirmed, but in another network than this one: counts as cloud here.
    ConfirmedElsewhere,
    /// On the internet: always cloud.
    Public,
}

/// Whether a coding chat can use a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ModelFit {
    Yes,
    /// Its context is known only once it runs, and may be enough.
    KnownWhenRunning,
    /// Less than 32k tokens.
    ContextTooSmall,
    NoTools,
    /// The server doesn't say how much context it has.
    ContextUnknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ServerModel {
    pub id: String,
    /// The context it runs with now, in tokens; `None` when the server
    /// doesn't say, as while it isn't running.
    pub context_tokens: Option<u64>,
    /// The most it could have. The server may run it with much less.
    pub max_context_tokens: Option<u64>,
    /// `None` where the server doesn't say.
    pub images: Option<bool>,
    pub tools: Option<bool>,
    pub running: Option<bool>,
    /// Counts as local (D4, D20). Everything else counts as cloud.
    pub local: bool,
    pub coding: ModelFit,
    /// What a chat with this model has as its model
    /// ([`crate::ChatSummary::model`]).
    #[serde(default)]
    pub choice: String,
    /// Why no chat can run on it, in a few words; `None` when one can.
    #[serde(default)]
    pub unusable: Option<String>,
    /// Below its name: why no chat can run on it, or that its size isn't
    /// known, and what to do. An older device sends none.
    #[serde(default)]
    pub note: Option<String>,
}

/// How the model of a chat on Pi stands with its server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum LocalModelState {
    /// Its server hasn't answered yet.
    Checking,
    Ready,
    /// The next message loads it.
    NotRunning,
    Unreachable,
    /// Its server doesn't have it any more or was removed, or it can't run
    /// a chat: Send waits for another one.
    Gone,
}

/// The model of a chat on Pi, for its chip.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct LocalModel {
    pub name: String,
    /// Its server's name, while it is in the list.
    pub server: Option<String>,
    pub state: LocalModelState,
    /// It counts as cloud, as far as its server says now.
    pub cloud: bool,
}

/// Looks up a chat's model in the servers of the device that runs it;
/// `None` for servers while they aren't known. Empty names no model yet.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn local_model(choice: String, servers: Option<Vec<ModelServerRow>>) -> LocalModel {
    let chosen = aitvaras_chat::chosen_model(&choice);
    let mut found = LocalModel {
        name: chosen.map_or(choice.clone(), |(_, name)| name.to_owned()),
        server: None,
        state: LocalModelState::Checking,
        cloud: false,
    };
    let Some(servers) = servers.filter(|_| !choice.is_empty()) else {
        return found;
    };
    let id = chosen.map(|(id, _)| id.to_string());
    let Some(server) = servers.into_iter().find(|row| Some(&row.id) == id.as_ref()) else {
        found.state = LocalModelState::Gone;
        return found;
    };
    found.server = Some(server.name);
    if server.checking {
        return found;
    }
    if server.problem.is_some() {
        found.state = LocalModelState::Unreachable;
        return found;
    }
    let model = server.models.into_iter().find(|m| m.choice == choice);
    found.cloud = model.as_ref().is_some_and(|model| !model.local);
    found.state = match model {
        Some(model) if model.unusable.is_none() => match model.running {
            Some(false) => LocalModelState::NotRunning,
            _ => LocalModelState::Ready,
        },
        _ => LocalModelState::Gone,
    };
    found
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ModelServerRow {
    pub id: String,
    pub name: String,
    pub address: String,
    /// It is being asked for the first time.
    pub checking: bool,
    /// Why it has no models now, in words.
    pub problem: Option<String>,
    /// What it answered as; `None` while it doesn't.
    pub kind: Option<ModelServerKind>,
    /// `None` while it doesn't answer.
    pub trust: Option<ModelServerTrust>,
    /// Set where the user can say that it is their own machine: what goes
    /// back with that, so that it holds only for what this row shows.
    pub confirmable: Option<String>,
    pub models: Vec<ServerModel>,
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait ModelServersListener: Send + Sync {
    /// The whole list: it is short and changes rarely.
    fn on_model_servers(&self, servers: Vec<ModelServerRow>);
}

impl From<ServerKind> for ModelServerKind {
    fn from(kind: ServerKind) -> Self {
        match kind {
            ServerKind::Ollama => ModelServerKind::Ollama,
            ServerKind::LlamaCpp => ModelServerKind::LlamaCpp,
            ServerKind::LmStudio => ModelServerKind::LmStudio,
            ServerKind::Other | ServerKind::Several { .. } => ModelServerKind::Other,
        }
    }
}

fn model(server: Uuid, model: &Model, kind: ServerKind, trust: Option<Trust>) -> ServerModel {
    ServerModel {
        choice: aitvaras_chat::model_choice(server, &model.id),
        unusable: aitvaras_chat::unusable(server, model).map(str::to_owned),
        note: aitvaras_chat::model_note(server, model),
        id: model.id.clone(),
        context_tokens: model.context_tokens,
        max_context_tokens: model.max_context_tokens,
        images: model.images,
        tools: model.tools,
        running: model.running,
        local: trust.is_some_and(|trust| trust.is_local(kind, model)),
        coding: match model.coding() {
            Coding::Yes => ModelFit::Yes,
            Coding::WhenRunning => ModelFit::KnownWhenRunning,
            Coding::TooSmall => ModelFit::ContextTooSmall,
            Coding::NoTools => ModelFit::NoTools,
            Coding::Unknown => ModelFit::ContextUnknown,
        },
    }
}

pub(crate) fn row(listed: Listed) -> ModelServerRow {
    let trust = listed.trust();
    let found = listed.state.as_ref().map(|state| &state.found);
    let answered = found.and_then(|found| found.as_ref().ok());
    ModelServerRow {
        confirmable: listed.confirmable(),
        id: listed.server.id.to_string(),
        checking: found.is_none(),
        problem: found.and_then(|found| found.as_ref().err().cloned()),
        kind: answered.map(|found| found.kind.into()),
        trust: trust.map(|trust| match (trust, answered) {
            // A server on this device that doesn't say where its models run.
            (Trust::ThisDevice, Some(found)) if !found.kind.says_where() => {
                ModelServerTrust::Unconfirmed
            }
            (Trust::ThisDevice, _) => ModelServerTrust::ThisDevice,
            (Trust::Confirmed, _) => ModelServerTrust::Confirmed,
            (Trust::Unconfirmed, _) => ModelServerTrust::Unconfirmed,
            (Trust::Elsewhere, _) => ModelServerTrust::ConfirmedElsewhere,
            (Trust::Public, _) => ModelServerTrust::Public,
        }),
        models: answered
            .map(|found| {
                let (id, kind) = (listed.server.id, found.kind);
                let models = found.models.iter();
                models.map(|m| model(id, m, kind, trust)).collect()
            })
            .unwrap_or_default(),
        name: listed.server.name,
        address: listed.server.address.to_string(),
    }
}

/// What the tool does, as it is stored in the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub(crate) enum Change {
    Add {
        name: String,
        address: String,
    },
    /// This device's own Ollama answered: [`CoreConfig::ollama`]
    /// (crate::CoreConfig::ollama). Nobody asked, so it happens only once.
    Found {
        address: String,
    },
    Remove {
        server: Uuid,
        /// Only for the log, as below.
        name: String,
    },
    /// The user says that it is their own machine and passes nothing on.
    Confirm {
        server: Uuid,
        name: String,
        /// [`ModelServerRow::confirmable`].
        shown: String,
    },
    TakeBack {
        server: Uuid,
        name: String,
    },
}

#[derive(Debug)]
pub struct ModelServersTool {
    store: Store,
    servers: Arc<ModelServers>,
    definition: ToolDefinition,
}

impl ModelServersTool {
    pub fn new(store: Store, servers: Arc<ModelServers>) -> Arc<Self> {
        Arc::new(ModelServersTool {
            store,
            servers,
            definition: ToolDefinition {
                name: MODEL_SERVERS_TOOL.to_owned(),
                title: "Change this device's model servers".to_owned(),
                description: "Adds or removes a model server on this device, or records that \
                              it is the user's own machine."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "do": {"enum": ["add", "found", "remove", "confirm", "takeBack"]},
                        "name": {"type": "string"},
                        "address": {"type": "string"},
                        "server": {"type": "string"},
                        "shown": {"type": "string"}
                    },
                    "required": ["do"]
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

fn failed(error: StoreError) -> ToolError {
    ToolError::Failed(match error {
        StoreError::Refused(why) => format!("This can't be done: {why}."),
        StoreError::NotFound(_) => "This server isn't in the list any more.".to_owned(),
        other => other.to_string(),
    })
}

#[async_trait]
impl Tool for ModelServersTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        match serde_json::from_value::<Change>(input.clone()) {
            Ok(Change::Add { address, .. }) => format!("Add the model server {address}"),
            Ok(Change::Found { address }) => {
                format!("Add the model server {address}, found on this device")
            }
            Ok(Change::Remove { name, .. }) => format!("Remove the model server {name}"),
            Ok(Change::Confirm { name, .. }) => {
                format!("Confirm that the model server {name} is your own machine")
            }
            Ok(Change::TakeBack { name, .. }) => {
                format!("No longer count the model server {name} as your own machine")
            }
            Err(_) => "Change this device's model servers".to_owned(),
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let change: Change =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let summary = match change {
            Change::Add { name, address } => {
                let address = ServerAddress::parse(&address)
                    .map_err(|error| ToolError::Failed(error.to_string()))?;
                let added = self
                    .store
                    .write(move |ctx| model_servers::add(ctx, &name, &address))
                    .await
                    .map_err(failed)?;
                format!("Added the model server {}", added.name)
            }
            Change::Found { address } => {
                let address = ServerAddress::parse(&address)
                    .map_err(|error| ToolError::Failed(error.to_string()))?;
                self.store
                    .write(move |ctx| model_servers::add_found(ctx, OLLAMA, &address))
                    .await
                    .map_err(failed)?
                    .map_or("It is known already".to_owned(), |added| {
                        format!("Added the model server {}", added.name)
                    })
            }
            Change::Remove { server, name } => {
                self.store
                    .write(move |ctx| model_servers::remove(ctx, server))
                    .await
                    .map_err(failed)?;
                format!("Removed the model server {name}")
            }
            Change::Confirm {
                server,
                name,
                shown,
            } => {
                self.servers
                    .confirm(server, &shown)
                    .await
                    .map_err(|error| match error {
                        Refused::Store(error) => failed(error),
                        error => ToolError::Failed(error.to_string()),
                    })?;
                format!("The model server {name} counts as your own machine")
            }
            Change::TakeBack { server, name } => {
                self.store
                    .write(move |ctx| model_servers::set_confirmed(ctx, server, None))
                    .await
                    .map_err(failed)?;
                format!("The model server {name} no longer counts as your own machine")
            }
        };
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}
