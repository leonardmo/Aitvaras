//! Agent-facing configuration tools and the separate user decision action.

use std::{collections::BTreeMap, fmt, sync::Arc};

use aitvaras_model::settings::{REGISTRY, SettingKind, ValueType};
use aitvaras_model::{
    ApprovalScope, CONFIGURATION_PROPOSAL_TOOL, DecidedBy, InvocationId, McpTransport, Mode,
    Outcome, ProjectId, Provenance, READ_SETTINGS_TOOL, Risk, SettingValue, Tool, ToolDefinition,
    ToolError, ToolOutput, Trigger,
};
use aitvaras_policy::{CallResult, Engine, ToolCall};
use aitvaras_store::proposals::{self, ChangeRequest, Decision, Proposal, ServerCheck, Status};
use aitvaras_store::{Store, StoreError, activity, mcp, ops, settings};
use aitvaras_tools::{AitvarasTool, Gateway, LaunchContext, McpSecrets};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::CoreError;

#[derive(Clone, Debug)]
pub(crate) struct ConfigurationTool {
    store: Store,
    secrets: Arc<dyn McpSecrets>,
    submit: bool,
}

impl ConfigurationTool {
    pub(crate) fn all(store: &Store, secrets: &Arc<dyn McpSecrets>) -> [Self; 2] {
        [false, true].map(|submit| Self {
            store: store.clone(),
            secrets: secrets.clone(),
            submit,
        })
    }
}

impl AitvarasTool for ConfigurationTool {
    fn for_launch(&self, launch: &LaunchContext) -> Option<Arc<dyn Tool>> {
        let project = launch.project?;
        let chat = launch.chat?;
        let input = launch.state.borrow().turn.clone();
        let provenance = Provenance {
            chat: Some(chat),
            agent: Some(launch.agent.clone()),
            input,
            device: Some(self.store.device_hex()),
            trigger: Trigger::Agent,
        };
        let (name, title, description, risk, schema) = if self.submit {
            (
                CONFIGURATION_PROPOSAL_TOOL,
                "Draft a configuration proposal",
                "Change Aitvaras's settings, projects, permissions and MCP servers. This is the only way: your CLI's own setup (/mcp, claude mcp add, codex mcp, its config files) doesn't reach Aitvaras chats, so never send the user to a terminal or a slash command for it. When asked to connect a service or add an MCP server, find its address and submit it here. Submit all requested changes together in one proposal. Only the user can approve this card. Continue the conversation while it waits. Use aitvaras_read_settings for setting IDs, values and project IDs. Use null to reset a setting. Signing in to an MCP server in the browser isn't available in Aitvaras yet: say so when asked, and when you know the server takes nothing else. If the server takes a key, supply only the names of its header or environment fields so the user can fill them on the card. Use public_value only for known public configuration. Never put credentials into arguments or URLs.",
                Risk::ReversibleWrite,
                proposal_schema(),
            )
        } else {
            (
                READ_SETTINGS_TOOL,
                "Read Aitvaras settings",
                "Read Aitvaras's settings, allowed values and projects. The current project's settings are returned by default. You may specify a project UUID to read its settings. Secrets are never returned.",
                Risk::Read,
                json!({"type": "object", "properties": {"project": {"type": "string"}}, "additionalProperties": false}),
            )
        };
        Some(Arc::new(ConfigurationCall {
            store: self.store.clone(),
            definition: definition(name, title, description, risk, schema),
            project,
            provenance,
            secrets: self.secrets.clone(),
            submit: self.submit,
        }))
    }
}

fn definition(
    name: &str,
    title: &str,
    description: &str,
    risk: Risk,
    input_schema: Value,
) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        title: title.into(),
        description: description.into(),
        risk,
        input_schema,
        annotations: None,
        always_asks: false,
    }
}

fn proposal_schema() -> Value {
    // The Rust types independently enforce the wire format, including
    // unknown fields. Tool clients vary in how strictly they use the schema.
    let fields = json!({"type": "array", "items": {"type": "object", "required": ["name"],
        "additionalProperties": false, "properties": {"name": {"type": "string"},
            "public_value": {"type": "string", "description": "Optional public value. Omit for credentials."}}}});
    let link_project = json!({"type": "object", "required": ["kind", "project", "reads"], "additionalProperties": false,
                 "description": "Ask to let chats of one project read another project's files. Use the current project's ID and one from aitvaras_find_projects. Go on without it if the user doesn't answer.",
                 "properties": {"kind": {"const": "link_project"}, "project": {"type": "string"}, "reads": {"type": "string"}}});
    let start_chat = json!({"type": "object", "required": ["kind", "project", "message"], "additionalProperties": false,
                 "description": "Propose to continue in a new chat of another project. The user reads the whole message first, so make it complete on its own.",
                 "properties": {"kind": {"const": "start_chat"}, "project": {"type": "string"}, "message": {"type": "string", "maxLength": 8192}}});
    json!({
        "type": "object",
        "required": ["changes"],
        "additionalProperties": false,
        "properties": {
            "changes": {"type": "array", "minItems": 1, "maxItems": 12, "items": {"oneOf": [
                {"type": "object", "required": ["kind", "setting", "value"], "additionalProperties": false,
                 "properties": {"kind": {"const": "setting"}, "setting": {"type": "string"}, "value": {},
                                "project": {"type": "string", "description": "Required for project settings."}}},
                {"type": "object", "required": ["kind", "name"], "additionalProperties": false,
                 "properties": {"kind": {"const": "create_project"}, "name": {"type": "string"}}},
                {"type": "object", "required": ["kind", "project", "name"], "additionalProperties": false,
                 "properties": {"kind": {"const": "rename_project"}, "project": {"type": "string"}, "name": {"type": "string"}}},
                link_project,
                start_chat,
                {"type": "object", "required": ["kind", "server"], "additionalProperties": false,
                 "properties": {"kind": {"const": "remove_mcp_server"}, "server": {"type": "string"}}},
                {"type": "object", "required": ["kind", "server", "project", "enabled"], "additionalProperties": false,
                 "properties": {"kind": {"const": "set_mcp_project_enabled"}, "server": {"type": "string"},
                                "project": {"type": "string"}, "enabled": {"type": "boolean"}}},
                {"type": "object", "required": ["kind", "server", "tool", "risk"], "additionalProperties": false,
                 "properties": {"kind": {"const": "set_mcp_tool_mark"}, "server": {"type": "string"}, "tool": {"type": "string"},
                                "risk": {"enum": ["read", "reversibleWrite", "confirmable"]}}},
                {"type": "object", "required": ["kind", "name", "transport", "scope"], "additionalProperties": false,
                 "properties": {"kind": {"const": "add_mcp_server"},
                    "name": {"type": "string", "description": "1 to 24 lowercase letters, digits, hyphens or single underscores."},
                    "transport": {"oneOf": [
                        {"type": "object", "required": ["type", "url", "headers"], "additionalProperties": false,
                         "properties": {"type": {"const": "http"}, "url": {"type": "string"}, "headers": fields}},
                        {"type": "object", "required": ["type", "command", "args", "environment"], "additionalProperties": false,
                         "properties": {"type": {"const": "stdio"}, "command": {"type": "string"},
                                        "args": {"type": "array", "items": {"type": "string"}}, "environment": fields}}
                    ]},
                    "runs_on": {"enum": ["this_device", "every_device"], "description": "Defaults to the chat's owning device."},
                    "tool_marks": {"type": "object", "description": "Optional permissions by tool name.",
                                   "additionalProperties": {"enum": ["read", "reversibleWrite", "confirmable"]}},
                    "scope": {"oneOf": [
                        {"type": "object", "required": ["kind"], "additionalProperties": false,
                         "properties": {"kind": {"const": "all_projects"}}},
                        {"type": "object", "required": ["kind", "projects"], "additionalProperties": false,
                         "properties": {"kind": {"const": "projects"}, "projects": {"type": "array", "items": {"type": "string"}}}}
                    ]}
                 }}
            ]}}
        }
    })
}

#[derive(Debug)]
struct ConfigurationCall {
    store: Store,
    definition: ToolDefinition,
    project: ProjectId,
    provenance: Provenance,
    secrets: Arc<dyn McpSecrets>,
    submit: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    changes: Vec<ChangeRequest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadSettings {
    project: Option<ProjectId>,
}

#[async_trait::async_trait]
impl Tool for ConfigurationCall {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    fn stages_proposal(&self) -> bool {
        self.submit
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let summary = if self.submit {
            if input.to_string().len() > 16_384 {
                return Err(ToolError::InvalidInput("The proposal is too large.".into()));
            }
            let request: Submission = serde_json::from_value(input).map_err(|_| {
                ToolError::InvalidInput("Use the proposal's configuration schema.".into())
            })?;
            let project = self.project;
            let provenance = self.provenance.clone();
            let chat = provenance
                .chat
                .ok_or_else(|| ToolError::Failed("No chat for this proposal.".into()))?;
            let id = self
                .store
                .write(move |ctx| proposals::stage(ctx, chat, project, provenance, request.changes))
                .await
                .map_err(|error| ToolError::Failed(error.to_string()))?;
            // The chat's row keeps the ID, to show the user's answer.
            format!("The proposal is in the chat for the user to review. Proposal ID: {id}")
        } else {
            let input: ReadSettings = serde_json::from_value(input).map_err(|_| {
                ToolError::InvalidInput("Use a project UUID or omit project.".into())
            })?;
            let project = input.project.unwrap_or(self.project);
            let store = self.store.clone();
            let secrets = self.secrets.clone();
            tokio::task::spawn_blocking(move || {
                store.read(|conn| {
                    let mut entries = Vec::new();
                    for def in REGISTRY {
                        let target = (def.kind == SettingKind::Project).then_some(project);
                        let value = def
                            .has_value()
                            .then(|| settings::value(conn, def.id, target))
                            .transpose()?;
                        entries.push(json!({
                            "id": def.id, "name": def.name, "scope": def.kind,
                            "project": target, "value": value, "type": match def.value {
                            ValueType::Bool => json!("boolean"),
                            ValueType::Choice(choices) => json!(choices),
                            ValueType::Text { .. } => json!("text"),
                            ValueType::Addresses => json!("addresses"),
                            ValueType::Port => json!("port"),
                            ValueType::ColorPair => json!("color pair"),
                            ValueType::Action => json!("action"),
                        },
                            "proposable": def.proposable(),
                        }));
                    }
                    let servers: Vec<_> = mcp::list_mcp_servers(conn)?.iter().map(|server| {
                        let settings = match &server.definition.transport {
                            McpTransport::Stdio { env, .. } => env,
                            McpTransport::Http { headers, .. } => headers,
                        };
                        let credentials: Vec<_> = settings.iter().filter(|setting| setting.value == SettingValue::Secret)
                            .map(|setting| {
                                let status = if secrets.get(server.id, &setting.name).is_some() { "set" } else { "not set" };
                                json!({"field": setting.name, "status": status})
                            }).collect();
                        json!({"id": server.id, "name": server.definition.name, "credentials": credentials})
                    }).collect();
                    Ok(json!({"settings": entries, "projects": ops::list_projects(conn)?, "mcpServers": servers}).to_string())
                })
            })
            .await
            .map_err(|_| ToolError::Failed("Reading settings stopped.".into()))?
            .map_err(|error| ToolError::Failed(error.to_string()))?
        };
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProposalChangeView {
    pub label: String,
    pub before: String,
    pub after: String,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProposalView {
    pub id: String,
    pub revision: u32,
    pub status: String,
    pub may_repeat: bool,
    pub changes: Vec<ProposalChangeView>,
    pub fields: Vec<ProposalFieldView>,
    pub servers: Vec<ProposalServerView>,
}

/// A proposal on the row of the call that made it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProposalLineView {
    pub id: String,
    pub revision: u32,
    pub answer: ProposalAnswer,
    /// The agent may make a rejected proposal again.
    pub may_repeat: bool,
    pub changes: Vec<ProposalChangeView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ProposalAnswer {
    Waiting,
    Approved,
    Rejected,
}

impl From<Proposal> for ProposalLineView {
    fn from(proposal: Proposal) -> Self {
        let answer = match proposal.status {
            Status::Pending => ProposalAnswer::Waiting,
            Status::Approved => ProposalAnswer::Approved,
            Status::Rejected => ProposalAnswer::Rejected,
        };
        let view = ProposalView::from(proposal);
        ProposalLineView {
            id: view.id,
            revision: view.revision,
            answer,
            may_repeat: view.may_repeat,
            changes: view.changes,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ProposalFieldView {
    pub server: String,
    pub field: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ProposalCredential {
    pub server: String,
    pub field: String,
    pub value: String,
}

impl fmt::Debug for ProposalCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProposalCredential").finish_non_exhaustive()
    }
}

pub(crate) struct UserDecision {
    id: Uuid,
    revision: u32,
    approve: bool,
    allow_again: bool,
    requested_by: Option<String>,
    credentials: BTreeMap<(String, String), Zeroizing<String>>,
}

impl UserDecision {
    pub(crate) fn new(
        id: &str,
        revision: u32,
        approve: bool,
        credentials: Vec<ProposalCredential>,
        requested_by: Option<String>,
    ) -> Result<Self, CoreError> {
        let credentials: BTreeMap<_, _> = credentials
            .into_iter()
            .map(|field| ((field.server, field.field), Zeroizing::new(field.value)))
            .collect();
        let id = Uuid::parse_str(id).map_err(|_| CoreError::Invalid {
            message: "Invalid proposal ID.".into(),
        })?;
        Ok(Self {
            id,
            revision,
            approve,
            allow_again: false,
            requested_by,
            credentials,
        })
    }

    pub(crate) fn allow_again(
        id: &str,
        revision: u32,
        requested_by: Option<String>,
    ) -> Result<Self, CoreError> {
        let mut choice = Self::new(id, revision, false, Vec::new(), requested_by)?;
        choice.allow_again = true;
        Ok(choice)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ProposalServerView {
    pub id: String,
    pub name: String,
    pub status: String,
    pub tools: Vec<crate::mcp_servers::ToolMarkView>,
}

impl From<Proposal> for ProposalView {
    fn from(proposal: Proposal) -> Self {
        Self {
            id: proposal.id.to_string(),
            revision: proposal.revision,
            status: match proposal.status {
                Status::Pending => "pending",
                Status::Approved => "approved",
                Status::Rejected => "rejected",
            }
            .into(),
            may_repeat: proposal.may_repeat,
            servers: proposal
                .servers
                .into_iter()
                .map(|server| {
                    let (status, tools) = match server.check {
                        ServerCheck::Waiting => ("waiting", Vec::new()),
                        ServerCheck::Failed => ("failed", Vec::new()),
                        ServerCheck::Ready(tools) => (
                            "ready",
                            tools
                                .into_iter()
                                .map(|(tool, mark)| crate::mcp_servers::ToolMarkView {
                                    tool,
                                    mark: mark.risk.into(),
                                })
                                .collect(),
                        ),
                        ServerCheck::Enabled => ("enabled", Vec::new()),
                    };
                    ProposalServerView {
                        id: server.id.to_string(),
                        name: server.name,
                        status: status.into(),
                        tools,
                    }
                })
                .collect(),
            fields: if proposal.status == Status::Pending {
                proposal
                    .requests
                    .iter()
                    .filter_map(|request| match request {
                        ChangeRequest::AddMcpServer {
                            name, transport, ..
                        } => Some(
                            transport
                                .fields()
                                .iter()
                                .filter(|field| field.public_value.is_none())
                                .map(|field| ProposalFieldView {
                                    server: name.clone(),
                                    field: field.name.clone(),
                                }),
                        ),
                        _ => None,
                    })
                    .flatten()
                    .collect()
            } else {
                Vec::new()
            },
            changes: proposal
                .diff
                .into_iter()
                .map(|change| ProposalChangeView {
                    label: change.label,
                    before: change.before,
                    after: change.after,
                    warning: change.warning,
                })
                .collect(),
        }
    }
}

pub(crate) async fn decide(
    store: &Store,
    engine: &Engine,
    secrets: Arc<dyn McpSecrets>,
    choice: UserDecision,
) -> Result<(), CoreError> {
    let invalid = |message: String| CoreError::Invalid { message };
    let id = choice.id;
    let read = store.clone();
    let proposal = tokio::task::spawn_blocking(move || read.read(|conn| proposals::get(conn, id)))
        .await
        .map_err(|_| invalid("Reading the proposal stopped.".into()))??
        .ok_or_else(|| invalid("This proposal is unavailable.".into()))?;
    let mut provenance = proposal.provenance;
    provenance.trigger = Trigger::User;
    let title_suffix = choice
        .requested_by
        .as_ref()
        .map(|device| format!(" from device {device}"))
        .unwrap_or_default();
    let title = if choice.allow_again {
        "Allow a new configuration proposal"
    } else if choice.approve {
        "Approve configuration proposal"
    } else {
        "Reject configuration proposal"
    };
    let definition = definition(
        "configuration.decide",
        &format!("{title}{title_suffix}"),
        title,
        Risk::ReversibleWrite,
        json!({"type": "object"}),
    );
    let invocation = InvocationId::new(store.ids().as_ref());
    provenance.device = Some(store.device_hex());
    let audit = activity::NewActivity {
        invocation,
        project: Some(proposal.project),
        tool: definition.name.clone(),
        summary: definition.title.clone(),
        risk: definition.risk,
        detail: None,
        warnings: Vec::new(),
        outcome: if choice.approve || choice.allow_again {
            Outcome::Succeeded {
                decided_by: DecidedBy::User {
                    scope: ApprovalScope::Once,
                },
            }
        } else {
            Outcome::Denied { reason: None }
        },
        provenance: provenance.clone(),
    };
    let tool = Arc::new(DecisionCall {
        store: store.clone(),
        definition,
        choice: std::sync::Mutex::new(Some(choice)),
        audit,
        secrets,
    });
    let call = ToolCall {
        tool: "configuration.decide".into(),
        input: Value::Null,
        project: Some(proposal.project),
        provenance,
        mode: Mode::Auto,
    };

    match engine.invoke_tool(invocation, tool, call).await {
        Ok(CallResult::Succeeded(output)) if output.detail.is_none() => Ok(()),
        Ok(CallResult::Succeeded(output)) => Err(invalid(output.summary)),
        Ok(other) => Err(invalid(other.message_for_agent())),
        Err(error) => Err(invalid(error.to_string())),
    }
}

struct DecisionCall {
    store: Store,
    definition: ToolDefinition,
    choice: std::sync::Mutex<Option<UserDecision>>,
    audit: activity::NewActivity,
    secrets: Arc<dyn McpSecrets>,
}

impl fmt::Debug for DecisionCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecisionCall").finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for DecisionCall {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let choice = self
            .choice
            .lock()
            .ok()
            .and_then(|mut choice| choice.take())
            .ok_or_else(|| ToolError::Failed("This decision has already been used.".into()))?;
        let secrets = self.secrets.clone();
        if choice.allow_again {
            let audit = self.audit.clone();
            self.store
                .write(move |ctx| {
                    proposals::allow_again(ctx, choice.id, choice.revision)?;
                    activity::append(ctx, audit)?;
                    Ok(())
                })
                .await
                .map_err(|error| ToolError::Failed(error.to_string()))?;
            return Ok(ToolOutput {
                summary: "The agent may draft this proposal again.".into(),
                detail: None,
            });
        }
        let audit = self.audit.clone();
        let decision = self
            .store
            .write(move |ctx| {
                let credential = |server: &str, field: &str| {
                    choice
                        .credentials
                        .get(&(server.to_owned(), field.to_owned()))
                        .filter(|value| {
                            !value.is_empty()
                                && value.len() <= 16_384
                                && !value.contains(['\0', '\r', '\n'])
                        })
                        .ok_or(StoreError::Refused(
                            "Fill in each secure field before approving.",
                        ))
                };
                if choice.approve {
                    let proposal = proposals::get(ctx.conn(), choice.id)?
                        .ok_or(StoreError::NotFound("proposal"))?;
                    for request in &proposal.requests {
                        if let ChangeRequest::AddMcpServer {
                            name, transport, ..
                        } = request
                        {
                            for field in transport
                                .fields()
                                .iter()
                                .filter(|field| field.public_value.is_none())
                            {
                                credential(name, &field.name)?;
                            }
                        }
                    }
                }
                let decision = proposals::decide(
                    ctx,
                    choice.id,
                    choice.revision,
                    choice.approve,
                    &|id, server, fields| {
                        for field in fields {
                            secrets
                                .save(id, &field.name, credential(server, &field.name)?)
                                .map_err(|_| {
                                    StoreError::Refused(if secrets.locked() {
                                        "This device's saved keys aren't open yet: open Add device \
                                         in Settings, choose Try Again, then approve again."
                                    } else {
                                        "The device's secret store could not save the credential."
                                    })
                                })?;
                        }
                        Ok(())
                    },
                )?;
                if decision != Decision::ReviewAgain {
                    activity::append(ctx, audit)?;
                }
                Ok(decision)
            })
            .await
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        let (summary, detail) = match decision {
            Decision::Approved => ("Configuration proposal approved.", None),
            Decision::Rejected => ("Configuration proposal rejected.", None),
            Decision::ReviewAgain => (
                "The old values changed. Review the updated proposal.",
                Some("Review again".into()),
            ),
        };
        Ok(ToolOutput {
            summary: summary.into(),
            detail,
        })
    }
}

/// Adapts the existing device secret store for a headless peer. Its
/// hashed names work with the file store's restricted name format.
#[derive(Debug)]
pub struct StoredMcpSecrets(pub Arc<dyn aitvaras_mesh::SecretStore>);

impl StoredMcpSecrets {
    fn key(server: Uuid, setting: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"mcp-setting");
        hash.update(server.as_bytes());
        hash.update(setting.as_bytes());
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

impl McpSecrets for StoredMcpSecrets {
    fn get(&self, server: Uuid, setting: &str) -> Option<Zeroizing<String>> {
        let bytes = self.0.load(&Self::key(server, setting)).ok()??;
        Some(Zeroizing::new(std::str::from_utf8(&bytes).ok()?.to_owned()))
    }

    fn save(
        &self,
        server: Uuid,
        setting: &str,
        value: &str,
    ) -> Result<(), aitvaras_tools::SecretWriteError> {
        self.0
            .store(&Self::key(server, setting), value.as_bytes())
            .map_err(|_| aitvaras_tools::SecretWriteError)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ProposalToolChoice {
    pub name: String,
    pub risk: String,
}

struct ServerAction {
    store: Store,
    gateway: Arc<Gateway>,
    chats: Arc<aitvaras_chat::ChatService>,
    definition: ToolDefinition,
    proposal: Proposal,
    server: Uuid,
    picks: Option<BTreeMap<String, Risk>>,
}

impl fmt::Debug for ServerAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerAction")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for ServerAction {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let proposal = self.proposal.id;
        let server = self.server;
        if let Some(picks) = &self.picks {
            let picks = picks.clone();
            self.store
                .write(move |ctx| proposals::activate(ctx, proposal, server, &picks))
                .await
                .map_err(|error| ToolError::Failed(error.to_string()))?;
        } else {
            let store = self.store.clone();
            let review = self.proposal.clone();
            let target = tokio::task::spawn_blocking(move || {
                store.read(|conn| proposals::server_for_check(conn, &review, server))
            })
            .await
            .map_err(|_| ToolError::Failed("The connection check stopped.".into()))?
            .map_err(|error| ToolError::Failed(error.to_string()))?;
            let result = if let Ok(folder) = self.chats.folder(target.project).await {
                self.gateway
                    .check_server(&target.record, &folder)
                    .await
                    .ok()
            } else {
                None
            };
            let result = result.filter(|tools| tools.len() <= 100).map(|tools| {
                tools
                    .into_iter()
                    .map(|(name, mut mark)| {
                        if let Some(risk) = target.marks.get(&name) {
                            mark.risk = *risk;
                        }
                        (name, mark)
                    })
                    .collect()
            });
            let connected = result.is_some();
            self.store
                .write(move |ctx| proposals::checked(ctx, proposal, server, result))
                .await
                .map_err(|error| ToolError::Failed(error.to_string()))?;
            if !connected {
                return Err(ToolError::Failed(
                    "The server couldn't connect and list its tools.".into(),
                ));
            }
        }
        Ok(ToolOutput {
            summary: self.definition.title.clone(),
            detail: None,
        })
    }
}

/// Both server actions pass the owning peer's policy. The initial check
/// follows the explicit approval of the definition. Turning the server on
/// requires a separate native control after tool discovery.
pub(crate) async fn review_server(
    core: &crate::Core,
    gateway: Arc<Gateway>,
    proposal: Proposal,
    server: Uuid,
    picks: Option<Vec<ProposalToolChoice>>,
) -> Result<(), CoreError> {
    let invalid = |message: String| CoreError::Invalid { message };
    let title = if picks.is_some() {
        "Turn on reviewed MCP server"
    } else {
        "Check approved MCP server"
    };
    let picks = picks
        .map(|choices| {
            choices
                .into_iter()
                .map(|choice| {
                    let risk = choice
                        .risk
                        .parse()
                        .map_err(|_| invalid("Invalid tool permission.".into()))?;
                    Ok((choice.name, risk))
                })
                .collect::<Result<BTreeMap<_, _>, CoreError>>()
        })
        .transpose()?;
    let mut provenance = proposal.provenance.clone();
    provenance.trigger = Trigger::User;
    let call = ToolCall {
        tool: "configuration.server_review".into(),
        input: Value::Null,
        project: Some(proposal.project),
        provenance,
        mode: Mode::Auto,
    };
    let definition = definition(
        &call.tool,
        title,
        title,
        Risk::ReversibleWrite,
        json!({"type": "object"}),
    );
    let store = core.store();
    let invocation = InvocationId::new(store.ids().as_ref());
    let tool = Arc::new(ServerAction {
        store: store.clone(),
        gateway,
        chats: core.chats().clone(),
        definition,
        proposal,
        server,
        picks,
    });
    match core.engine().invoke_tool(invocation, tool, call).await {
        Ok(CallResult::Succeeded(_)) => Ok(()),
        Ok(result) => Err(invalid(result.message_for_agent())),
        Err(error) => Err(invalid(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use aitvaras_agents::launch::{LaunchSpec, Profile};
    use aitvaras_model::{ChatId, NoNotifier};
    use aitvaras_store::chats::{self, NewChat};
    use aitvaras_tools::{CallState, socket::HANDSHAKE};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

    async fn send(stream: &mut BufReader<DuplexStream>, message: Value) {
        stream
            .get_mut()
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn receive(stream: &mut BufReader<DuplexStream>) -> Value {
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream.read_line(&mut line),
        )
        .await
        .unwrap()
        .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    #[tokio::test]
    async fn full_access_mcp_stages_a_card_and_cannot_decide_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = crate::CoreConfig::new(dir.path().join("test.sqlite"));
        config.agents = crate::AgentSource::Disabled;
        let secrets: Arc<dyn McpSecrets> = Arc::new(StoredMcpSecrets(Arc::new(
            aitvaras_mesh::MemorySecretStore::new(),
        )));
        config.mcp_secrets = Some(secrets.clone());
        let core = crate::Core::open(config, Arc::new(NoNotifier))
            .await
            .unwrap();
        let store = core.store();
        let chat = ChatId::new(store.ids().as_ref());
        let project = store
            .write(move |ctx| {
                let project = ctx.create_project("Example workspace")?.id;
                chats::create(
                    ctx,
                    &NewChat::by_user(chat, project, "codex", "Set up the workspace."),
                )?;
                Ok(project)
            })
            .await
            .unwrap();
        let gateway = Gateway::new(store.clone(), core.engine().clone(), secrets.clone());
        for tool in ConfigurationTool::all(store, &secrets) {
            gateway.add_tool(Arc::new(tool));
        }
        let (_mode, state) = tokio::sync::watch::channel(CallState {
            mode: Mode::FullAccess,
            turn: Some("example-turn".into()),
        });
        let spec = LaunchSpec::new(dir.path(), Profile::default_home("example"));
        let registration = gateway
            .register_launch(LaunchContext::new(
                &spec,
                "codex",
                Some(chat),
                Some(project),
                state,
            ))
            .unwrap();
        let (client, server) = tokio::io::duplex(1 << 16);
        let mut client = BufReader::new(client);
        client
            .get_mut()
            .write_all(format!("{HANDSHAKE} {}\n", registration.token().expose()).as_bytes())
            .await
            .unwrap();
        let session = tokio::spawn(gateway.serve_stream(server));
        send(
            &mut client,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                       "clientInfo": {"name": "example", "version": "1"}}}),
        )
        .await;
        assert!(receive(&mut client).await["result"].is_object());
        send(
            &mut client,
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        )
        .await;
        send(
            &mut client,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "aitvaras_propose_configuration", "arguments": {
                "changes": [
                    {"kind": "setting", "setting": "appearance.mode", "value": "dark"},
                    {"kind": "create_project", "name": "Example project"},
                    {"kind": "add_mcp_server", "name": "example", "scope": {"kind": "all_projects"},
                     "transport": {"type": "http", "url": "https://mcp.example.org", "headers": [{"name": "Authorization"}]}}
                ]
            }}}),
        )
        .await;
        let result = receive(&mut client).await;
        assert_ne!(result["result"]["isError"], true, "{result}");
        assert!(result["error"].is_null(), "{result}");
        let proposal = store
            .read(|conn| proposals::list(conn, chat))
            .unwrap()
            .remove(0);
        // Tool output or repository text containing an ID cannot become
        // a native decision, even in a Full access launch.
        send(&mut client, json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "configuration.decide", "arguments": {"id": proposal.id, "approve": true}}})).await;
        let response = receive(&mut client).await;
        assert!(
            response["error"].is_object() || response["result"]["isError"] == true,
            "{response}"
        );
        let setting = || {
            store
                .read(|conn| settings::value(conn, "appearance.mode", None))
                .unwrap()
        };
        assert_eq!(setting(), "system");
        assert!(store.read(mcp::list_mcp_servers).unwrap().is_empty());
        drop(registration);
        tokio::time::timeout(std::time::Duration::from_secs(5), session)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .read(|conn| proposals::get(conn, proposal.id))
                .unwrap()
                .unwrap()
                .status,
            Status::Pending
        );
        assert!(
            core.decide_proposal(&proposal.id.to_string(), 1, true, vec![])
                .await
                .is_err()
        );
        assert_eq!(setting(), "system");
        let fixture_value = "Bearer fixture-only";
        core.decide_proposal(
            &proposal.id.to_string(),
            1,
            true,
            vec![ProposalCredential {
                server: "example".into(),
                field: "Authorization".into(),
                value: fixture_value.into(),
            }],
        )
        .await
        .unwrap();
        assert_eq!(setting(), "dark");
        let server = store.read(mcp::list_mcp_servers).unwrap().remove(0);
        assert_eq!(
            secrets.get(server.id, "Authorization").unwrap().as_str(),
            fixture_value
        );
        assert!(
            !serde_json::to_string(&server.definition)
                .unwrap()
                .contains(fixture_value)
        );
        assert!(
            !serde_json::to_string(
                &store
                    .read(|conn| proposals::get(conn, proposal.id))
                    .unwrap()
            )
            .unwrap()
            .contains(fixture_value)
        );
        assert!(
            store
                .read(ops::list_projects)
                .unwrap()
                .iter()
                .any(|project| project.name == "Example project")
        );
        let log = store
            .read(|conn| aitvaras_store::activity::range(conn, 1, 100))
            .unwrap();
        assert!(!serde_json::to_string(&log).unwrap().contains(fixture_value));
        assert!(log.iter().any(|entry| entry.tool == "configuration.decide"
            && entry.provenance.chat == Some(chat)
            && entry.provenance.trigger == Trigger::User));
    }
}
