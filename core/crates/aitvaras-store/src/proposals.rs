//! Configuration drafts belonging to a chat on this device. The writer
//! compares the reviewed values and applies the whole card in one transaction.

use std::collections::{BTreeMap, BTreeSet};

use aitvaras_model::model_server::ServerAddress;
use aitvaras_model::settings::{self as registry, SettingKind, ValueType};
use aitvaras_model::{
    AllowedCommand, ChatId, ConnectProblem, McpServerDefinition, McpTransport, ProjectId,
    Provenance, Risk, Setting, SettingValue, StoredMark, granted_hosts, hides, host_grant,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::chats::ChatStatus;
use crate::skill_text::{self, SkillCard};
use crate::{Change, StoreError, WriteCtx, chats, links, mcp, model_servers, ops, settings};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChangeRequest {
    Setting {
        setting: String,
        value: Value,
        project: Option<ProjectId>,
    },
    CreateProject {
        name: String,
    },
    RenameProject {
        project: ProjectId,
        name: String,
    },
    /// Chats of `project` may read the files of `reads`.
    LinkProject {
        project: ProjectId,
        reads: ProjectId,
    },
    /// Chats on Pi may run this one command in `folder` without asking
    /// (#543). The tool that stages it fills in the project's folder and
    /// writes the command as the list stores it.
    AllowCommand {
        project: ProjectId,
        command: String,
        #[serde(default)]
        folder: String,
    },
    /// Every command in `project` may reach `host` (D31), as "Always allow
    /// this host" on a card does. The tool that stages it writes the name
    /// as the proxy compares it.
    AllowHost {
        project: ProjectId,
        host: String,
    },
    /// A chat in `project` with this first message, which the user reads
    /// in full on the card. The core starts it after the approval.
    StartChat {
        project: ProjectId,
        message: String,
    },
    /// A skill for this project (#195). The tool that stages it fills in
    /// its file and the text it replaces; the core writes it after the
    /// approval.
    WriteSkill {
        project: ProjectId,
        name: String,
        /// The whole SKILL.md.
        content: String,
        #[serde(default)]
        file: String,
        #[serde(default)]
        before: Option<String>,
        /// The folder the chat works in on this device.
        #[serde(default)]
        folder: String,
    },
    RemoveMcpServer {
        server: Uuid,
    },
    /// A model server the user runs, on this device's list (#508). That it
    /// is their own machine is only for them to say: no request does.
    AddModelServer {
        #[serde(default)]
        name: String,
        address: String,
    },
    RemoveModelServer {
        server: Uuid,
    },
    SetMcpProjectEnabled {
        server: Uuid,
        project: ProjectId,
        enabled: bool,
    },
    SetMcpToolMark {
        server: Uuid,
        tool: String,
        risk: Risk,
    },
    AddMcpServer {
        name: String,
        transport: Transport,
        scope: Scope,
        #[serde(default)]
        runs_on: RunsOn,
        #[serde(default)]
        tool_marks: BTreeMap<String, Risk>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Transport {
    Stdio {
        command: String,
        args: Vec<String>,
        environment: Vec<Field>,
    },
    Http {
        url: String,
        headers: Vec<Field>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Scope {
    AllProjects,
    Projects { projects: Vec<ProjectId> },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunsOn {
    #[default]
    ThisDevice,
    EveryDevice,
}

/// Header and environment values are entered by the user. This input
/// carries only field names, so a tool call cannot set a credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    /// Values explicitly known to be public. Omit for a secure field.
    #[serde(default)]
    pub public_value: Option<String>,
}

impl Transport {
    /// Takes the secret headers out of a hosted server's definition: it is
    /// tried without a key first. Returns their names.
    fn take_keys(&mut self) -> Vec<String> {
        let Self::Http { headers, .. } = self else {
            return Vec::new();
        };
        let (public, secret): (Vec<_>, Vec<_>) = std::mem::take(headers)
            .into_iter()
            .partition(|field| field.public_value.is_some());
        *headers = public;
        if secret.is_empty() {
            return vec!["Authorization".into()];
        }
        secret.into_iter().map(|field| field.name).collect()
    }

    pub fn fields(&self) -> &[Field] {
        match self {
            Self::Stdio { environment, .. } => environment,
            Self::Http { headers, .. } => headers,
        }
    }

    /// The card shows the address as it will be reached: a reader of the raw
    /// text could take a look-alike letter or a line break for another host.
    fn show_real_address(&mut self) -> Result<(), StoreError> {
        let Self::Http { url, .. } = self else {
            return Ok(());
        };
        let refused = StoreError::Refused("Use a plain web address for the server.");
        if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(refused);
        }
        match url::Url::parse(url) {
            Ok(real) => {
                *url = real.into();
                Ok(())
            }
            Err(_) => Err(refused),
        }
    }

    /// Every text of it the card shows.
    fn shown(&self) -> impl Iterator<Item = &str> {
        let (target, args) = match self {
            Self::Stdio { command, args, .. } => (command, args.as_slice()),
            Self::Http { url, .. } => (url, &[][..]),
        };
        let values = self
            .fields()
            .iter()
            .filter_map(|field| field.public_value.as_deref());
        std::iter::once(target.as_str())
            .chain(args.iter().map(String::as_str))
            .chain(values)
    }

    pub fn definition(&self, name: &str) -> McpServerDefinition {
        let fields = self
            .fields()
            .iter()
            .map(|field| Setting {
                name: field.name.clone(),
                value: field
                    .public_value
                    .clone()
                    .map_or(SettingValue::Secret, SettingValue::Plain),
            })
            .collect();
        let transport = match self {
            Self::Stdio { command, args, .. } => McpTransport::Stdio {
                command: command.clone(),
                args: args.clone(),
                env: fields,
            },
            Self::Http { url, .. } => McpTransport::Http {
                url: url.clone(),
                headers: fields,
            },
        };
        McpServerDefinition {
            name: name.into(),
            transport,
            runs_locally_only: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    pub label: String,
    pub before: String,
    pub after: String,
    pub warning: Option<String>,
    /// Retains identity even when a replacement has the same display text.
    snapshot: Value,
    applicable: bool,
    /// Set for a hosted server: one card with its name, address and scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<Connect>,
    /// Set for a skill: its card shows the text instead of the two values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillCard>,
}

/// What the card of a hosted server shows before the user connects it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connect {
    pub name: String,
    pub address: String,
    pub scope: String,
    pub location: String,
    /// `name: value` of each header the agent chose a public value for.
    #[serde(default)]
    pub headers: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Pending,
    Approved,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: Uuid,
    pub revision: u32,
    pub status: Status,
    pub project: ProjectId,
    pub provenance: Provenance,
    pub requests: Vec<ChangeRequest>,
    pub diff: Vec<Diff>,
    #[serde(default)]
    pub servers: Vec<ServerReview>,
    /// The user let the agent make it once more.
    #[serde(default)]
    pub may_repeat: bool,
    /// The agent did.
    #[serde(default)]
    pub repeated: bool,
    /// Rejected by the agent of the chat's parent, not by the user.
    #[serde(default)]
    pub by_parent: bool,
}

impl Proposal {
    /// Whether the user already entered this server's key.
    pub fn has_key(&self, server: &ServerReview) -> bool {
        self.requests.iter().any(|request| {
            matches!(request, ChangeRequest::AddMcpServer {
                name, transport: Transport::Http { headers, .. }, ..
            } if *name == server.name && headers.iter().any(|field| field.public_value.is_none()))
        })
    }

    /// Whether the user or the parent's agent turned it down, all of it or a
    /// server in it: it isn't made again in this chat until the user allows it.
    pub fn turned_down(&self) -> bool {
        match self.status {
            Status::Pending => false,
            Status::Rejected => true,
            // With other changes in it, which stay.
            Status::Approved => self.has_declined(),
        }
    }

    /// Whether `requests` would bring back a server the user declined on its
    /// card. What else was on that card may be there already, so the agent has
    /// to propose the server without it. With or without a key it is the same
    /// server: an approved card no longer names the fields for one.
    fn brings_back(&self, requests: &[ChangeRequest]) -> bool {
        let plain = |request: &ChangeRequest| {
            let mut request = request.clone();
            if let ChangeRequest::AddMcpServer { transport, .. } = &mut request {
                transport.take_keys();
            }
            request
        };
        let declined = |name: &str| {
            let mut servers = self.servers.iter();
            servers.any(|server| server.name == name && server.check == ServerCheck::Declined)
        };
        self.requests.iter().any(|request| {
            matches!(request, ChangeRequest::AddMcpServer { name, .. } if declined(name))
                && requests.iter().any(|new| plain(new) == plain(request))
        })
    }

    fn has_declined(&self) -> bool {
        self.servers
            .iter()
            .any(|server| server.check == ServerCheck::Declined)
    }

    /// Whether the user may enter a key now: the server wants one, or it
    /// failed otherwise and one could be why.
    pub fn takes_key(&self, server: &ServerReview) -> bool {
        server.hosted
            && server.check == ServerCheck::Failed
            && match server.asks {
                Some(asks) => asks == Asks::Key,
                None => self.has_key(server) || server.names_a_key(),
            }
    }

    /// What a failed check needs from the user. Only a refused or missing key
    /// asks for one: after a timeout the saved key may be fine.
    fn asks_after(&self, server: &ServerReview, problem: &ConnectProblem) -> Option<Asks> {
        match problem {
            ConnectProblem::SignInNeeded => Some(Asks::SignIn),
            _ if !server.hosted => None,
            ConnectProblem::KeyRefused | ConnectProblem::KeyMissing => Some(Asks::Key),
            // The agent knew of a key, and without it the server refuses.
            problem if problem.is_refusal() && server.names_a_key() && !self.has_key(server) => {
                Some(Asks::Key)
            }
            _ => None,
        }
    }
}

impl ServerReview {
    /// Whether the agent named a header of its own for the key.
    fn names_a_key(&self) -> bool {
        !self.keys.is_empty() && self.keys != ["Authorization"]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerReview {
    pub id: Uuid,
    pub name: String,
    pub check: ServerCheck,
    /// Hosted: turned on as soon as it connects. A command isn't: the user
    /// reviews its tools first.
    #[serde(default)]
    pub hosted: bool,
    /// Header names for a key, should the server have no browser sign-in.
    #[serde(default)]
    pub keys: Vec<String>,
    /// What it waits for from the user.
    #[serde(default)]
    pub asks: Option<Asks>,
    /// Why the last check failed.
    #[serde(default)]
    pub problem: Option<ConnectProblem>,
    /// What it was turned on with.
    #[serde(default)]
    pub tools: BTreeMap<String, StoredMark>,
    /// The chat's last row when it was turned on.
    #[serde(default)]
    pub enabled_after: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Asks {
    SignIn,
    Key,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerCheck {
    Waiting,
    Failed,
    Ready(BTreeMap<String, StoredMark>),
    Enabled,
    /// The user declined it before it was connected, and it was removed.
    Declined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approved,
    Rejected,
    ReviewAgain,
}

fn model_address(address: &str) -> Result<ServerAddress, StoreError> {
    ServerAddress::parse(address).map_err(|error| StoreError::Invalid(error.to_string()))
}

fn allowed(command: &str, folder: &str) -> AllowedCommand {
    AllowedCommand {
        command: command.to_owned(),
        folder: folder.to_owned(),
    }
}

fn display(value: &Value) -> String {
    match value {
        Value::String(text) if text.is_empty() => "Agent default".into(),
        Value::String(text) => text.clone(),
        Value::Bool(true) => "On".into(),
        Value::Bool(false) => "Off".into(),
        _ => value.to_string(),
    }
}

fn describe(conn: &Connection, request: &ChangeRequest) -> Result<Diff, StoreError> {
    let absent = "None".to_owned();
    Ok(match request {
        ChangeRequest::Setting {
            setting,
            value,
            project,
        } => {
            let def = registry::find(setting)
                .filter(|def| def.proposable())
                .ok_or(StoreError::Refused("This setting cannot be proposed."))?;
            if !value.is_null() && !def.accepts(value) {
                return Err(StoreError::Refused("The setting value is invalid."));
            }
            // No command is no command, not a default the user could look up.
            let command = matches!(def.value, ValueType::Command { .. });
            let display = |value: &Value| match value {
                Value::String(text) if command && text.is_empty() => absent.clone(),
                _ => display(value),
            };
            let default = |value: &Value| match command {
                true => display(value),
                false => format!("Default ({})", display(value)),
            };
            let old = settings::value(conn, setting, *project)?;
            let own = settings::own_value(conn, setting, *project)?;
            let project_record = project
                .map(|id| ops::get_project(conn, id))
                .transpose()?
                .flatten();
            let target = match (def.kind, project_record.as_ref()) {
                (SettingKind::Project, Some(project)) => project.name.as_str(),
                (SettingKind::Project, None) => "Project unavailable",
                (SettingKind::ThisDevice, _) => "This device",
                (SettingKind::AllDevices, _) => "All devices",
            };
            let after = if value.is_null() {
                let inherited = match def.replaces {
                    Some(setting) => settings::value(conn, setting, None)?,
                    None => def.default_value().unwrap_or(Value::Null),
                };
                default(&inherited)
            } else {
                display(value)
            };
            let before = if own.is_none() {
                default(&old)
            } else {
                display(&old)
            };
            Diff {
                connect: None,
                skill: None,
                label: format!("{}: {target}", def.name),
                before,
                after,
                warning: def.warning.map(str::to_owned),
                snapshot: json!([
                    old,
                    own,
                    project_record.as_ref().map(|project| &project.name)
                ]),
                applicable: def.kind != SettingKind::Project || project_record.is_some(),
            }
        }
        ChangeRequest::CreateProject { name } => {
            let existing = ops::list_projects(conn)?
                .into_iter()
                .find(|p| p.name.eq_ignore_ascii_case(name));
            Diff {
                connect: None,
                skill: None,
                label: "Project".into(),
                before: existing.as_ref().map_or(absent, |p| p.name.clone()),
                after: name.clone(),
                warning: None,
                snapshot: json!(existing.as_ref().map(|p| p.id)),
                applicable: existing.is_none(),
            }
        }
        ChangeRequest::RenameProject { project, name } => {
            let existing = ops::get_project(conn, *project)?;
            let collision = ops::list_projects(conn)?
                .iter()
                .any(|other| other.id != *project && other.name.eq_ignore_ascii_case(name));
            Diff {
                connect: None,
                skill: None,
                label: "Project name".into(),
                before: existing
                    .as_ref()
                    .map_or(absent, |project| project.name.clone()),
                after: name.clone(),
                warning: None,
                snapshot: json!([existing, collision]),
                applicable: !collision && *project != ProjectId::GENERAL && existing.is_some(),
            }
        }
        ChangeRequest::LinkProject { project, reads } => {
            let from = ops::get_project(conn, *project)?;
            let to = ops::get_project(conn, *reads)?;
            let linked = links::may_read(conn, *project, *reads)?;
            let name = |p: &Option<aitvaras_model::Project>| {
                p.as_ref()
                    .map_or("Project unavailable".to_owned(), |p| p.name.clone())
            };
            Diff {
                connect: None,
                skill: None,
                label: format!("Chats in {} can read", name(&from)),
                before: if linked { name(&to) } else { absent },
                after: format!("Files of {}", name(&to)),
                warning: Some(
                    "Only reading, in this direction. It stays until you remove it on the \
                     project's page."
                        .into(),
                ),
                applicable: !linked
                    && project != reads
                    && *reads != ProjectId::GENERAL
                    && from.is_some()
                    && to.is_some()
                    && chats::folder(conn, *reads)?.is_some(),
                snapshot: json!([from, to, linked]),
            }
        }
        ChangeRequest::AllowCommand {
            project,
            command,
            folder,
        } => {
            let target = ops::get_project(conn, *project)?;
            let place = chats::folder(conn, *project)?;
            let listed = ops::has_grant(conn, &allowed(command, folder).grant(*project))?;
            Diff {
                connect: None,
                skill: None,
                label: format!(
                    "Always allowed for Pi in {}",
                    target.as_ref().map_or("Project unavailable", |p| &p.name)
                ),
                before: if listed { command.clone() } else { absent },
                after: format!("{command}\nin {folder}"),
                warning: Some(aitvaras_model::allowed::LIST_NOTE.into()),
                // General works without a folder of its own choice.
                applicable: !listed
                    && target.is_some()
                    && (place.is_some() || *project == ProjectId::GENERAL),
                snapshot: json!([target, place, listed]),
            }
        }
        ChangeRequest::AllowHost { project, host } => {
            let target = ops::get_project(conn, *project)?;
            // Also one that "Always allow this host" on a card added.
            let listed = ops::active_grants(conn)?.iter().any(|grant| {
                grant.project == *project && granted_hosts(&grant.tool).any(|open| open == host)
            });
            Diff {
                connect: None,
                skill: None,
                label: format!(
                    "Hosts every command can reach in {}",
                    target.as_ref().map_or("Project unavailable", |p| &p.name)
                ),
                before: if listed { host.clone() } else { absent },
                after: host.clone(),
                warning: Some(
                    "Commands in this project can then also send data there without asking.".into(),
                ),
                snapshot: json!([target, listed]),
                applicable: !listed && target.is_some(),
            }
        }
        ChangeRequest::StartChat { project, message } => {
            let target = ops::get_project(conn, *project)?;
            Diff {
                connect: None,
                skill: None,
                label: format!(
                    "New chat · {}",
                    target.as_ref().map_or("Project unavailable", |p| &p.name)
                ),
                before: absent,
                after: message.clone(),
                warning: None,
                snapshot: json!(target),
                applicable: target.is_some() && chats::folder(conn, *project)?.is_some(),
            }
        }
        ChangeRequest::WriteSkill {
            project,
            name,
            content,
            file,
            before,
            folder,
        } => {
            let target = ops::get_project(conn, *project)?;
            Diff {
                connect: None,
                label: format!("Skill {name}"),
                // What an older app shows: it knows no skill card.
                before: before.clone().unwrap_or(absent),
                after: content.clone(),
                warning: skill_text::warning(name, content)?,
                snapshot: json!([target, folder]),
                applicable: target.is_some(),
                skill: Some(SkillCard {
                    name: name.clone(),
                    file: file.clone(),
                    replaces: before.is_some(),
                    lines: skill_text::lines(before.as_deref(), content),
                }),
            }
        }
        ChangeRequest::AddModelServer { name, address } => {
            let parsed = model_address(address)?;
            let conflict = model_servers::conflict(conn, name, &parsed)?;
            Diff {
                connect: None,
                skill: None,
                label: format!("Model server {name}"),
                before: conflict.map_or(absent, |_| "Already in use".into()),
                after: format!("{parsed}\nOn this device"),
                warning: Some("Chats on its models send their text to this address.".into()),
                snapshot: json!(conflict),
                applicable: conflict.is_none(),
            }
        }
        ChangeRequest::RemoveModelServer { server } => {
            let record = model_servers::get(conn, *server)?;
            Diff {
                connect: None,
                skill: None,
                label: "Model server".into(),
                before: record.as_ref().map_or(absent.clone(), |server| {
                    format!("{}\n{}", server.name, server.address)
                }),
                after: absent,
                warning: None,
                snapshot: json!(
                    record
                        .as_ref()
                        .map(|server| (&server.name, server.address.to_string()))
                ),
                applicable: record.is_some(),
            }
        }
        ChangeRequest::RemoveMcpServer { server } => {
            let record = mcp::get_mcp_server(conn, *server)?;
            Diff {
                connect: None,
                skill: None,
                label: "MCP server".into(),
                before: record
                    .as_ref()
                    .map_or(absent.clone(), |server| server.definition.name.clone()),
                after: absent,
                warning: None,
                snapshot: json!(
                    record
                        .as_ref()
                        .map(|server| (&server.definition, server.all_projects))
                ),
                applicable: record.is_some(),
            }
        }
        ChangeRequest::SetMcpProjectEnabled {
            server,
            project,
            enabled,
        } => {
            let record = mcp::get_mcp_server(conn, *server)?;
            let project_record = ops::get_project(conn, *project)?;
            let was_enabled = mcp::servers_in_project(conn, *project)?
                .iter()
                .any(|record| record.id == *server);
            let name = record
                .as_ref()
                .map_or("Server unavailable", |record| &record.definition.name);
            let project_name = project_record
                .as_ref()
                .map_or("Project unavailable", |project| &project.name);
            Diff {
                connect: None,
                skill: None,
                label: format!("{name} in {project_name}"),
                before: display(&json!(was_enabled)),
                after: display(&json!(enabled)),
                warning: enabled.then(|| {
                    "Tools from this server will become available in this project.".into()
                }),
                snapshot: json!([
                    record.as_ref().map(|server| &server.definition),
                    project_record,
                    was_enabled
                ]),
                applicable: record.is_some_and(|record| !record.pending_review)
                    && project_record.is_some(),
            }
        }
        ChangeRequest::SetMcpToolMark { server, tool, risk } => {
            let record = mcp::get_mcp_server(conn, *server)?;
            let mark = mcp::tool_marks(conn, *server)?.remove(tool);
            let name = record
                .as_ref()
                .map_or("Server unavailable", |record| &record.definition.name);
            Diff {
                connect: None,
                skill: None,
                label: format!("{name}: {tool}"),
                before: mark
                    .as_ref()
                    .map_or("Tool not reviewed", |mark| risk_label(mark.risk))
                    .into(),
                after: risk_label(*risk).into(),
                warning: mark
                    .as_ref()
                    .filter(|mark| (*risk as u8) < (mark.risk as u8))
                    .map(|_| "This tool may run without asking in more chat modes.".into()),
                snapshot: json!([record.as_ref().map(|record| &record.definition), mark]),
                applicable: record.is_some_and(|record| !record.pending_review) && mark.is_some(),
            }
        }
        ChangeRequest::AddMcpServer {
            name,
            transport,
            scope,
            runs_on,
            tool_marks,
        } => {
            let definition = transport.definition(name);
            definition
                .validate()
                .map_err(|error| StoreError::Invalid(error.to_string()))?;
            if definition.is_unencrypted() && !transport.fields().is_empty() {
                return Err(StoreError::Refused(
                    "A server with credentials needs HTTPS.",
                ));
            }
            let existing = mcp::list_mcp_servers(conn)?
                .into_iter()
                .find(|s| s.definition.name == *name);
            let mut selected = Vec::new();
            if let Scope::Projects { projects } = scope {
                for project in projects {
                    selected.push(ops::get_project(conn, *project)?.map(|p| p.name));
                }
            }
            let target = match transport {
                Transport::Http { url, .. } => url.clone(),
                Transport::Stdio { command, args, .. } => std::iter::once(command)
                    .chain(args)
                    .map(|part| serde_json::to_string(part).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(" "),
            };
            let scope_text = match scope {
                Scope::AllProjects => "All projects".to_owned(),
                Scope::Projects { .. } => selected
                    .iter()
                    .map(|name| name.as_deref().unwrap_or("Project unavailable"))
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            let fields: Vec<_> = transport
                .fields()
                .iter()
                .map(|field| {
                    let value = field.public_value.as_deref().unwrap_or("Secure field");
                    format!("{}: {value}", field.name)
                })
                .collect();
            let location = match runs_on {
                RunsOn::ThisDevice => "Runs on this device",
                RunsOn::EveryDevice => "Runs on every device",
            };
            let marks = tool_marks
                .iter()
                .map(|(name, risk)| format!("{name}: {}", risk_label(*risk)))
                .collect::<Vec<_>>()
                .join("\n");
            let warning = match transport {
                Transport::Stdio { .. } => {
                    Some("Aitvaras will run this command on devices that use the server.")
                }
                _ if definition.is_unencrypted() => {
                    Some("This server sends traffic without encryption.")
                }
                Transport::Http { .. } => None,
            };
            let connect = match transport {
                Transport::Http { url, headers } => Some(Connect {
                    name: name.clone(),
                    address: url.clone(),
                    scope: scope_text.clone(),
                    location: match runs_on {
                        RunsOn::ThisDevice => "this device",
                        RunsOn::EveryDevice => "all your devices",
                    }
                    .into(),
                    headers: headers
                        .iter()
                        .filter_map(|header| {
                            let value = header.public_value.as_deref()?;
                            Some(format!("{}: {value}", header.name))
                        })
                        .collect(),
                }),
                Transport::Stdio { .. } => None,
            };
            Diff {
                connect,
                skill: None,
                label: format!("MCP server {name}"),
                before: existing
                    .as_ref()
                    .map_or(absent, |_| "Name already in use".into()),
                after: format!(
                    "{target}\n{scope_text}\n{location}\n{}\n{}",
                    fields.join("\n"),
                    if marks.is_empty() {
                        "Tool permissions follow the server's annotations."
                    } else {
                        &marks
                    }
                ),
                warning: if matches!(transport, Transport::Stdio { .. })
                    && tool_marks.values().any(|risk| *risk != Risk::Confirmable)
                {
                    Some(
                        format!(
                            "{} Proposed permissions may let tools run without asking.",
                            warning.unwrap_or_default()
                        )
                        .trim()
                        .to_owned(),
                    )
                } else {
                    warning.map(str::to_owned)
                },
                snapshot: json!([existing.as_ref().map(|s| s.id), selected]),
                applicable: existing.is_none() && selected.iter().all(Option::is_some),
            }
        }
    })
}

/// Parts of a name that mean something secret. Harmless texts with one of
/// them ("keyboard") count too: then the user fills the field in.
const SECRET_PARTS: [&str; 14] = [
    "key",
    "token",
    "secret",
    "pass",
    "pwd",
    "auth",
    "cred",
    "login",
    "bearer",
    "cookie",
    "jwt",
    "dsn",
    "signature",
    "private",
];
/// The same, too short to look for inside other words.
const SECRET_WORDS: [&str; 5] = ["pw", "pat", "pin", "psk", "otp"];

/// Whether a field's name, or another text, says it holds a credential,
/// also where it runs its words together (`APIKEY`, `dbPw`, `GITHUB_PAT2`).
pub fn credential_field(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    // `dbPw` and `dbPW` are two words.
    let mut words = String::new();
    let mut before = ' ';
    for c in text.chars() {
        if c.is_ascii_uppercase() && !before.is_ascii_uppercase() {
            words.push(' ');
        }
        words.push(c.to_ascii_lowercase());
        before = c;
    }
    let word = |text: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .map(|word| word.trim_end_matches(|c: char| c.is_ascii_digit()))
            .any(|word| SECRET_WORDS.contains(&word))
    };
    SECRET_PARTS.iter().any(|part| lower.contains(part)) || word(&lower) || word(&words)
}

fn describe_batch(conn: &Connection, requests: &[ChangeRequest]) -> Result<Vec<Diff>, StoreError> {
    requests
        .iter()
        .map(|request| {
            let mut diff = describe(conn, request)?;
            if let ChangeRequest::Setting {
                setting,
                value: Value::Null,
                project: Some(_),
            } = request
                && let Some(replaced) = registry::find(setting).and_then(|def| def.replaces)
                && let Some(value) = requests.iter().find_map(|request| match request {
                    ChangeRequest::Setting {
                        setting,
                        value,
                        project: None,
                    } if setting == replaced => Some(value),
                    _ => None,
                })
            {
                let value = if value.is_null() {
                    registry::find(replaced)
                        .and_then(|def| def.default_value())
                        .unwrap_or_default()
                } else {
                    value.clone()
                };
                diff.after = format!("Default ({})", display(&value));
            }
            Ok(diff)
        })
        .collect()
}

pub fn stage(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    project: ProjectId,
    provenance: Provenance,
    requests: Vec<ChangeRequest>,
) -> Result<Uuid, StoreError> {
    if provenance.trigger != aitvaras_model::Trigger::Agent || provenance.chat != Some(chat) {
        return Err(StoreError::Refused(
            "A proposal must belong to its own chat.",
        ));
    }
    stage_from(ctx, chat, project, provenance, requests)
}

/// Whether a value is an address with a login in it, such as a database's
/// `scheme://user:password@host`.
fn holds_a_login(value: &str) -> bool {
    value.split("://").skip(1).any(|rest| {
        let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        host.contains('@')
    })
}

/// Whether an address carries a login, or a credential in its query.
fn address_holds_a_secret(address: &str) -> bool {
    holds_a_login(address)
        || url::Url::parse(address).is_ok_and(|url| {
            let fragment = url.fragment().unwrap_or_default().as_bytes();
            !url.username().is_empty()
                || url.password().is_some()
                || url
                    .query_pairs()
                    .chain(url::form_urlencoded::parse(fragment))
                    .any(|(name, value)| credential_field(&name) && !value.is_empty())
        })
}

/// Whether a command line holds a credential: behind a flag or a name that
/// says so, in a header, or in an address. The card and the database keep
/// the line in full, and every process of the user can read it.
fn line_holds_a_secret<'a>(line: impl Iterator<Item = &'a str>) -> bool {
    let line: Vec<&str> = line.collect();
    // A script in one argument is a line of its own.
    let plain = line
        .iter()
        .flat_map(|part| part.split(|c: char| c.is_whitespace() || "\"'`;".contains(c)))
        .map(str::to_owned);
    // `--header=Accept:json,X-Api-Key:…`. An address may hold a comma.
    let listed = line
        .iter()
        .flat_map(|part| part.split(|c: char| c.is_whitespace() || "\"'`;,".contains(c)))
        .map(str::to_owned);
    words_hold_a_secret(plain)
        || words_hold_a_secret(listed)
        || line.iter().any(|part| data_holds_a_secret(part))
}

/// The same for JSON in one argument, such as `--config={"apiKey":"…"}`.
fn data_holds_a_secret(part: &str) -> bool {
    let Some(data) = part.find(['{', '[']).map(|at| &part[at..]) else {
        return false;
    };
    let parsed = serde_json::from_str::<Value>(data)
        .or_else(|_| serde_json::from_str(&data.replace('\'', "\"")));
    if let Ok(data) = parsed {
        return json_holds_a_secret(&data, false);
    }
    // Something like it: `{apiKey: "…"}` reads as `apiKey:…`.
    let words = data.replace("${", "$").replace(['"', '\'', '\\'], "");
    let words = words.replace(" :", ":");
    let words = words.replace(['{', '}', '[', ']', ',', ';'], " ");
    words_hold_a_secret(words.split_whitespace().map(str::to_owned))
}

/// `named`: what `data` is part of has the name of a credential.
fn json_holds_a_secret(data: &Value, named: bool) -> bool {
    match data {
        Value::Object(fields) => {
            // `{"name":"API_KEY","value":"…"}`
            let value_named = ["name", "key"]
                .iter()
                .filter_map(|field| fields.get(*field)?.as_str())
                .any(credential_field);
            fields.iter().any(|(name, data)| {
                let counts = name.to_ascii_lowercase().ends_with("tokens") && data.is_number();
                let named = named || credential_field(name) || (value_named && name == "value");
                let login = data
                    .as_str()
                    .is_some_and(|data| gives_a_login(&format!("{name}="), Some(data)));
                !counts && (login || json_holds_a_secret(data, named))
            })
        }
        Value::Array(all) => all.iter().any(|data| json_holds_a_secret(data, named)),
        Value::String(text) => {
            (named && text.split_whitespace().any(is_a_value))
                || line_holds_a_secret(std::iter::once(text.as_str()))
        }
        Value::Number(_) => named,
        Value::Bool(_) | Value::Null => false,
    }
}

fn words_hold_a_secret(words: impl Iterator<Item = String>) -> bool {
    let words: Vec<String> = words.filter(|word| !word.is_empty()).collect();
    words.iter().enumerate().any(|(at, word)| {
        let next = words.get(at + 1).map(String::as_str);
        // `Bearer …`, also in `--env=NAME=Bearer …`.
        let scheme = word.rsplit(['=', ':']).next().unwrap_or_default();
        let header = word.contains(':') || (at > 0 && words[at - 1].ends_with(':'));
        if is_scheme(scheme)
            && next.is_some_and(|next| (header || !next.starts_with('-')) && is_a_value(next))
        {
            return true;
        }
        if gives_a_login(word, next) {
            return true;
        }
        if let Some(scheme) = word.find("://") {
            // Also `--url=https://…` and `--env=SERVER_URL=https://…`.
            let start = word[..scheme]
                .rfind(|c: char| !c.is_ascii_alphanumeric() && !"+-.".contains(c))
                .map_or(0, |at| word.ceil_char_boundary(at + 1));
            return address_holds_a_secret(&word[start..])
                || (start > 0 && names_a_secret(word, next));
        }
        names_a_secret(word, next)
    })
}

fn one_of(text: &str, of: &[&str]) -> bool {
    of.iter().any(|one| text.eq_ignore_ascii_case(one))
}

/// What follows one of these has the value.
fn is_scheme(text: &str) -> bool {
    one_of(text, &["bearer", "basic"])
}

/// Whether `text` can be a credential itself: not when it points to one, or
/// says that there is none.
fn is_a_value(text: &str) -> bool {
    let nothing = ["none", "null", "no", "off", "false", "true"];
    !text.is_empty()
        && !points_to_a_file(text)
        && !names_a_variable(text)
        && !is_scheme(text)
        && !one_of(text, &nothing)
}

/// Whether `word` is for a user and the user comes with a password:
/// `--user name:…`, `-u name:…`. After those two a user and a group look alike:
/// one with the user's own name, and one in lower-case letters or a number after
/// a number.
fn gives_a_login(word: &str, next: Option<&str>) -> bool {
    let login = |text: &str, groups: bool| {
        let number = |text: &str| text.chars().all(|c| c.is_ascii_digit());
        let letters = |text: &str| text.chars().all(|c| c.is_ascii_lowercase());
        text.split_once(':').is_some_and(|(user, password)| {
            let group = groups
                && (user == password
                    || (number(user) && (number(password) || letters(password))))
                // `$(id -u):$(id -g)`: what a command says.
                || password.starts_with("$(");
            !user.is_empty() && is_a_value(password) && !group
        })
    };
    for (option, groups) in [('u', true), ('U', false)] {
        let options = word.strip_prefix('-').unwrap_or_default();
        // `-uname:…`
        if let Some(glued) = options.strip_prefix(option)
            && login(glued.trim_start_matches('='), groups)
        {
            return true;
        }
        // `-su name:…`, short options in one.
        let short = options
            .strip_suffix(option)
            .is_some_and(|others| others.chars().all(|c| c.is_ascii_alphabetic()));
        if short && next.is_some_and(|next| login(next, groups)) {
            return true;
        }
    }
    let (name, own) = match word.split_once(['=', ':']) {
        Some((name, rest)) => (name, Some(rest).filter(|rest| !rest.is_empty())),
        None => (word, None),
    };
    let name = name.to_ascii_lowercase();
    let flag = name.starts_with('-');
    if !(name.ends_with("user") || name.ends_with("username")) {
        // `--env=DB_USER=name:…`
        return flag && own.is_some_and(|rest| rest.contains('=') && gives_a_login(rest, next));
    }
    let login = |text: &str| login(text, name.trim_start_matches('-') == "user");
    match own {
        Some(own) => login(own),
        None => (flag || word.len() > name.len()) && next.is_some_and(login),
    }
}

/// Whether `word` names a credential, and it or the word after it has the
/// value.
fn names_a_secret(word: &str, next: Option<&str>) -> bool {
    let value = is_a_value;
    let (name, own) = match word.split_once(['=', ':']) {
        Some((name, rest)) => (name, Some(rest)),
        None => (word, None),
    };
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    if !plain {
        return false;
    }
    // `--max-tokens 4096` counts them, and `--no-auth` takes no value.
    let number = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    let last = name.rsplit(['-', '_']).next().unwrap_or_default();
    if last.eq_ignore_ascii_case("tokens") && own.or(next).is_some_and(number)
        || (name.starts_with("--no-") && own.is_none())
    {
        return false;
    }
    if !credential_field(name) {
        // `--env=NAME=value`, `--header=Name: value`.
        return own.is_some_and(|rest| names_a_secret(rest, next));
    }
    match own {
        // `Authorization: …` and `TOKEN='…'`, in two words.
        Some("") => next.is_some_and(|next| !next.starts_with('-') && value(next)),
        // An image and its tag: `keycloak:25.0`.
        Some(tag) if word.contains(':') && !word.contains('=') => {
            let version = tag.trim_start_matches('v');
            let tagged = tag == "latest"
                || (version.contains('.')
                    && version.chars().all(|c| c.is_ascii_digit() || c == '.'));
            value(tag) && !tagged
        }
        Some(own) => value(own),
        None => {
            name.starts_with('-') && next.is_some_and(|next| !next.starts_with('-') && value(next))
        }
    }
}

/// `$API_KEY`, `${API_KEY}` or `API_KEY`: the value comes from a field of its
/// own.
fn names_a_variable(text: &str) -> bool {
    let is_name = |name: &str, digits: bool| {
        name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
            && name
                .chars()
                .all(|c| c.is_ascii_uppercase() || c == '_' || (digits && c.is_ascii_digit()))
    };
    match text.strip_prefix('$') {
        Some(name) => {
            let inner = name.strip_prefix('{').and_then(|n| n.strip_suffix('}'));
            is_name(inner.unwrap_or(name), true)
        }
        // A key may be in capitals too, but not in words without a digit.
        None => text.contains('_') && is_name(text, false),
    }
}

/// `/home/user/key.json`, `~/key.json`, `./key.json`.
fn points_to_a_file(text: &str) -> bool {
    text.starts_with("~/")
        || text.starts_with("./")
        || (text.starts_with('/') && text.matches('/').count() > 1)
}

/// What a proposed server may contain: secrets only as fields the user fills
/// in, and nothing that hides on the card. Writes a web address the way it
/// will be reached.
pub fn check_server(name: &str, transport: &mut Transport) -> Result<(), StoreError> {
    if transport.fields().iter().any(|field| {
        if let Some(value) = &field.public_value
            && (credential_field(&field.name)
                || holds_a_login(value)
                || value.chars().any(char::is_control))
        {
            return true;
        }

        field.name.is_empty()
            || !field
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    }) {
        return Err(StoreError::Refused(
            "Check the field names and use secure fields for credentials.",
        ));
    }
    // The user approves what the card shows.
    if transport.shown().chain([name]).any(|text| {
        text.contains("\u{fe0f}\u{fe0f}")
            || text
                .chars()
                .any(|c| (c.is_control() && c != '\n' && c != '\t') || hides(c))
    }) {
        return Err(StoreError::Refused(
            "Use plain text without hidden characters for the server.",
        ));
    }
    transport.show_real_address()?;
    let secret = match &*transport {
        Transport::Stdio { command, args, .. } => {
            let args = args.iter().map(String::as_str);
            line_holds_a_secret(std::iter::once(command.as_str()).chain(args))
        }
        Transport::Http { url, .. } => address_holds_a_secret(url),
    };
    if secret {
        return Err(StoreError::Refused(
            "Don't put a key, a password or a login into the server's arguments or address. \
             Name it as a field of its own: the user enters the value on the card.",
        ));
    }
    Ok(())
}

/// A card for each server the user asked to see from their project's own
/// list. Approving one works like any other proposal. Returns how many there
/// are. One turned down earlier in this chat gets a new card: asking to see it
/// is the user's word. If none is left, it's refused, and the offer stays.
pub fn stage_listed(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    project: ProjectId,
    device: String,
    servers: Vec<ChangeRequest>,
) -> Result<usize, StoreError> {
    // All of them or none: the offer comes only once.
    if unresolved(ctx.conn(), chat)? + servers.len() > MAX_UNRESOLVED {
        return Err(StoreError::Refused(
            "This chat has too many open cards. Answer those first.",
        ));
    }
    let mut staged = 0;
    let mut refused = None;
    for server in servers {
        let provenance = Provenance {
            chat: Some(chat),
            input: Some(format!("list:{}", ctx.ids().new_uuid())),
            device: Some(device.clone()),
            trigger: aitvaras_model::Trigger::User,
            ..Provenance::default()
        };
        match stage_from(ctx, chat, project, provenance, vec![server]) {
            Ok(_) => staged += 1,
            Err(error @ StoreError::Refused(_)) => refused = Some(error),
            Err(error) => return Err(error),
        }
    }
    match refused {
        Some(error) if staged == 0 => Err(error),
        _ => Ok(staged),
    }
}

/// Whether the user already answered the offer for this folder's list.
pub fn list_offered(conn: &Connection, folder: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM repo_server_offers WHERE folder = ?1)",
        [folder],
        |row| row.get(0),
    )?)
}

pub fn set_list_offered(ctx: &mut WriteCtx<'_>, folder: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT OR IGNORE INTO repo_server_offers (folder) VALUES (?1)",
        [folder],
    )?;
    Ok(())
}

fn stage_from(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    project: ProjectId,
    provenance: Provenance,
    mut requests: Vec<ChangeRequest>,
) -> Result<Uuid, StoreError> {
    let turn = provenance
        .input
        .as_deref()
        .ok_or(StoreError::Refused("No active turn."))?;
    let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
    if !record.proposes() {
        return Err(StoreError::Refused(
            "Only a chat the user started can propose configuration changes. Tell the user to \
             ask for it in one of theirs.",
        ));
    }
    if record.project != project || record.archived || record.status == ChatStatus::Moving {
        return Err(StoreError::Refused(
            "This chat cannot propose configuration changes.",
        ));
    }
    if requests.is_empty() || requests.len() > 12 {
        return Err(StoreError::Refused("Include between 1 and 12 changes."));
    }
    let mut keys = BTreeSet::new();
    let mut project_names = BTreeSet::new();
    for request in &mut requests {
        let key = match request {
            ChangeRequest::Setting {
                setting,
                project: target,
                value,
            } => {
                if setting == registry::id::PROJECT_SETUP {
                    if *target != Some(project) {
                        return Err(StoreError::Refused(
                            "An agent can only ask for its own project.",
                        ));
                    }
                    if let Value::String(command) = value {
                        *command = command.trim().to_owned();
                    }
                }
                format!("setting:{target:?}:{setting}")
            }
            ChangeRequest::AllowHost {
                project: target,
                host,
            } => {
                if *target != project {
                    return Err(StoreError::Refused(
                        "An agent can only ask for its own project.",
                    ));
                }
                let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
                if host.len() > 253
                    || !host.contains('.')
                    || !host
                        .split('.')
                        .all(|label| !label.is_empty() && label.chars().all(plain))
                {
                    return Err(StoreError::Refused("Name one public host."));
                }
                format!("host:{host}")
            }
            ChangeRequest::CreateProject { name } => {
                *name = name.trim().to_owned();
                if name.is_empty() || name.len() > 120 || name.chars().any(char::is_control) {
                    return Err(StoreError::Refused("The project name is invalid."));
                }
                if !project_names.insert(name.to_lowercase()) {
                    return Err(StoreError::Refused("Choose distinct project names."));
                }
                format!("project:{name}")
            }
            ChangeRequest::RenameProject { project, name } => {
                *name = name.trim().to_owned();
                if name.is_empty() || name.len() > 120 || name.chars().any(char::is_control) {
                    return Err(StoreError::Refused("The project name is invalid."));
                }
                if !project_names.insert(name.to_lowercase()) {
                    return Err(StoreError::Refused("Choose distinct project names."));
                }
                format!("rename:{project}")
            }
            ChangeRequest::LinkProject {
                project: from,
                reads,
            } => {
                if *from != project {
                    return Err(StoreError::Refused(
                        "An agent can only ask for its own project.",
                    ));
                }
                format!("link:{reads}")
            }
            ChangeRequest::AllowCommand {
                project: target,
                command,
                folder,
            } => {
                if *target != project {
                    return Err(StoreError::Refused(
                        "An agent can only ask for its own project.",
                    ));
                }
                // The user approves what the card shows.
                let shown = |text: &str| {
                    !text.is_empty() && !text.chars().any(|c| c.is_control() || hides(c))
                };
                if !shown(command) || !shown(folder) || !command.is_ascii() {
                    return Err(StoreError::Refused("Propose one plain command."));
                }
                format!("command:{command}")
            }
            ChangeRequest::StartChat {
                project: target,
                message,
            } => {
                *message = message.trim().to_owned();
                // Characters that hide or reorder text would make the card
                // show something else than the chat gets.
                if message.is_empty()
                    || message.len() > 8192
                    || message.contains("\u{fe0f}\u{fe0f}")
                    || message
                        .chars()
                        .any(|c| (c.is_control() && c != '\n' && c != '\t') || hides(c))
                {
                    return Err(StoreError::Refused(
                        "Use a plain first message of at most 8192 bytes.",
                    ));
                }
                if *target == project {
                    return Err(StoreError::Refused(
                        "Use a subchat for a new chat in this project.",
                    ));
                }
                format!("chat:{target}")
            }
            ChangeRequest::WriteSkill {
                project: target,
                name,
                content,
                file,
                before,
                folder,
            } => {
                if *target != project {
                    return Err(StoreError::Refused(
                        "An agent can only ask for its own project.",
                    ));
                }
                // The tool found out where it goes.
                if file.is_empty() || folder.is_empty() {
                    return Err(StoreError::Refused("This chat can't add a skill."));
                }
                skill_text::warning(name, content)?;
                if before.as_deref() == Some(content) {
                    return Err(StoreError::Refused("The skill already says exactly this."));
                }
                format!("skill:{name}")
            }
            ChangeRequest::AddModelServer { name, address } => {
                // The card shows the address as it will be reached.
                let parsed = model_address(address)?;
                *name = model_servers::checked_name(name, &parsed)?;
                *address = parsed.to_string();
                format!("model-server:{address}")
            }
            ChangeRequest::RemoveModelServer { server } => {
                format!("model-server-existing:{server}")
            }
            ChangeRequest::RemoveMcpServer { server }
            | ChangeRequest::SetMcpProjectEnabled { server, .. } => {
                format!("mcp-existing:{server}")
            }
            ChangeRequest::SetMcpToolMark { server, tool, .. } => {
                format!("mcp-mark:{server}:{tool}")
            }
            ChangeRequest::AddMcpServer {
                name,
                transport,
                scope,
                tool_marks,
                ..
            } => {
                if tool_marks.len() > aitvaras_model::MAX_SERVER_TOOLS
                    || tool_marks.keys().any(|name| {
                        name.is_empty()
                            || name.len() > 128
                            || !name
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                    })
                {
                    return Err(StoreError::Refused(
                        "Use valid tool names for tool permissions.",
                    ));
                }
                if let Scope::Projects { projects } = scope {
                    projects.sort_unstable_by_key(|project| project.0);
                    projects.dedup();
                    if projects.is_empty() || projects.len() > 32 {
                        return Err(StoreError::Refused("Choose between 1 and 32 projects."));
                    }
                }
                check_server(name, transport)?;
                format!("mcp:{name}")
            }
        };
        if !keys.insert(key) {
            return Err(StoreError::Refused("Change each item only once."));
        }
    }
    let diff = describe_batch(ctx.conn(), &requests)?;
    let applicable = diff.iter().all(|change| change.applicable);
    let unavailable = "One of the targets is unavailable or already exists.";
    let mut canonical: Vec<_> = requests
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<_, _>>()?;
    canonical.sort_unstable();
    let request = serde_json::to_string(&canonical)?;
    let mut prior = ctx
        .conn()
        .prepare("SELECT proposal, request = ?2 FROM proposals WHERE chat = ?1")?;
    let matches = prior.query_map(params![chat.as_bytes().as_slice(), request], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
    })?;
    // The user's own pick of a server from their list is their word for it.
    let by_user = provenance.trigger == aitvaras_model::Trigger::User;
    let mut used = Vec::new();
    for previous in matches {
        let (previous, same_request) = previous?;
        let mut previous: Proposal = serde_json::from_str(&previous)?;
        let same_request = same_request || previous.brings_back(&requests);
        match previous.status {
            Status::Pending if same_request && applicable => return Ok(previous.id),
            _ if same_request && previous.turned_down() && !previous.may_repeat && !by_user => {
                return Err(if previous.by_parent {
                    StoreError::TurnedDownByParent(previous.id)
                } else {
                    StoreError::TurnedDown(previous.id)
                });
            }
            _ if previous.provenance.input.as_deref() == Some(turn) => {
                return Err(StoreError::Refused("This turn already has a proposal."));
            }
            _ if same_request && previous.turned_down() && !previous.repeated => {
                (previous.may_repeat, previous.repeated) = (true, true);
                used.push(previous);
            }
            _ => {}
        }
    }
    drop(prior);
    if !applicable {
        return Err(StoreError::Refused(unavailable));
    }
    if unresolved(ctx.conn(), chat)? >= MAX_UNRESOLVED {
        return Err(StoreError::Refused(
            "This chat already has ten pending proposals.",
        ));
    }
    let id = ctx.ids().new_uuid();
    let proposal = Proposal {
        id,
        revision: 1,
        status: Status::Pending,
        project,
        provenance,
        requests,
        diff,
        servers: Vec::new(),
        may_repeat: false,
        repeated: false,
        by_parent: false,
    };
    for previous in used {
        save(ctx, &previous)?;
    }
    ctx.conn().execute(
        "INSERT INTO proposals (id, chat, turn, request, proposal) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id.to_string(),
            chat.as_bytes().as_slice(),
            proposal.provenance.input,
            request,
            serde_json::to_string(&proposal)?
        ],
    )?;
    ctx.changed(Change::Chat(chat));
    if let Some(parent) = record.parent
        && !parent.state.archived
        && !(parent.state.restricted && !record.mark.restricted)
    {
        let mut text = String::from("Its agent proposes a change. Only the user can approve it:");
        for change in &proposal.diff {
            text.push_str(&format!(
                "\n- {}: {} → {}",
                change.label, change.before, change.after
            ));
        }
        let mut end = text.len().min(8 * 1024);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        crate::subchats::ask(ctx, chat, id, crate::subchats::AskKind::Proposal, text)?;
    }
    // The chat list says whether one waits.
    ctx.changed(Change::Chats);
    Ok(id)
}

const UNRESOLVED: &str = "
    json_extract(p.proposal, '$.status') = 'Pending' OR EXISTS (
        SELECT 1 FROM json_each(p.proposal, '$.servers') AS server
        JOIN local_mcp_definition AS local
          ON lower(hex(local.server)) = replace(json_extract(server.value, '$.id'), '-', '')
        WHERE local.pending = 1 AND local.deleted = 0
    )
";

/// The proposals that still need the user, oldest first: undecided ones,
/// and approved ones with a server to check and turn on.
pub fn waiting(conn: &Connection, chat: ChatId) -> Result<Vec<Proposal>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT p.proposal FROM proposals p WHERE p.chat = ?1 AND ({UNRESOLVED}) ORDER BY p.rowid"
    ))?;
    let rows = stmt.query_map([chat.as_bytes().as_slice()], |row| row.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

/// The proposals a chat shows: those that still need the user, and hosted
/// servers that connected since the user's last message, with their tools.
pub fn shown(conn: &Connection, chat: ChatId) -> Result<Vec<Proposal>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT p.proposal FROM proposals p WHERE p.chat = ?1 AND (({UNRESOLVED}) OR EXISTS (
            SELECT 1 FROM json_each(p.proposal, '$.servers') AS server
            WHERE json_extract(server.value, '$.hosted')
              AND json_extract(server.value, '$.enabled_after') IS NOT NULL
              AND NOT EXISTS (
                SELECT 1 FROM transcript AS t
                WHERE t.chat = ?1 AND t.seq > json_extract(server.value, '$.enabled_after')
                  AND json_extract(t.row, '$.row') = 'user'
              )
         )) ORDER BY p.rowid"
    ))?;
    let rows = stmt.query_map([chat.as_bytes().as_slice()], |row| row.get::<_, String>(0))?;
    let mut shown = Vec::new();
    for row in rows {
        let proposal: Proposal = serde_json::from_str(&row?)?;
        // Nothing to tell about servers that were removed since.
        let mut gone = !proposal.servers.is_empty();
        for server in &proposal.servers {
            gone &= server.check == ServerCheck::Declined
                || server.check == ServerCheck::Enabled
                    && crate::mcp::get_mcp_server(conn, server.id)?.is_none();
        }
        if !gone {
            shown.push(proposal);
        }
    }
    Ok(shown)
}

/// Every open proposal and the newest decided ones.
pub fn list(conn: &Connection, chat: ChatId) -> Result<Vec<Proposal>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT p.proposal FROM proposals p WHERE p.chat = ?1 AND (
            ({UNRESOLVED}) OR p.rowid IN (
                SELECT rowid FROM proposals WHERE chat = ?1 ORDER BY rowid DESC LIMIT 10
            )
         ) ORDER BY ({UNRESOLVED}) DESC, p.rowid DESC"
    ))?;
    let rows = stmt.query_map([chat.as_bytes().as_slice()], |row| row.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

fn require_stable_chat(conn: &Connection, proposal: &Proposal) -> Result<(), StoreError> {
    let chat = proposal
        .provenance
        .chat
        .ok_or(StoreError::NotFound("chat"))?;
    let record = chats::get(conn, chat)?.ok_or(StoreError::NotFound("chat"))?;
    if record.status == ChatStatus::Moving {
        return Err(StoreError::Refused("The proposal's chat is moving."));
    }
    Ok(())
}

/// Most open proposals a chat holds.
const MAX_UNRESOLVED: usize = 10;

fn unresolved(conn: &Connection, chat: ChatId) -> Result<usize, StoreError> {
    let count: i64 = conn.query_row(
        &format!("SELECT count(*) FROM proposals p WHERE p.chat = ?1 AND ({UNRESOLVED})"),
        [chat.as_bytes().as_slice()],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count).unwrap_or(usize::MAX))
}

pub fn has_unresolved(conn: &Connection, chat: ChatId) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        &format!("SELECT EXISTS (SELECT 1 FROM proposals p WHERE p.chat = ?1 AND ({UNRESOLVED}))"),
        [chat.as_bytes().as_slice()],
        |row| row.get(0),
    )?)
}

/// [`has_unresolved`] without what a parent chat still has.
pub fn needs_user(conn: &Connection, chat: ChatId) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM proposals p WHERE p.chat = ?1 AND ({UNRESOLVED}) \
             AND NOT EXISTS (SELECT 1 FROM subchat_asks a WHERE a.chat = p.chat \
             AND a.until_ms IS NOT NULL AND lower(hex(a.ask)) = replace(p.id, '-', '')))"
        ),
        [chat.as_bytes().as_slice()],
        |row| row.get(0),
    )?)
}

/// The chats of this device for which [`needs_user`] is true.
pub fn chats_needing_user(conn: &Connection) -> Result<Vec<ChatId>, StoreError> {
    let mut chats = Vec::new();
    let mut stmt = conn.prepare(&format!(
        "SELECT DISTINCT p.chat FROM proposals p WHERE ({UNRESOLVED}) \
         AND p.chat IN (SELECT id FROM chats WHERE NOT archived)"
    ))?;
    let ids = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
    for id in ids {
        let id = ChatId::from_slice(&id?).ok_or_else(|| StoreError::Corrupt("chat id".into()))?;
        if needs_user(conn, id)? {
            chats.push(id);
        }
    }
    Ok(chats)
}

pub fn get(conn: &Connection, id: Uuid) -> Result<Option<Proposal>, StoreError> {
    let text: Option<String> = conn
        .query_row(
            "SELECT proposal FROM proposals WHERE id = ?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    text.map(|text| serde_json::from_str(&text).map_err(StoreError::from))
        .transpose()
}

/// Supplies credentials for newly allocated server IDs on approval. The
/// callback receives server and field names, never a secret from SQLite.
pub type SaveCredentials<'a> = dyn Fn(Uuid, &str, &[Field]) -> Result<(), StoreError> + 'a;

pub fn decide(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    revision: u32,
    approve: bool,
    save_credentials: &SaveCredentials<'_>,
) -> Result<Decision, StoreError> {
    let mut proposal = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("proposal"))?;
    if proposal.status != Status::Pending || proposal.revision != revision {
        return Err(StoreError::Refused(
            "Review the current proposal before deciding.",
        ));
    }
    require_stable_chat(ctx.conn(), &proposal)?;
    let result = if approve {
        let current = describe_batch(ctx.conn(), &proposal.requests)?;
        if current != proposal.diff {
            proposal.diff = current;
            proposal.revision += 1;
            Decision::ReviewAgain
        } else {
            if current.iter().any(|change| !change.applicable) {
                return Err(StoreError::Refused(
                    "One of the proposal's targets is unavailable.",
                ));
            }
            for request in &mut proposal.requests {
                let (hosted, keys) = match request {
                    ChangeRequest::AddMcpServer { transport, .. } => (
                        matches!(transport, Transport::Http { .. }),
                        transport.take_keys(),
                    ),
                    _ => (false, Vec::new()),
                };
                if let Some(mut server) = apply(
                    ctx,
                    request,
                    proposal.provenance.device.as_deref(),
                    save_credentials,
                )? {
                    server.hosted = hosted;
                    server.keys = keys;
                    proposal.servers.push(server);
                }
            }
            proposal.status = Status::Approved;
            Decision::Approved
        }
    } else {
        proposal.status = Status::Rejected;
        Decision::Rejected
    };
    if let Some(chat) = proposal.provenance.chat
        && proposal.status != Status::Pending
        && crate::subchats::close_ask(ctx, chat, id)?
    {
        // The user was faster than the parent.
        crate::subchats::post_up(ctx, chat, crate::subchats::Post::Closed { ask: id })?;
    }
    save(ctx, &proposal)?;
    Ok(result)
}

/// A subchat's parent turned the proposal down. Approving is only the
/// user's (D16), so there is no other word it can have. False once the user
/// has it or decided.
pub fn decline(ctx: &mut WriteCtx<'_>, chat: ChatId, id: Uuid) -> Result<bool, StoreError> {
    if !crate::subchats::close_ask(ctx, chat, id)? {
        return Ok(false);
    }
    let Some(mut proposal) = get(ctx.conn(), id)?.filter(|proposal| {
        proposal.status == Status::Pending && proposal.provenance.chat == Some(chat)
    }) else {
        return Ok(false);
    };
    proposal.status = Status::Rejected;
    proposal.by_parent = true;
    save(ctx, &proposal)?;
    Ok(true)
}

pub fn allow_again(ctx: &mut WriteCtx<'_>, id: Uuid, revision: u32) -> Result<(), StoreError> {
    let mut proposal = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("proposal"))?;
    require_stable_chat(ctx.conn(), &proposal)?;
    if !proposal.turned_down() || proposal.revision != revision || proposal.may_repeat {
        return Err(StoreError::Refused(
            "This proposal cannot be offered again.",
        ));
    }
    proposal.may_repeat = true;
    save(ctx, &proposal)
}

fn apply(
    ctx: &mut WriteCtx<'_>,
    request: &ChangeRequest,
    device: Option<&str>,
    save_credentials: &SaveCredentials<'_>,
) -> Result<Option<ServerReview>, StoreError> {
    match request {
        ChangeRequest::Setting {
            setting,
            value,
            project,
        } if value.is_null() => {
            ctx.reset_setting(setting, *project)?;
        }
        ChangeRequest::Setting {
            setting,
            value,
            project,
        } => {
            ctx.set_setting(setting, *project, value.clone())?;
        }
        ChangeRequest::CreateProject { name } => {
            ctx.create_project(name)?;
        }
        ChangeRequest::RenameProject { project, name } => {
            ctx.rename_project(*project, name)?;
        }
        ChangeRequest::LinkProject { project, reads } => {
            ctx.set_project_link(*project, *reads, true)?;
        }
        ChangeRequest::AllowCommand {
            project,
            command,
            folder,
        } => {
            ctx.set_grant(&allowed(command, folder).grant(*project), true)?;
        }
        ChangeRequest::AllowHost { project, host } => {
            ctx.set_grant(&host_grant(*project, host), true)?;
        }
        // Not a stored change: the core starts it once this is committed.
        // The same with a skill's file.
        ChangeRequest::StartChat { .. } | ChangeRequest::WriteSkill { .. } => {}
        ChangeRequest::AddModelServer { name, address } => {
            model_servers::add(ctx, name, &model_address(address)?)?;
        }
        ChangeRequest::RemoveModelServer { server } => {
            model_servers::remove(ctx, *server)?;
        }
        ChangeRequest::RemoveMcpServer { server } => {
            ctx.delete_mcp_server(*server)?;
        }
        ChangeRequest::SetMcpProjectEnabled {
            server,
            project,
            enabled,
        } => {
            ctx.set_mcp_server_enabled(*server, *project, *enabled)?;
        }
        ChangeRequest::SetMcpToolMark { server, tool, risk } => {
            let mut mark = mcp::tool_marks(ctx.conn(), *server)?
                .remove(tool)
                .ok_or(StoreError::NotFound("reviewed tool"))?;
            mark.risk = *risk;
            ctx.set_tool_mark(*server, tool, &mark)?;
        }
        ChangeRequest::AddMcpServer {
            name,
            transport,
            runs_on,
            ..
        } => {
            let owner = match runs_on {
                RunsOn::ThisDevice => {
                    Some(device.ok_or(StoreError::Refused("The executing device is unknown."))?)
                }
                RunsOn::EveryDevice => None,
            };
            let server = ctx.reserve_mcp_server(&transport.definition(name), owner)?;
            let secure: Vec<_> = transport
                .fields()
                .iter()
                .filter(|field| field.public_value.is_none())
                .cloned()
                .collect();
            save_credentials(server, name, &secure)?;
            return Ok(Some(ServerReview {
                id: server,
                name: name.clone(),
                check: ServerCheck::Waiting,
                hosted: false,
                keys: Vec::new(),
                asks: None,
                problem: None,
                tools: BTreeMap::new(),
                enabled_after: None,
            }));
        }
    }
    Ok(None)
}

pub fn risk_label(risk: Risk) -> &'static str {
    match risk {
        Risk::Read => "Read",
        Risk::ReversibleWrite => "Change",
        Risk::Confirmable => "Critical",
    }
}

fn save(ctx: &mut WriteCtx<'_>, proposal: &Proposal) -> Result<(), StoreError> {
    let chat = proposal
        .provenance
        .chat
        .ok_or(StoreError::NotFound("chat"))?;
    ctx.conn().execute(
        "UPDATE proposals SET proposal = ?2 WHERE id = ?1",
        params![proposal.id.to_string(), serde_json::to_string(proposal)?],
    )?;
    ctx.changed(Change::Chat(chat));
    // The chat list says whether one waits.
    ctx.changed(Change::Chats);
    Ok(())
}

pub struct CheckTarget {
    pub record: mcp::McpServerRecord,
    pub marks: BTreeMap<String, Risk>,
    pub project: ProjectId,
}

impl std::fmt::Debug for CheckTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckTarget")
            .field("project", &self.project)
            .finish_non_exhaustive()
    }
}

pub fn server_for_check(
    conn: &Connection,
    proposal: &Proposal,
    server_id: Uuid,
) -> Result<CheckTarget, StoreError> {
    require_stable_chat(conn, proposal)?;
    let review = proposal
        .servers
        .iter()
        .find(|server| server.id == server_id)
        .ok_or(StoreError::NotFound("proposal server"))?;
    let record = mcp::get_mcp_server(conn, server_id)?.ok_or(StoreError::NotFound("MCP server"))?;
    for request in &proposal.requests {
        if let ChangeRequest::AddMcpServer {
            name,
            transport,
            tool_marks,
            scope,
            ..
        } = request
            && *name == review.name
            && transport.definition(name) == record.definition
            && record.pending_review
            && !record.all_projects
        {
            let project = match scope {
                Scope::AllProjects => proposal.project,
                Scope::Projects { projects } if projects.contains(&proposal.project) => {
                    proposal.project
                }
                Scope::Projects { projects } => *projects
                    .first()
                    .ok_or(StoreError::NotFound("approved project"))?,
            };
            if !ops::project_is_live(conn, project)? {
                return Err(StoreError::NotFound("approved project"));
            }
            return Ok(CheckTarget {
                record,
                marks: tool_marks.clone(),
                project,
            });
        }
    }
    Err(StoreError::Refused("This server's definition has changed."))
}

pub fn checked(
    ctx: &mut WriteCtx<'_>,
    proposal_id: Uuid,
    server_id: Uuid,
    result: Result<BTreeMap<String, StoredMark>, ConnectProblem>,
) -> Result<(), StoreError> {
    let mut proposal = get(ctx.conn(), proposal_id)?.ok_or(StoreError::NotFound("proposal"))?;
    let asks = result.as_ref().err().and_then(|problem| {
        let review = proposal.servers.iter().find(|r| r.id == server_id)?;
        proposal.asks_after(review, problem)
    });
    let server = proposal
        .servers
        .iter_mut()
        .find(|server| server.id == server_id)
        .ok_or(StoreError::NotFound("proposal server"))?;
    if matches!(server.check, ServerCheck::Waiting | ServerCheck::Failed) {
        server.asks = asks;
        (server.check, server.problem) = match result {
            Ok(tools) => (ServerCheck::Ready(tools), None),
            Err(problem) => (ServerCheck::Failed, Some(problem)),
        };
        save(ctx, &proposal)?;
    }
    Ok(())
}

pub fn activate(
    ctx: &mut WriteCtx<'_>,
    proposal_id: Uuid,
    server_id: Uuid,
    picks: &BTreeMap<String, Risk>,
) -> Result<(), StoreError> {
    let mut proposal = get(ctx.conn(), proposal_id)?.ok_or(StoreError::NotFound("proposal"))?;
    require_stable_chat(ctx.conn(), &proposal)?;
    let last_row = match proposal.provenance.chat {
        Some(chat) => ctx.conn().query_row(
            "SELECT coalesce(max(seq), 0) FROM transcript WHERE chat = ?1",
            [chat.as_bytes().as_slice()],
            |row| row.get(0),
        )?,
        None => None,
    };
    let review = proposal
        .servers
        .iter_mut()
        .find(|server| server.id == server_id)
        .ok_or(StoreError::NotFound("proposal server"))?;
    let ServerCheck::Ready(tools) = &review.check else {
        return Err(StoreError::Refused("Test the server before turning it on."));
    };
    let (definition, scope) = proposal
        .requests
        .iter()
        .find_map(|request| match request {
            ChangeRequest::AddMcpServer {
                name,
                transport,
                scope,
                ..
            } if *name == review.name => Some((transport.definition(name), scope)),
            _ => None,
        })
        .ok_or(StoreError::NotFound("proposed server definition"))?;
    let stored =
        mcp::get_mcp_server(ctx.conn(), server_id)?.ok_or(StoreError::NotFound("MCP server"))?;
    if stored.definition != definition || stored.all_projects || !stored.pending_review {
        return Err(StoreError::Refused("This server's definition has changed."));
    }
    if picks.keys().any(|name| !tools.contains_key(name)) {
        return Err(StoreError::Refused("The tool list has changed."));
    }
    for (name, mark) in tools {
        let risk = picks.get(name).copied().unwrap_or(mark.risk);
        if (risk as u8) < (mark.risk as u8) {
            return Err(StoreError::Refused(
                "Only stricter tool permissions can be chosen here.",
            ));
        }
        ctx.set_tool_mark(
            server_id,
            name,
            &StoredMark {
                risk,
                definition_hash: mark.definition_hash.clone(),
            },
        )?;
    }
    let local = stored.runs_on_device.is_some();
    if local {
        ctx.set_mcp_local_scope(server_id, matches!(scope, Scope::AllProjects))?;
    }
    if let Scope::Projects { projects } = scope {
        for project in projects {
            if !ops::project_is_live(ctx.conn(), *project)? {
                return Err(StoreError::Refused(
                    "A project in the approved scope is unavailable.",
                ));
            }
            ctx.set_mcp_server_enabled(server_id, *project, true)?;
        }
    }
    ctx.activate_mcp_definition(&stored, matches!(scope, Scope::AllProjects))?;
    review.tools = tools
        .iter()
        .map(|(name, mark)| {
            let mut mark = mark.clone();
            mark.risk = picks.get(name).copied().unwrap_or(mark.risk);
            (name.clone(), mark)
        })
        .collect();
    review.check = ServerCheck::Enabled;
    review.enabled_after = last_row;
    save(ctx, &proposal)
}

/// The user declines a server they approved, before it is connected: it goes,
/// and with it everything only it had. Saying so twice changes nothing.
pub fn decline_server(
    ctx: &mut WriteCtx<'_>,
    proposal_id: Uuid,
    server_id: Uuid,
) -> Result<(), StoreError> {
    let mut proposal = get(ctx.conn(), proposal_id)?.ok_or(StoreError::NotFound("proposal"))?;
    require_stable_chat(ctx.conn(), &proposal)?;
    let review = proposal
        .servers
        .iter_mut()
        .find(|server| server.id == server_id)
        .ok_or(StoreError::NotFound("proposal server"))?;
    if review.check == ServerCheck::Declined {
        return Ok(());
    }
    // One that is gone already was removed in Settings.
    if let Some(record) = mcp::get_mcp_server(ctx.conn(), server_id)? {
        if review.check == ServerCheck::Enabled || !record.pending_review {
            return Err(StoreError::Refused(
                "This server is connected already. You can remove it in Settings.",
            ));
        }
        // A key that was saved before another one failed isn't in the
        // definition, whose names say what to forget.
        let mut definition = record.definition;
        if let McpTransport::Http { headers, .. } = &mut definition.transport {
            for name in &review.keys {
                if !headers.iter().any(|header| header.name == *name) {
                    headers.push(Setting {
                        name: name.clone(),
                        value: SettingValue::Secret,
                    });
                }
            }
        }
        ctx.redefine_reserved(server_id, &definition)?;
        ctx.delete_mcp_server(server_id)?;
    }
    review.check = ServerCheck::Declined;
    review.asks = None;
    review.problem = None;
    // Nothing of it is left: the same as a no to the whole card.
    if proposal
        .requests
        .iter()
        .all(|request| matches!(request, ChangeRequest::AddMcpServer { .. }))
        && proposal
            .servers
            .iter()
            .all(|server| server.check == ServerCheck::Declined)
    {
        proposal.status = Status::Rejected;
    }
    save(ctx, &proposal)
}

/// The server turned out to have no browser sign-in: its card asks for a
/// key instead.
pub fn ask_for_key(
    ctx: &mut WriteCtx<'_>,
    proposal_id: Uuid,
    server_id: Uuid,
) -> Result<(), StoreError> {
    let mut proposal = get(ctx.conn(), proposal_id)?.ok_or(StoreError::NotFound("proposal"))?;
    let refused = proposal
        .servers
        .iter()
        .any(|server| server.id == server_id && proposal.has_key(server));
    let server = proposal
        .servers
        .iter_mut()
        .find(|server| server.id == server_id && server.hosted)
        .ok_or(StoreError::NotFound("proposal server"))?;
    if server.check == ServerCheck::Failed && server.asks == Some(Asks::SignIn) {
        server.asks = Some(Asks::Key);
        server.problem = Some(if refused {
            ConnectProblem::KeyRefused
        } else {
            ConnectProblem::KeyMissing
        });
        save(ctx, &proposal)?;
    }
    Ok(())
}

/// Keeps how a server's browser sign-in stands: why it couldn't start, or
/// `SignInNeeded` once it can. Without it, only the device this runs on
/// knows.
pub fn sign_in_is(
    ctx: &mut WriteCtx<'_>,
    proposal_id: Uuid,
    server_id: Uuid,
    problem: ConnectProblem,
) -> Result<(), StoreError> {
    let mut proposal = get(ctx.conn(), proposal_id)?.ok_or(StoreError::NotFound("proposal"))?;
    let server = proposal
        .servers
        .iter_mut()
        .find(|server| server.id == server_id)
        .ok_or(StoreError::NotFound("proposal server"))?;
    if server.check == ServerCheck::Failed
        && server.asks == Some(Asks::SignIn)
        && server.problem.as_ref() != Some(&problem)
    {
        server.problem = Some(problem);
        save(ctx, &proposal)?;
    }
    Ok(())
}

/// Adds the user's key to a hosted server that has no browser sign-in. The
/// value goes to `save`, never into the proposal.
pub fn add_keys(
    ctx: &mut WriteCtx<'_>,
    proposal_id: Uuid,
    server_id: Uuid,
    save_credentials: &SaveCredentials<'_>,
) -> Result<(), StoreError> {
    let mut proposal = get(ctx.conn(), proposal_id)?.ok_or(StoreError::NotFound("proposal"))?;
    let target = server_for_check(ctx.conn(), &proposal, server_id)?;
    let takes_key = proposal
        .servers
        .iter()
        .any(|server| server.id == server_id && proposal.takes_key(server));
    let review = proposal
        .servers
        .iter_mut()
        .find(|server| server.id == server_id)
        .ok_or(StoreError::NotFound("proposal server"))?;
    if !takes_key {
        return Err(StoreError::Refused("This server doesn't ask for a key."));
    }
    let fields: Vec<_> = review
        .keys
        .iter()
        .map(|name| Field {
            name: name.clone(),
            public_value: None,
        })
        .collect();
    let transport = proposal
        .requests
        .iter_mut()
        .find_map(|request| match request {
            ChangeRequest::AddMcpServer {
                name,
                transport: transport @ Transport::Http { .. },
                ..
            } if *name == review.name => Some(transport),
            _ => None,
        })
        .ok_or(StoreError::NotFound("proposed server definition"))?;
    transport.take_keys();
    if let Transport::Http { headers, .. } = transport {
        headers.extend(fields.iter().cloned());
    }
    let definition = transport.definition(&review.name);
    if definition.is_unencrypted() {
        return Err(StoreError::Refused(
            "A server with credentials needs HTTPS.",
        ));
    }
    definition
        .validate()
        .map_err(|error| StoreError::Invalid(error.to_string()))?;
    ctx.redefine_reserved(target.record.id, &definition)?;
    save_credentials(server_id, &review.name, &fields)?;
    review.check = ServerCheck::Waiting;
    review.asks = None;
    review.problem = None;
    save(ctx, &proposal)
}

/// The approved proposal whose server still waits to be turned on. Others
/// may name the server too, such as one that would remove it.
pub fn waiting_for(conn: &Connection, server: Uuid) -> Result<Option<Proposal>, StoreError> {
    let mut query = conn
        .prepare("SELECT proposal FROM proposals WHERE instr(proposal, ?1) > 0 ORDER BY rowid")?;
    let texts = query.query_map([server.to_string()], |row| row.get::<_, String>(0))?;
    for text in texts {
        let proposal: Proposal = serde_json::from_str(&text?)?;
        if proposal.servers.iter().any(|review| {
            review.id == server
                && !matches!(review.check, ServerCheck::Enabled | ServerCheck::Declined)
        }) {
            return Ok(Some(proposal));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod hidden_text {
    use aitvaras_model::hides;

    #[test]
    fn text_a_card_wouldnt_show_is_found_and_ordinary_text_isnt() {
        for c in [
            '\u{ad}',
            '\u{34f}',
            '\u{61c}',
            '\u{180e}',
            '\u{200b}',
            '\u{200d}',
            '\u{202e}',
            '\u{2060}',
            '\u{3164}',
            '\u{fe00}',
            '\u{fe0e}',
            '\u{feff}',
            '\u{ffa0}',
            '\u{e0041}',
            '\u{e0100}',
            '\u{e01ef}',
        ] {
            assert!(hides(c), "U+{:04X}", u32::from(c));
        }
        assert!(
            !"Prüfe die Tabelle – 你好, שלום, ⚠\u{fe0f} 👍"
                .chars()
                .any(hides)
        );
    }
}
