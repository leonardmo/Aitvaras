//! The Agents group of a device's page (#344; agents.md, "Account
//! profiles"): the agents set up there, their accounts and sign-ins.
//!
//! Adding, renaming and removing an account are changes on the device that
//! has it, so they pass its policy as [`ACCOUNTS_TOOL`] and are logged.
//! Agents never get the tool. Each account signs in through the CLI's own
//! sign-in, in a CLI home of its own (D13).

use std::sync::Arc;

use aitvaras_agents::login::LoginCli;
use aitvaras_agents::pi_release;
use aitvaras_chat::{Backend, agent_name, agent_title};
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_store::accounts::{self, Account};
use aitvaras_store::{Store, StoreError};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::chats::{ChatAgent, ChatModel};
use crate::error::CoreError;
use crate::logins::{CliRow, LoginRow, Logins, SignInCli, SignInState, SignOut};

/// The policy tool that adds, renames and removes accounts.
pub const ACCOUNTS_TOOL: &str = "agent.accounts";

/// An agent the user picked, with the account when the device has several.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPick {
    pub agent: ChatAgent,
    /// The account's id ([`AgentAccount::id`]); `None` for the first one.
    pub account: Option<String>,
}

impl From<ChatAgent> for AgentPick {
    fn from(agent: ChatAgent) -> Self {
        AgentPick {
            agent,
            account: None,
        }
    }
}

impl AgentPick {
    pub fn new(agent: ChatAgent, account: Option<String>) -> Self {
        AgentPick { agent, account }
    }

    pub(crate) fn backend(&self) -> Result<Backend, CoreError> {
        let Some(account) = &self.account else {
            return Ok(self.agent.kind().into());
        };
        Backend::parse(account)
            .filter(|backend| backend.kind == self.agent.kind())
            .ok_or_else(|| CoreError::not_found("account"))
    }
}

/// One account of an agent on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AgentAccount {
    pub id: String,
    pub agent: ChatAgent,
    /// "Claude Code", or "Claude Code (Work)" for a named one.
    pub title: String,
    /// The user's name for it; empty when they gave none.
    pub name: String,
    pub state: SignInState,
    /// Why the last check couldn't tell ([`CliRow::problem`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The CLI's version, once read.
    pub version: Option<String>,
    /// The models it offers, once read.
    pub models: Vec<ChatModel>,
    /// Why they couldn't be read the last time, in a sentence. Not while the
    /// account isn't signed in: that is the reason then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models_problem: Option<String>,
}

/// The Pi that came with a device's Aitvaras, for local models. It has no
/// account and updates only with Aitvaras (D32).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct BundledPi {
    pub version: String,
    /// Whether it is there: a build can be made without it.
    pub found: bool,
}

impl BundledPi {
    pub(crate) fn here() -> Self {
        BundledPi {
            version: pi_release::version().to_owned(),
            found: pi_release::bundled().is_some(),
        }
    }
}

/// Whether this build came with Pi, so that local models can run here.
pub fn ships_pi() -> bool {
    pi_release::bundled().is_some()
}

/// The licenses of Pi and of what is compiled into it.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn pi_notices() -> String {
    pi_release::NOTICES.to_owned()
}

/// This device's own agents.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AgentsView {
    pub accounts: Vec<AgentAccount>,
    /// Every CLI, installed or not, for Add Agent….
    pub clis: Vec<CliRow>,
    /// Sign-ins in progress, and how each account's last one ended.
    pub logins: Vec<LoginRow>,
    /// What runs local models here.
    pub pi: Option<BundledPi>,
    /// Which version of each CLI chats run, and its updates.
    pub programs: Vec<crate::AgentProgram>,
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait AgentsListener: Send + Sync {
    /// The whole view: it is small and changes rarely.
    fn on_agents(&self, agents: AgentsView);
}

pub(crate) fn load(
    conn: &rusqlite::Connection,
    logins: &Logins,
) -> Result<Vec<AgentAccount>, StoreError> {
    let mut rows = Vec::new();
    for account in accounts::active(conn)? {
        let Some(backend) = Backend::parse(&account.id) else {
            continue;
        };
        let read = aitvaras_store::agent_models::get(conn, &account.id)?;
        let models: Vec<aitvaras_agents::ModelInfo> = read
            .as_ref()
            .and_then(|read| serde_json::from_str(&read.models).ok())
            .unwrap_or_default();
        let checked = logins.account_check(&account.id);
        let models_problem = read
            .as_ref()
            .map(|read| read.problem.trim_end_matches('.'))
            .filter(|problem| !problem.is_empty())
            .filter(|_| matches!(checked.state, SignInState::SignedIn | SignInState::Unknown))
            .map(|problem| format!("Its models couldn't be read: {problem}."));
        rows.push(AgentAccount {
            agent: ChatAgent::of(backend.kind),
            title: aitvaras_chat::backend_title(conn, &backend)?,
            name: account.name,
            state: checked.state,
            problem: checked.problem,
            version: read.and_then(|read| read.cli_version().map(str::to_owned)),
            models: models.into_iter().map(ChatModel::from).collect(),
            models_problem,
            id: account.id,
        });
    }
    Ok(rows)
}

/// The accounts in use here, and with `unset` also each agent nobody set up:
/// its CLI's own login.
pub(crate) fn backends(
    conn: &rusqlite::Connection,
    unset: bool,
) -> Result<Vec<Backend>, StoreError> {
    let mut ids: Vec<String> = accounts::active(conn)?.into_iter().map(|a| a.id).collect();
    if unset {
        for &kind in aitvaras_agents::AgentKind::ALL {
            ids.extend(accounts::main(conn, agent_name(kind))?.filter(|main| !ids.contains(main)));
        }
    }
    Ok(ids.iter().filter_map(|id| Backend::parse(id)).collect())
}

/// The list of the account that stands for an agent (`accounts::main`):
/// never a removed one's.
pub(crate) fn main_models(
    conn: &rusqlite::Connection,
    kind: &str,
) -> Result<Option<aitvaras_store::agent_models::AgentModels>, StoreError> {
    match accounts::main(conn, kind)? {
        Some(account) => aitvaras_store::agent_models::get(conn, &account),
        None => Ok(None),
    }
}

/// The version of `kind`'s CLI here: all its accounts run the same one, so
/// the newest any of them read. One that is signed out may not have read it
/// since an update.
pub(crate) fn cli_version(
    conn: &rusqlite::Connection,
    kind: &str,
) -> Result<Option<String>, StoreError> {
    let mut ids: Vec<String> = accounts::active(conn)?
        .into_iter()
        .map(|account| account.id)
        .filter(|id| accounts::split(id).is_some_and(|(agent, _)| agent == kind))
        .collect();
    ids.extend(accounts::main(conn, kind)?.filter(|main| !ids.contains(main)));
    let mut versions = Vec::new();
    for id in ids {
        let read = aitvaras_store::agent_models::get(conn, &id)?;
        versions.extend(read.and_then(|read| read.cli_version().map(str::to_owned)));
    }
    Ok(newest(versions.iter().map(String::as_str)).map(str::to_owned))
}

/// The newest of these versions.
pub(crate) fn newest<'a>(versions: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    versions.max_by_key(|version| aitvaras_agents::models::version_numbers(version))
}

/// What the tool does, as it is stored in the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub(crate) enum Change {
    Add {
        agent: ChatAgent,
        name: String,
    },
    Rename {
        account: String,
        name: String,
        /// Only for the log.
        title: String,
    },
    Remove {
        account: String,
        title: String,
    },
}

#[derive(Debug)]
pub struct AccountsTool {
    store: Store,
    logins: Arc<Logins>,
    definition: ToolDefinition,
}

impl AccountsTool {
    pub fn new(store: Store, logins: Arc<Logins>) -> Arc<Self> {
        Arc::new(AccountsTool {
            store,
            logins,
            definition: ToolDefinition {
                name: ACCOUNTS_TOOL.to_owned(),
                title: "Change this device's agents".to_owned(),
                description: "Adds, renames or removes an agent's account on this device. \
                              Removing signs it out; its chats stay readable."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "do": {"enum": ["add", "rename", "remove"]},
                        "agent": {"type": "string"},
                        "account": {"type": "string"},
                        "name": {"type": "string"}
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
        StoreError::Invalid(why) => format!("This can't be done: {why}."),
        StoreError::NotFound(_) => "This account isn't here any more.".to_owned(),
        other => other.to_string(),
    })
}

#[async_trait]
impl Tool for AccountsTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        match serde_json::from_value::<Change>(input.clone()) {
            Ok(Change::Add { agent, name }) if name.trim().is_empty() => {
                format!("Add {}", agent_title(agent.kind()))
            }
            Ok(Change::Add { agent, name }) => {
                format!("Add {} ({})", agent_title(agent.kind()), name.trim())
            }
            Ok(Change::Rename { title, name, .. }) => format!("Rename {title} to {}", name.trim()),
            Ok(Change::Remove { title, .. }) => format!("Remove {title} and sign it out"),
            Err(_) => "Change this device's agents".to_owned(),
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let change: Change =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let mut detail = None;
        let summary = match change {
            Change::Add { agent, name } => {
                let kind = agent.kind();
                if !login_cli(agent).is_some_and(|cli| self.logins.installed(cli)) {
                    return Err(ToolError::Failed(format!(
                        "{} isn't installed on this device.",
                        agent_title(kind)
                    )));
                }
                let own: String = uuid::Uuid::new_v4()
                    .simple()
                    .to_string()
                    .chars()
                    .take(12)
                    .collect();
                let logins = Arc::clone(&self.logins);
                self.store
                    .write(move |ctx| {
                        let account = accounts::add(ctx, agent_name(kind), &name, &own)?;
                        // In the same write: without its home the account
                        // could never be used, so it isn't added.
                        logins.prepare(&account.id).map_err(StoreError::Invalid)
                    })
                    .await
                    .map_err(failed)?;
                format!("Added {}", agent_title(kind))
            }
            Change::Rename { account, name, .. } => {
                self.store
                    .write(move |ctx| accounts::rename(ctx, &account, &name))
                    .await
                    .map_err(failed)?;
                "Renamed the account".to_owned()
            }
            Change::Remove { account, title } => {
                // Out of use first, so nothing starts on it any more.
                let id = account.clone();
                self.store
                    .write(move |ctx| accounts::remove(ctx, &id))
                    .await
                    .map_err(failed)?;
                self.logins.end_for(&account).await;
                match self.logins.sign_out(&account).await {
                    SignOut::Done => format!("Removed {title}"),
                    SignOut::Kept => format!("Removed {title} without signing it out"),
                    SignOut::Failed(why) => {
                        // `Core::remove_agent` tells the user.
                        detail = Some(format!(
                            "{title} is removed, but couldn't be signed out: {why}. Its sign-in \
                             stays in the CLI's folder there, unused."
                        ));
                        format!("Removed {title}")
                    }
                }
            }
        };
        // The new list, and its sign-in state.
        let logins = Arc::clone(&self.logins);
        tokio::spawn(async move { logins.refresh(true).await });
        Ok(ToolOutput { summary, detail })
    }
}

/// `None` for Pi, which has no login.
pub(crate) fn login_cli(agent: ChatAgent) -> Option<LoginCli> {
    match agent {
        ChatAgent::ClaudeCode => Some(LoginCli::ClaudeCode),
        ChatAgent::Codex => Some(LoginCli::Codex),
        ChatAgent::Pi => None,
    }
}

/// `None` for Pi, which has no login.
pub(crate) fn sign_in_cli(backend: &Backend) -> Option<SignInCli> {
    match ChatAgent::of(backend.kind) {
        ChatAgent::ClaudeCode => Some(SignInCli::ClaudeCode),
        ChatAgent::Codex => Some(SignInCli::Codex),
        ChatAgent::Pi => None,
    }
}

/// The account a sign-in is for: in use, and of `cli`.
pub(crate) fn for_sign_in(
    conn: &rusqlite::Connection,
    cli: SignInCli,
    id: &str,
) -> Result<Option<Account>, StoreError> {
    Ok(accounts::get(conn, id)?
        .filter(|account| !account.removed)
        .filter(|account| {
            Backend::parse(&account.id).is_some_and(|b| sign_in_cli(&b) == Some(cli))
        }))
}
