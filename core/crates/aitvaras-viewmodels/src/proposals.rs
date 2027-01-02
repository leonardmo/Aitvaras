//! Agent-facing configuration tools and the separate user decision action.

use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use aitvaras_agents::{AgentKind, skills};
use aitvaras_model::StoredMark;
use aitvaras_model::settings::{REGISTRY, SettingKind, ValueType};
use aitvaras_model::{
    ApprovalScope, CONFIGURATION_PROPOSAL_TOOL, ConnectProblem, DecidedBy, InvocationId,
    McpTransport, Mode, Outcome, ProjectId, Provenance, READ_SETTINGS_TOOL, Risk, SettingValue,
    Tool, ToolDefinition, ToolError, ToolOutput, Trigger,
};
use aitvaras_policy::{CallResult, Engine, ToolCall};
use aitvaras_store::mcp::McpServerRecord;
use aitvaras_store::proposals::{
    self, Asks, ChangeRequest, Decision, Proposal, ServerCheck, Status, Transport,
};
use aitvaras_store::skill_text::{LineChange, SkillCard};
use aitvaras_store::{Change, Store, StoreError, activity, mcp, ops, settings};
use aitvaras_tools::{AitvarasTool, Gateway, LaunchContext, McpSecrets};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::CoreError;

#[derive(Clone, Debug)]
pub(crate) struct ConfigurationTool {
    store: Store,
    secrets: Arc<dyn McpSecrets>,
    /// Where General's chats work ([`crate::permissions::entry`]).
    workspace: PathBuf,
    submit: bool,
}

impl ConfigurationTool {
    pub(crate) fn all(store: &Store, secrets: &Arc<dyn McpSecrets>, workspace: &Path) -> [Self; 2] {
        [false, true].map(|submit| Self {
            store: store.clone(),
            secrets: secrets.clone(),
            workspace: workspace.to_owned(),
            submit,
        })
    }
}

impl AitvarasTool for ConfigurationTool {
    fn for_launch(&self, launch: &LaunchContext) -> Option<Arc<dyn Tool>> {
        // The store would refuse every call.
        if self.submit && !launch.proposes() {
            return None;
        }
        let project = launch.project?;
        let chat = launch.chat?;
        let input = launch.state.borrow().turn.clone();
        // Not for a launch that writes nowhere: Lockdown and background jobs.
        let skills = launch
            .writing()
            .and(aitvaras_chat::parse_agent(&launch.agent).ok())
            .map(|agent| (launch.cwd.clone(), agent));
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
                "Change Aitvaras's settings, projects, permissions, MCP servers and model servers. This is the only way: your CLI's own setup (/mcp, claude mcp add, codex mcp, its config files) doesn't reach Aitvaras chats, so never send the user to a terminal or a slash command for it. When asked to connect a service or add an MCP server, find its address and submit it here. Submit all requested changes together in one proposal. Only the user can approve this card. Continue the conversation while it waits. Use aitvaras_read_settings for setting IDs, values and project IDs. Use null to reset a setting. If each new worktree of the project needs the same setup first, such as installing dependencies, propose the setting project.setup.command. The user signs in to a hosted server in the browser: its card has Connect and then Sign In, and once it is connected you are told and can use its tools. The card asks for a key only if the server has no browser sign-in, so don't ask the user for one; if you know which header or environment fields its key goes into, supply their names. Use public_value only for known public configuration. Never put credentials into arguments or URLs. To add a skill to this project or change one, propose write_skill: its folder is read-only for you.",
                Risk::ReversibleWrite,
                proposal_schema(skills.is_some()),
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
            workspace: self.workspace.clone(),
            skills,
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

fn proposal_schema(skills: bool) -> Value {
    // The Rust types independently enforce the wire format, including
    // unknown fields. Tool clients vary in how strictly they use the schema.
    let fields = json!({"type": "array", "items": {"type": "object", "required": ["name"],
        "additionalProperties": false, "properties": {"name": {"type": "string"},
            "public_value": {"type": "string", "description": "Optional public value. Omit for credentials."}}}});
    let link_project = json!({"type": "object", "required": ["kind", "project", "reads"], "additionalProperties": false,
                 "description": "Ask to let chats of one project read another project's files. Use the current project's ID and one from aitvaras_find_projects. Go on without it if the user doesn't answer.",
                 "properties": {"kind": {"const": "link_project"}, "project": {"type": "string"}, "reads": {"type": "string"}}});
    let allow_command = json!({"type": "object", "required": ["kind", "project", "command"], "additionalProperties": false,
                 "description": "Ask to let chats on Pi run one exact command in the current project's folder without asking each time, such as a test run. One program with its arguments: no pipes, redirects, variables or globs.",
                 "properties": {"kind": {"const": "allow_command"}, "project": {"type": "string"}, "command": {"type": "string"}}});
    let allow_host = json!({"type": "object", "required": ["kind", "project", "host"], "additionalProperties": false,
                 "description": "Ask to let every command in the current project reach one more host over HTTPS, for good, such as the package server its builds fetch from. For a single command use run_with_hosts instead.",
                 "properties": {"kind": {"const": "allow_host"}, "project": {"type": "string"}, "host": {"type": "string"}}});
    let start_chat = json!({"type": "object", "required": ["kind", "project", "message"], "additionalProperties": false,
                 "description": "Propose to continue in a new chat of another project. The user reads the whole message first, so make it complete on its own.",
                 "properties": {"kind": {"const": "start_chat"}, "project": {"type": "string"}, "message": {"type": "string", "maxLength": 8192}}});
    let remove_model_server = json!({"type": "object", "required": ["kind", "server"], "additionalProperties": false,
                 "properties": {"kind": {"const": "remove_model_server"}, "server": {"type": "string"}}});
    let add_model_server = json!({"type": "object", "required": ["kind", "address"], "additionalProperties": false,
                 "description": "Add a server on this device or its network that runs local models, such as Ollama (http://localhost:11434), LM Studio or llama.cpp. Only the user can say that a server is their own machine.",
                 "properties": {"kind": {"const": "add_model_server"}, "name": {"type": "string"}, "address": {"type": "string"}}});
    let add_mcp_server = json!({"type": "object", "required": ["kind", "name", "transport", "scope"], "additionalProperties": false,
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
    }});
    let mut schema = json!({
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
                allow_command,
                allow_host,
                start_chat,
                add_model_server,
                remove_model_server,
                {"type": "object", "required": ["kind", "server"], "additionalProperties": false,
                 "properties": {"kind": {"const": "remove_mcp_server"}, "server": {"type": "string"}}},
                {"type": "object", "required": ["kind", "server", "project", "enabled"], "additionalProperties": false,
                 "properties": {"kind": {"const": "set_mcp_project_enabled"}, "server": {"type": "string"},
                                "project": {"type": "string"}, "enabled": {"type": "boolean"}}},
                {"type": "object", "required": ["kind", "server", "tool", "risk"], "additionalProperties": false,
                 "properties": {"kind": {"const": "set_mcp_tool_mark"}, "server": {"type": "string"}, "tool": {"type": "string"},
                                "risk": {"enum": ["read", "reversibleWrite", "confirmable"]}}},
                add_mcp_server
            ]}}
        }
    });
    if skills && let Some(kinds) = schema["properties"]["changes"]["items"]["oneOf"].as_array_mut()
    {
        kinds.push(json!({"type": "object", "required": ["kind", "project", "name", "content"], "additionalProperties": false,
            "description": "Add a skill to the current project for your kind of agent, or replace the one with this name. The user reads the whole text. New chats load it once they approve.",
            "properties": {"kind": {"const": "write_skill"}, "project": {"type": "string"},
                "name": {"type": "string", "description": "1 to 64 lowercase letters, digits and hyphens."},
                "content": {"type": "string", "maxLength": aitvaras_store::skill_text::MAX_SKILL_BYTES,
                    "description": "The whole SKILL.md: a header of plain `key: value` lines between two lines of ---, with the same name and a description, then the instructions."}}}));
    }
    schema
}

#[derive(Debug)]
struct ConfigurationCall {
    store: Store,
    definition: ToolDefinition,
    project: ProjectId,
    provenance: Provenance,
    secrets: Arc<dyn McpSecrets>,
    workspace: PathBuf,
    /// The folder the chat works in, and for which agent its skills are.
    skills: Option<(PathBuf, AgentKind)>,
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

impl ConfigurationCall {
    /// Where the skill `name` goes, and the text that is there now.
    async fn skill(&self, name: String) -> Result<(String, String, Option<String>), ToolError> {
        let (folder, agent) = self
            .skills
            .clone()
            .ok_or_else(|| ToolError::InvalidInput("This chat can't add a skill.".to_owned()))?;
        if !skills::is_name(&name) {
            return Err(ToolError::InvalidInput(
                "Name the skill with 1 to 64 lowercase letters, digits and hyphens.".into(),
            ));
        }
        let shown = (
            folder.display().to_string(),
            agent.skill_file(&name).display().to_string(),
        );
        let before = tokio::task::spawn_blocking(move || skills::read(&folder, agent, &name))
            .await
            .map_err(|_| ToolError::Failed("Reading the skill stopped.".into()))?
            .map_err(|error| {
                ToolError::Failed(format!("The project's skills can't be changed: {error}."))
            })?;
        Ok((shown.0, shown.1, before))
    }
}

/// The skills of a proposal: with `check`, whether each can still be written
/// as the card showed it, else writes them.
pub(crate) fn write_skills(proposal: &Proposal, check: bool) -> Result<(), CoreError> {
    let invalid = |message: String| CoreError::Invalid { message };
    for request in &proposal.requests {
        let ChangeRequest::WriteSkill {
            name,
            content,
            before,
            folder,
            ..
        } = request
        else {
            continue;
        };
        let agent = proposal.provenance.agent.as_deref().unwrap_or_default();
        let agent = aitvaras_chat::parse_agent(agent).map_err(|_| CoreError::not_found("agent"))?;
        let folder = Path::new(folder);
        if !check {
            skills::write(folder, agent, name, content, before.as_deref()).map_err(|error| {
                invalid(format!(
                    "Approved, but the skill {name} wasn't written: {error}."
                ))
            })?;
            continue;
        }
        let now = skills::read(folder, agent, name)
            .map_err(|error| invalid(format!("The skill {name} can't be written: {error}.")))?;
        if now != *before {
            return Err(invalid(format!(
                "The skill {name} changed meanwhile. Reject this and ask for it again."
            )));
        }
    }
    Ok(())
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
            let mut request: Submission = serde_json::from_value(input).map_err(|_| {
                ToolError::InvalidInput("Use the proposal's configuration schema.".into())
            })?;
            let project = self.project;
            let provenance = self.provenance.clone();
            let chat = provenance
                .chat
                .ok_or_else(|| ToolError::Failed("No chat for this proposal.".into()))?;
            for change in &mut request.changes {
                if let ChangeRequest::AllowCommand {
                    project,
                    command,
                    folder,
                } = change
                {
                    let entry =
                        crate::permissions::entry(&self.store, &self.workspace, *project, command)
                            .await?;
                    (*command, *folder) = (entry.command, entry.folder);
                }
                if let ChangeRequest::WriteSkill {
                    name,
                    file,
                    before,
                    folder,
                    ..
                } = change
                {
                    (*folder, *file, *before) = self.skill(name.clone()).await?;
                }
                if let ChangeRequest::AllowHost { host, .. } = change {
                    *host = aitvaras_tools::network::host_name(host).ok_or_else(|| {
                        ToolError::InvalidInput(
                            "`host` takes one full public name such as downloads.example.org, \
                             without a scheme, port, path or wildcard."
                                .into(),
                        )
                    })?;
                }
            }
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
                            ValueType::Command { .. } => json!("shell command"),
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
                    let models: Vec<_> = aitvaras_store::model_servers::list(conn)?.iter()
                        .map(|server| json!({"id": server.id, "name": server.name})).collect();
                    Ok(json!({"settings": entries, "projects": ops::list_projects(conn)?, "mcpServers": servers, "modelServers": models}).to_string())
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
    /// For a hosted server, what its card shows instead of the lines above.
    pub connect: Option<ProposalConnectView>,
    /// For a skill, its text instead of `before` and `after`.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub skill: Option<ProposalSkillView>,
}

/// A skill an agent wants to add to its project or change (#195).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProposalSkillView {
    pub name: String,
    /// Its file in the project.
    pub file: String,
    pub replaces: bool,
    pub lines: Vec<ProposalSkillLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProposalSkillLine {
    pub change: SkillLineChange,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SkillLineChange {
    Same,
    Added,
    Removed,
}

impl From<SkillCard> for ProposalSkillView {
    fn from(skill: SkillCard) -> Self {
        ProposalSkillView {
            name: skill.name,
            file: skill.file,
            replaces: skill.replaces,
            lines: skill
                .lines
                .into_iter()
                .map(|line| ProposalSkillLine {
                    change: match line.change {
                        LineChange::Same => SkillLineChange::Same,
                        LineChange::Added => SkillLineChange::Added,
                        LineChange::Removed => SkillLineChange::Removed,
                    },
                    text: line.text,
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProposalConnectView {
    pub name: String,
    pub address: String,
    pub scope: String,
    pub location: String,
    /// `name: value` of each header the agent chose a public value for.
    #[serde(default)]
    pub headers: Vec<String>,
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
    /// It was turned down, all of it or a server in it, and the agent hasn't made it again since: the row shows in the chat, with Allow
    /// Again until the user picked it.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub turned_down: bool,
    /// This call wasn't the one that made it: it was refused, because the
    /// proposal had been turned down before.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub refused: bool,
    /// The agent of the chat's parent turned it down, not the user.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub by_parent: bool,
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
        let turned_down = proposal.turned_down() && !proposal.repeated;
        let by_parent = proposal.by_parent;
        let view = ProposalView::from(proposal);
        ProposalLineView {
            id: view.id,
            revision: view.revision,
            answer,
            may_repeat: view.may_repeat,
            changes: view.changes,
            turned_down,
            refused: false,
            by_parent,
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
#[serde(rename_all = "camelCase")]
pub struct ProposalServerView {
    pub id: String,
    pub name: String,
    pub status: String,
    pub tools: Vec<crate::mcp_servers::ToolMarkView>,
    /// Hosted servers turn on by themselves once connected.
    #[serde(default)]
    pub hosted: bool,
    /// Waits for a browser sign-in on the device this chat runs on; its
    /// live state is in `subscribe_mcp_sign_ins` there.
    #[serde(default)]
    pub needs_sign_in: bool,
    /// Header names to ask a key for: only when it has no browser sign-in.
    #[serde(default)]
    pub keys: Vec<String>,
    /// Header names of a key the user may enter instead of trying again:
    /// the check failed, and not because of a key.
    #[serde(default)]
    pub other_keys: Vec<String>,
    /// `other_keys` replaces a key that is saved.
    #[serde(default)]
    pub has_key: bool,
    /// Why the check failed, as a sentence of Aitvaras's own. Not there
    /// where the step itself says it: a sign-in, or a first key. With
    /// `needs_sign_in`: why that sign-in couldn't start.
    #[serde(default)]
    pub problem: Option<String>,
}

/// What the card says about a failed check.
fn problem_shown(server: &proposals::ServerReview) -> Option<String> {
    let problem = server.problem.as_ref()?;
    match (server.asks, problem) {
        (_, ConnectProblem::SignInNeeded) | (Some(Asks::Key), ConnectProblem::KeyMissing) => None,
        _ => Some(problem.sentence()),
    }
}

impl From<Proposal> for ProposalView {
    fn from(proposal: Proposal) -> Self {
        // Whether each server takes a key now, and has one.
        let keyed: Vec<_> = proposal
            .servers
            .iter()
            .map(|server| (proposal.takes_key(server), proposal.has_key(server)))
            .collect();
        // The details would say that it was added.
        let mut diff = proposal.diff;
        for (request, change) in proposal.requests.iter().zip(&mut diff) {
            if let ChangeRequest::AddMcpServer { name, .. } = request
                && proposal
                    .servers
                    .iter()
                    .any(|server| server.name == *name && server.check == ServerCheck::Declined)
            {
                change.after = "Not added: declined before it was connected".into();
                change.warning = None;
                change.connect = None;
            }
        }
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
                .zip(keyed)
                .filter(|(server, _)| server.check != ServerCheck::Declined)
                .map(|(server, (takes_key, has_key))| {
                    let problem = problem_shown(&server);
                    let (keys, other_keys) = match server.asks {
                        _ if !takes_key => (Vec::new(), Vec::new()),
                        Some(_) => (server.keys, Vec::new()),
                        None => (Vec::new(), server.keys),
                    };
                    let views = |tools: BTreeMap<String, StoredMark>| {
                        tools
                            .into_iter()
                            .map(|(tool, mark)| crate::mcp_servers::ToolMarkView {
                                tool,
                                mark: mark.risk.into(),
                            })
                            .collect()
                    };
                    let (status, tools) = match server.check {
                        ServerCheck::Waiting => ("waiting", Vec::new()),
                        ServerCheck::Failed => ("failed", Vec::new()),
                        ServerCheck::Ready(tools) => ("ready", views(tools)),
                        ServerCheck::Enabled => ("enabled", views(server.tools)),
                        ServerCheck::Declined => ("declined", Vec::new()),
                    };
                    ProposalServerView {
                        id: server.id.to_string(),
                        name: server.name,
                        status: status.into(),
                        tools,
                        hosted: server.hosted,
                        needs_sign_in: server.asks == Some(Asks::SignIn),
                        keys,
                        other_keys,
                        has_key,
                        problem,
                    }
                })
                .collect(),
            fields: if proposal.status == Status::Pending {
                proposal
                    .requests
                    .iter()
                    .filter_map(|request| match request {
                        // A hosted server is asked for a key only if it
                        // has no browser sign-in.
                        ChangeRequest::AddMcpServer {
                            name,
                            transport: transport @ Transport::Stdio { .. },
                            ..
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
            changes: diff
                .into_iter()
                .map(|change| ProposalChangeView {
                    label: change.label,
                    before: change.before,
                    after: change.after,
                    warning: change.warning,
                    connect: change.connect.map(|connect| ProposalConnectView {
                        name: connect.name,
                        address: connect.address,
                        scope: connect.scope,
                        location: connect.location,
                        headers: connect.headers,
                    }),
                    skill: change.skill.map(Into::into),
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
        chat_mode: false,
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
                        .filter(|value| is_credential(value))
                        .ok_or(StoreError::Refused(
                            "Fill in each secure field before approving.",
                        ))
                };
                if choice.approve {
                    let proposal = proposals::get(ctx.conn(), choice.id)?
                        .ok_or(StoreError::NotFound("proposal"))?;
                    for request in &proposal.requests {
                        if let ChangeRequest::AddMcpServer {
                            name,
                            transport: transport @ Transport::Stdio { .. },
                            ..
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
                            let value = credential(server, &field.name)?;
                            save_credential(secrets.as_ref(), id, &field.name, value)?;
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
    secrets: Arc<dyn McpSecrets>,
    proposal: Proposal,
    server: Uuid,
    step: ServerStep,
    /// The check failed, and the card has the reason.
    failed: AtomicBool,
}

/// What came of a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reviewed {
    Done,
    /// The check failed; the reason is on the card, so nobody says it twice.
    Failed,
}

/// What the user's control does with an approved server.
pub(crate) enum ServerStep {
    Check,
    TurnOn(BTreeMap<String, Risk>),
    /// The key's headers, by name.
    Keys {
        values: BTreeMap<String, Zeroizing<String>>,
        /// The device the user entered it on, if not this one.
        from: Option<String>,
    },
    /// Removes a server that isn't connected yet.
    Decline {
        from: Option<String>,
    },
}

impl ServerStep {
    pub(crate) fn turn_on(picks: Vec<ProposalToolChoice>) -> Result<Self, CoreError> {
        picks
            .into_iter()
            .map(|choice| {
                let risk = choice.risk.parse().map_err(|_| CoreError::Invalid {
                    message: "Invalid tool permission.".into(),
                })?;
                Ok((choice.name, risk))
            })
            .collect::<Result<_, _>>()
            .map(Self::TurnOn)
    }

    pub(crate) fn key_values(keys: Vec<ProposalCredential>) -> BTreeMap<String, Zeroizing<String>> {
        keys.into_iter()
            .filter(|key| !key.value.trim().is_empty())
            .map(|key| (key.field.clone(), header_value(&key.field, key.value)))
            .collect()
    }
}

/// What the user typed, as `header` takes it.
pub(crate) fn header_value(header: &str, value: String) -> Zeroizing<String> {
    if header.trim().eq_ignore_ascii_case("authorization") {
        bearer(value)
    } else {
        Zeroizing::new(Zeroizing::new(value).trim().to_owned())
    }
}

/// A bare key in `Authorization` is a bearer token, as MCP servers expect
/// it.
pub(crate) fn bearer(key: String) -> Zeroizing<String> {
    let key = Zeroizing::new(key);
    let key = key.trim();
    Zeroizing::new(if key.is_empty() || key.contains(' ') {
        key.to_owned()
    } else {
        format!("Bearer {key}")
    })
}

pub(crate) fn is_credential(value: &str) -> bool {
    !value.is_empty() && value.len() <= 16_384 && !value.contains(['\0', '\r', '\n'])
}

pub(crate) fn save_credential(
    secrets: &dyn McpSecrets,
    server: Uuid,
    field: &str,
    value: &str,
) -> Result<(), StoreError> {
    secrets.save(server, field, value).map_err(|_| {
        StoreError::Refused(if secrets.locked() {
            "This device's saved keys aren't open yet: open Add device in Settings, choose Try \
             Again, then try again."
        } else {
            "The device's secret store could not save the credential."
        })
    })
}

/// How many keys of the user's a web server takes.
pub(crate) fn key_count(server: &McpServerRecord) -> usize {
    match &server.definition.transport {
        McpTransport::Http { headers, .. } => headers
            .iter()
            .filter(|setting| setting.value == SettingValue::Secret)
            .count(),
        McpTransport::Stdio { .. } => 0,
    }
}

/// What the activity log says. A server that got a key and still wants a
/// sign-in didn't accept the key.
pub(crate) fn problem_logged(problem: &ConnectProblem, server: &McpServerRecord) -> ToolError {
    ToolError::Failed(
        match problem {
            ConnectProblem::SignInNeeded if key_count(server) > 0 => &ConnectProblem::KeyRefused,
            problem => problem,
        }
        .sentence(),
    )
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
        if let ServerStep::Decline { .. } = &self.step {
            self.store
                .write(move |ctx| proposals::decline_server(ctx, proposal, server))
                .await
                .map_err(|error| ToolError::Failed(error.to_string()))?;
            // Its open sign-in ends here, too.
            self.gateway.forget_removed().await;
            return Ok(ToolOutput {
                summary: self.definition.title.clone(),
                detail: None,
            });
        }
        if let ServerStep::Keys { values: keys, .. } = &self.step {
            let (keys, secrets) = (keys.clone(), self.secrets.clone());
            self.store
                .write(move |ctx| {
                    proposals::add_keys(ctx, proposal, server, &|id, _, fields| {
                        // All of them before the first is saved.
                        let values: Vec<_> = fields
                            .iter()
                            .map(|field| {
                                keys.get(&field.name)
                                    .filter(|value| is_credential(value))
                                    .map(|value| (&field.name, value))
                                    .ok_or(StoreError::Refused("Enter the server's key."))
                            })
                            .collect::<Result<_, _>>()?;
                        for (name, value) in values {
                            save_credential(secrets.as_ref(), id, name, value)?;
                        }
                        Ok(())
                    })
                })
                .await
                .map_err(|error| ToolError::Failed(error.to_string()))?;
        } else if let ServerStep::TurnOn(picks) = &self.step {
            let picks = picks.clone();
            self.store
                .write(move |ctx| proposals::activate(ctx, proposal, server, &picks))
                .await
                .map_err(|error| ToolError::Failed(error.to_string()))?;
        } else {
            let mut changes = self.store.subscribe();
            let store = self.store.clone();
            let review = self.proposal.clone();
            let target = tokio::task::spawn_blocking(move || {
                store.read(|conn| proposals::server_for_check(conn, &review, server))
            })
            .await
            .map_err(|_| ToolError::Failed("The connection check stopped.".into()))?
            .map_err(|error| ToolError::Failed(error.to_string()))?;
            let review = self
                .proposal
                .servers
                .iter()
                .find(|review| review.id == server)
                .ok_or_else(|| ToolError::Failed("The connection check stopped.".into()))?;
            // Only a command runs in the project's folder, so a hosted
            // server connects without one too.
            let place = if review.hosted {
                ProjectId::GENERAL
            } else {
                target.project
            };
            let result = match self.chats.folder(place).await {
                Ok(folder) => {
                    let checked = tokio::select! {
                        checked = self.gateway.check_server(&target.record, &folder) => checked,
                        () = removed(&self.store, server, &mut changes) => {
                            self.failed.store(true, Ordering::Relaxed);
                            return Err(ToolError::Failed(
                                "The server was declined during the check.".into(),
                            ));
                        }
                    };
                    checked.map_err(|error| error.problem())
                }
                Err(_) => Err(ConnectProblem::Folder),
            };
            let result = match result {
                Ok(tools) => Ok(tools
                    .into_iter()
                    .map(|(name, mut mark)| {
                        if let Some(risk) = target.marks.get(&name)
                            // A hosted server turns on without a second
                            // look at its tools: the stricter mark counts.
                            && (!review.hosted || (*risk as u8) > (mark.risk as u8))
                        {
                            mark.risk = *risk;
                        }
                        (name, mark)
                    })
                    .collect()),
                Err(problem) => Err(problem),
            };
            let failed = result
                .as_ref()
                .err()
                .map(|problem| problem_logged(problem, &target.record));
            self.store
                .write(move |ctx| proposals::checked(ctx, proposal, server, result))
                .await
                .map_err(|error| ToolError::Failed(error.to_string()))?;
            if let Some(failed) = failed {
                self.failed.store(true, Ordering::Relaxed);
                return Err(failed);
            }
        }
        Ok(ToolOutput {
            summary: self.definition.title.clone(),
            detail: None,
        })
    }
}

/// Returns once the server is gone.
async fn removed(store: &Store, server: Uuid, changes: &mut broadcast::Receiver<Change>) {
    loop {
        match changes.recv().await {
            Ok(Change::McpServers) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            Ok(_) => continue,
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        }
        let store = store.clone();
        let found = tokio::task::spawn_blocking(move || {
            store.read(|conn| aitvaras_store::mcp::get_mcp_server(conn, server))
        });
        if matches!(found.await, Ok(Ok(None))) {
            return;
        }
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
    step: ServerStep,
) -> Result<Reviewed, CoreError> {
    let invalid = |message: String| CoreError::Invalid { message };
    let from_device = |from: &Option<String>| {
        from.as_ref()
            .map(|device| format!(" from device {device}"))
            .unwrap_or_default()
    };
    let title = match &step {
        ServerStep::Check => "Check approved MCP server".to_owned(),
        ServerStep::TurnOn(_) => "Turn on approved MCP server".to_owned(),
        ServerStep::Keys { from, .. } => {
            format!(
                "Save the key of an approved MCP server{}",
                from_device(from)
            )
        }
        ServerStep::Decline { from } => {
            let name = proposal.servers.iter().find(|review| review.id == server);
            format!(
                "Remove the unfinished MCP server {}{}",
                name.map(|review| review.name.as_str()).unwrap_or_default(),
                from_device(from)
            )
        }
    };
    let mut provenance = proposal.provenance.clone();
    provenance.trigger = Trigger::User;
    let call = ToolCall {
        tool: "configuration.server_review".into(),
        input: Value::Null,
        project: Some(proposal.project),
        provenance,
        chat_mode: false,
        mode: Mode::Auto,
    };
    let definition = definition(
        &call.tool,
        &title,
        &title,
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
        step,
        secrets: core.mcp_secrets.clone(),
        failed: AtomicBool::new(false),
    });
    match core
        .engine()
        .invoke_tool(invocation, tool.clone(), call)
        .await
    {
        Ok(CallResult::Succeeded(_)) => Ok(Reviewed::Done),
        Ok(CallResult::Failed(_)) if tool.failed.load(Ordering::Relaxed) => Ok(Reviewed::Failed),
        // The tool's own words, without the ones meant for an agent.
        Ok(CallResult::Failed(message)) => Err(invalid(message)),
        Ok(result) => Err(invalid(result.message_for_agent())),
        Err(error) => Err(invalid(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_log_calls_a_sign_in_wanted_despite_a_key_a_refused_key() {
        use aitvaras_model::{McpServerDefinition, Setting};
        let said = |value: Option<SettingValue>, problem: ConnectProblem| {
            let header = |value| Setting {
                name: "Authorization".into(),
                value,
            };
            let server = McpServerRecord {
                id: Uuid::nil(),
                definition: McpServerDefinition {
                    name: "tracker".into(),
                    transport: McpTransport::Http {
                        url: "https://mcp.example.org/mcp".into(),
                        headers: value.map(header).into_iter().collect(),
                    },
                    runs_locally_only: false,
                },
                pending_review: false,
                reviewed_definition: false,
                runs_on_device: None,
                all_projects: true,
            };
            problem_logged(&problem, &server).to_string()
        };
        let key = || Some(SettingValue::Secret);
        let wanted = ConnectProblem::SignInNeeded;
        let refused = ConnectProblem::KeyRefused.sentence();
        assert!(said(key(), wanted.clone()).contains(&refused));
        for value in [None, Some(SettingValue::Plain("a-team".into()))] {
            let said = said(value, wanted.clone());
            assert!(said.contains(&wanted.sentence()), "{said}");
        }
        assert!(said(key(), ConnectProblem::Timeout).contains("in time"));
    }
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

    /// A skill (#195) is written where the card says and as it says, only
    /// after the yes, and only while that is still what it replaces.
    #[tokio::test]
    async fn a_skill_is_written_once_the_user_approves_what_the_card_shows() {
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
        let site = dir.path().join("site");
        std::fs::create_dir(&site).unwrap();
        let chat = ChatId::new(store.ids().as_ref());
        let (project, other) = store
            .write(move |ctx| {
                let project = ctx.create_project("Site")?.id;
                let other = ctx.create_project("Shop")?.id;
                chats::create(ctx, &NewChat::by_user(chat, project, "claude", "Go"))?;
                Ok((project, other))
            })
            .await
            .unwrap();
        let tool = |writes: bool| {
            let (_mode, state) = tokio::sync::watch::channel(CallState {
                mode: Mode::FullAccess,
                turn: Some(uuid::Uuid::new_v4().to_string()),
            });
            let mut spec = LaunchSpec::new(&site, Profile::default_home("example"));
            spec.unsandboxed = writes;
            spec.policy = aitvaras_agents::PermissionPolicy::FullAccess;
            if !writes {
                spec.policy = aitvaras_agents::PermissionPolicy::Lockdown;
            }
            let launch = LaunchContext::new(&spec, "claude", Some(chat), Some(project), state);
            let [_, submit] = ConfigurationTool::all(store, &secrets, dir.path());
            submit.for_launch(&launch).unwrap()
        };
        let text = |rest: &str| format!("---\nname: tidy\ndescription: Tidies\n---\n\n{rest}\n");
        let change = |project: ProjectId, rest: &str| {
            json!({"changes": [{"kind": "write_skill", "project": project, "name": "tidy",
                "content": text(rest), "file": "../elsewhere", "folder": "/", "before": "x"}]})
        };
        // Lockdown isn't offered it, and can't do it anyway.
        let locked = tool(false);
        assert!(
            !locked
                .definition()
                .input_schema
                .to_string()
                .contains("write_skill")
        );
        assert!(locked.run(change(project, "One")).await.is_err());
        let open = tool(true);
        assert!(
            open.definition()
                .input_schema
                .to_string()
                .contains("write_skill")
        );
        assert!(
            open.run(change(other, "One")).await.is_err(),
            "another project"
        );

        let file = site.join(".claude/skills/tidy/SKILL.md");
        let card = || {
            let mut waiting = store
                .read(move |conn| proposals::waiting(conn, chat))
                .unwrap();
            waiting.remove(0)
        };
        open.run(change(project, "One")).await.unwrap();
        let first = card();
        let shown = first.diff[0].skill.clone().unwrap();
        // Whatever the agent said about where it goes and what is there.
        assert_eq!(shown.file, ".claude/skills/tidy/SKILL.md");
        assert!(!shown.replaces);
        let lines: Vec<_> = shown.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(lines.join("\n") + "\n", text("One"));
        assert!(!file.exists(), "nothing before the answer");
        core.decide_proposal(&first.id.to_string(), 1, true, vec![])
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text("One"));

        // Changed while the card waits: the yes was for something else.
        tool(true).run(change(project, "Two")).await.unwrap();
        let second = card();
        assert!(second.diff[0].skill.as_ref().unwrap().replaces);
        std::fs::write(&file, "the user's own").unwrap();
        let id = second.id.to_string();
        let refused = core.decide_proposal(&id, 1, true, vec![]).await;
        assert!(
            format!("{refused:?}").contains("changed meanwhile"),
            "{refused:?}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "the user's own");
        assert_eq!(card().id, second.id, "it still waits");
        core.decide_proposal(&id, 1, false, vec![]).await.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "the user's own");
    }

    /// An agent can only propose an entry of the list (#543). The card shows
    /// what would be stored, in the project's real folder, whatever the agent
    /// says about it.
    #[tokio::test]
    async fn an_agent_proposes_a_command_and_only_the_user_adds_it() {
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
        let folder = dir.path().canonicalize().unwrap().display().to_string();
        let chat = ChatId::new(store.ids().as_ref());
        let (project, other) = store
            .write({
                let folder = folder.clone();
                move |ctx| {
                    let project = ctx.create_project("Site")?.id;
                    let other = ctx.create_project("Shop")?.id;
                    for project in [project, other] {
                        chats::set_folder(ctx, project, Some(&folder))?;
                    }
                    chats::create(ctx, &NewChat::by_user(chat, project, "pi", "Test it."))?;
                    Ok((project, other))
                }
            })
            .await
            .unwrap();
        let propose_in = async |chat: ChatId, project: ProjectId, turn: &str, change: Value| {
            let (_mode, state) = tokio::sync::watch::channel(CallState {
                mode: Mode::FullAccess,
                turn: Some(turn.into()),
            });
            let spec = LaunchSpec::new(dir.path(), Profile::default_home("example"));
            let launch = LaunchContext::new(&spec, "pi", Some(chat), Some(project), state);
            let [_, submit] = ConfigurationTool::all(store, &secrets, dir.path());
            let tool = submit.for_launch(&launch).unwrap();
            tool.run(json!({ "changes": [change] })).await
        };
        // A chat that can't propose reads the settings, and isn't offered more.
        let (_mode, state) = tokio::sync::watch::channel(CallState {
            mode: Mode::Auto,
            turn: None,
        });
        let spec = LaunchSpec::new(dir.path(), Profile::default_home("example"));
        let launch = LaunchContext::new(&spec, "pi", Some(chat), Some(project), state);
        for proposes in [true, false] {
            let launch = launch.clone().with_proposals(proposes);
            let offered = ConfigurationTool::all(store, &secrets, dir.path())
                .map(|tool| tool.for_launch(&launch).is_some());
            assert_eq!(offered, [true, proposes]);
        }
        let propose =
            async |turn: &str, change: Value| propose_in(chat, project, turn, change).await;
        for command in [
            "npm test && id",
            "npm test > a",
            "rm a",
            "ls",
            "n\u{440}m test",
            "",
        ] {
            let change = json!({"kind": "allow_command", "project": project, "command": command});
            assert!(propose("bad", change).await.is_err(), "{command}");
        }
        let elsewhere = json!({"kind": "allow_command", "project": other, "command": "npm test"});
        assert!(propose("bad", elsewhere).await.is_err());

        let grants = || store.read(ops::active_grants).unwrap();
        let mut entries = Vec::new();
        for (turn, approve) in [("1", false), ("2", true)] {
            let command = format!("npm  'run' t{turn}");
            let change = json!({"kind": "allow_command", "project": project, "command": command,
                                "folder": "/somewhere/else"});
            propose(turn, change).await.unwrap();
            let card = store
                .read(move |conn| proposals::waiting(conn, chat))
                .unwrap()
                .remove(0);
            assert_eq!(card.diff[0].after, format!("npm run t{turn}\nin {folder}"));
            assert_eq!(
                card.diff[0].warning.as_deref(),
                Some(aitvaras_model::allowed::LIST_NOTE)
            );
            assert_eq!(grants(), entries, "nothing before the answer");
            core.decide_proposal(&card.id.to_string(), 1, approve, vec![])
                .await
                .unwrap();
            if approve {
                let entry = aitvaras_model::AllowedCommand {
                    command: format!("npm run t{turn}"),
                    folder: folder.clone(),
                };
                entries.push(entry.grant(project));
            }
            assert_eq!(grants(), entries);
        }

        // A host is written as the proxy compares it, and only a public name
        // is one (D31).
        let host = |host: &str| json!({"kind": "allow_host", "project": project, "host": host});
        for bad in [
            "https://downloads.example.org",
            "192.0.2.1",
            "*.example.org",
            "nas.local",
        ] {
            assert!(propose("bad", host(bad)).await.is_err(), "{bad}");
        }
        propose("host", host("Downloads.Example.org"))
            .await
            .unwrap();
        let card = store
            .read(move |conn| proposals::waiting(conn, chat))
            .unwrap()
            .remove(0);
        assert_eq!(card.diff[0].after, "downloads.example.org");
        assert!(card.diff[0].warning.is_some());
        core.decide_proposal(&card.id.to_string(), 1, true, vec![])
            .await
            .unwrap();
        let hosts = |of| {
            store
                .read(|conn| aitvaras_tools::network::project_hosts(conn, of))
                .unwrap()
        };
        assert_eq!(hosts(project), ["downloads.example.org"]);
        assert!(hosts(other).is_empty());

        // General's chats have a folder without the user choosing one.
        let general = ChatId::new(store.ids().as_ref());
        store
            .write(move |ctx| {
                chats::create(
                    ctx,
                    &NewChat::by_user(general, ProjectId::GENERAL, "pi", "Test it."),
                )
            })
            .await
            .unwrap();
        let change =
            json!({"kind": "allow_command", "project": ProjectId::GENERAL, "command": "npm test"});
        propose_in(general, ProjectId::GENERAL, "3", change)
            .await
            .unwrap();
        let card = store
            .read(move |conn| proposals::waiting(conn, general))
            .unwrap()
            .remove(0);
        core.decide_proposal(&card.id.to_string(), 1, true, vec![])
            .await
            .unwrap();
        let entry = grants()
            .iter()
            .filter(|grant| grant.project == ProjectId::GENERAL)
            .find_map(|grant| aitvaras_model::AllowedCommand::from_tool(&grant.tool))
            .unwrap();
        assert!(entry.folder.ends_with("/general"), "{}", entry.folder);
        core.shutdown().await;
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
        for tool in ConfigurationTool::all(store, &secrets, dir.path()) {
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
                     "transport": {"type": "stdio", "command": "example-mcp", "args": [],
                                   "environment": [{"name": "EXAMPLE_TOKEN"}]}}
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
        // A command needs its secrets before it runs.
        assert!(
            core.decide_proposal(&proposal.id.to_string(), 1, true, vec![])
                .await
                .is_err()
        );
        assert_eq!(setting(), "system");
        let fixture_value = "fixture-only";
        core.decide_proposal(
            &proposal.id.to_string(),
            1,
            true,
            vec![ProposalCredential {
                server: "example".into(),
                field: "EXAMPLE_TOKEN".into(),
                value: fixture_value.into(),
            }],
        )
        .await
        .unwrap();
        assert_eq!(setting(), "dark");
        let server = store.read(mcp::list_mcp_servers).unwrap().remove(0);
        assert_eq!(
            secrets.get(server.id, "EXAMPLE_TOKEN").unwrap().as_str(),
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
