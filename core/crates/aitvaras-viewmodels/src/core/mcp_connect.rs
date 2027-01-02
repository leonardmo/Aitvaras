//! Connecting a hosted MCP server after the user's Connect (#123): try it,
//! start the browser sign-in if it wants one, turn it on, and let the agent
//! carry on in the same chat.
//!
//! The approved card is the only way in. Nothing here opens a browser: the
//! card shows whose page it is, and the user taps.

use aitvaras_contain::{lock, supervised};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_chat::ChatError;
use aitvaras_mesh::DeviceId;
use aitvaras_model::{
    ChatId, ConnectProblem, DefinitionHash, McpTransport, ProjectId, StoredMark, Tool,
    ToolDefinition, ToolError, ToolOutput, Trigger,
};
use aitvaras_store::mcp::{
    McpServerRecord, get_mcp_server, list_mcp_servers, servers_in_project, tool_marks,
};
use aitvaras_store::proposals::{self, Asks, Proposal, ServerCheck};
use aitvaras_store::{Change, Store, StoreError, WriteCtx, chats};
use aitvaras_tools::{Gateway, McpSecrets, SignInError, SignInOffer, SignInState};
use serde_json::Value;
use tokio::sync::broadcast;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{Core, CoreError};
use crate::mcp_servers::{McpToolRow, ToolMarkKind, listed_tools};
use crate::mcp_sign_in::{run_for_user, run_for_user_in, run_for_user_on, user_action};
use crate::proposals::{
    ProposalCredential, ServerStep, header_value, is_credential, key_count, problem_logged,
    review_server, save_credential,
};
use crate::repo_servers::Listed;

/// What came of trying a server from Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum McpConnection {
    Connected {
        tools: Vec<McpToolRow>,
    },
    /// Its page is ready to open: see `subscribe_mcp_sign_ins`.
    SignIn,
    /// It has no browser sign-in, so it takes a key. `problem` is there when
    /// it refused the one it got.
    NeedsKey {
        problem: Option<String>,
    },
    Failed {
        problem: String,
        /// It has one key, which `set_mcp_server_key` replaces.
        has_key: bool,
    },
}

impl McpConnection {
    /// A failed check of a server that takes `keys` keys.
    fn failed(problem: ConnectProblem, keys: usize) -> Self {
        match problem {
            // Set up on another device, whose key isn't here.
            ConnectProblem::KeyMissing => Self::NeedsKey { problem: None },
            ConnectProblem::KeyRefused => Self::NeedsKey {
                problem: Some(problem.sentence()),
            },
            problem => Self::Failed {
                problem: problem.sentence(),
                has_key: keys == 1,
            },
        }
    }

    /// It wants a sign-in, and has none Aitvaras can use.
    fn without_sign_in(keys: usize) -> Self {
        // It wanted something other than the key it has.
        let refused = keys > 0;
        let problem = if refused {
            ConnectProblem::KeyRefused
        } else {
            ConnectProblem::KeyMissing
        };
        Self::failed(problem, keys)
    }
}

/// How long the agent's turn may still run before it hears of the server
/// only with the user's next message.
const CARRY_ON: Duration = Duration::from_secs(10 * 60);

/// A project's own list of servers, not yet answered.
struct Offer {
    chat: ChatId,
    project: ProjectId,
    folder: String,
    servers: Vec<Listed>,
}

/// A server's tools by name, each with its starting mark.
type ToolsFound = Vec<(String, StoredMark)>;

/// Reaching a server and changing its key pass the policy as the user's own
/// action and are in the activity log (D14).
struct ConnectAction {
    definition: ToolDefinition,
    gateway: Arc<Gateway>,
    server: McpServerRecord,
    folder: PathBuf,
    /// What the log's one line can't say.
    result: Mutex<Option<Result<ToolsFound, ConnectProblem>>>,
}

impl fmt::Debug for ConnectAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectAction")
            .field("server", &self.server.id)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for ConnectAction {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let result = self.gateway.check_server(&self.server, &self.folder).await;
        let result = result.map_err(|error| error.problem());
        let output = match &result {
            Ok(_) => Ok(done(&self.definition)),
            Err(problem) => Err(problem_logged(problem, &self.server)),
        };
        {
            let mut slot = lock(&self.result);
            *slot = Some(result);
        }
        output
    }
}

struct KeyAction {
    definition: ToolDefinition,
    store: Store,
    secrets: Arc<dyn McpSecrets>,
    server: McpServerRecord,
    key: Zeroizing<String>,
    /// For its first key: asks the server whether it takes one at all. Once a
    /// server names a key, no device signs in to it any more.
    ask: Option<Ask>,
}

/// The question whether a server has a sign-in.
struct Ask {
    gateway: Arc<Gateway>,
    folder: PathBuf,
    /// Tests: the answer.
    answer: Option<SignInOffer>,
}

impl Ask {
    async fn offer(&self, server: &McpServerRecord) -> SignInOffer {
        match self.answer {
            Some(answer) => answer,
            None => self.gateway.sign_in_offer(server, &self.folder).await,
        }
    }
}

impl fmt::Debug for KeyAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyAction")
            .field("server", &self.server.id)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for KeyAction {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        if let Some(ask) = &self.ask {
            let why = match ask.offer(&self.server).await {
                SignInOffer::No => None,
                SignInOffer::Yes => {
                    Some("This server has a sign-in in the browser, so it takes no key.")
                }
                SignInOffer::Unknown => Some(
                    "Aitvaras couldn't find out whether this server has a sign-in in the \
                     browser. Try again when it can be reached.",
                ),
            };
            if let Some(why) = why {
                return Err(ToolError::Failed(why.into()));
            }
        }
        let (server, key, secrets) = (self.server.id, self.key.clone(), self.secrets.clone());
        self.store
            .write(move |ctx| {
                ctx.add_mcp_key(server, |header| {
                    let key = header_value(header, key.to_string());
                    if !is_credential(&key) {
                        return Err(StoreError::Refused("Enter the server's key."));
                    }
                    save_credential(secrets.as_ref(), server, header, &key)
                })
            })
            .await
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        Ok(done(&self.definition))
    }
}

/// The user's answer to a project's own list of servers.
struct OfferAction {
    definition: ToolDefinition,
    store: Store,
    offer: Mutex<Option<Offer>>,
    /// Each server gets its card, or none does.
    review: bool,
    /// How many cards there are.
    staged: AtomicU32,
}

impl fmt::Debug for OfferAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfferAction")
            .field("review", &self.review)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for OfferAction {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let Some(offer) = lock(&self.offer).take() else {
            return Err(ToolError::Failed("This was already answered.".into()));
        };
        let (chat, project, review) = (offer.chat, offer.project, self.review);
        let requests = offer
            .servers
            .into_iter()
            .map(|server| server.into_request(project))
            .collect();
        let (folder, device) = (offer.folder, self.store.device_hex());
        let staged = self
            .store
            .write(move |ctx| {
                proposals::set_list_offered(ctx, &folder)?;
                if !review {
                    return Ok(0);
                }
                // Without room for all, the offer stays for later.
                proposals::stage_listed(ctx, chat, project, device, requests)
            })
            .await
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        self.staged.store(staged as u32, Ordering::Relaxed);
        Ok(done(&self.definition))
    }
}

/// A change to a server that the user makes on its page.
struct EditAction {
    definition: ToolDefinition,
    store: Store,
    change: Mutex<Option<Edit>>,
}

type Edit = Box<dyn FnOnce(&mut WriteCtx<'_>) -> Result<(), StoreError> + Send>;

impl fmt::Debug for EditAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EditAction").finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for EditAction {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let change = lock(&self.change).take();
        let change = change.ok_or_else(|| ToolError::Failed("It ran already.".into()))?;
        self.store
            .write(change)
            .await
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        Ok(done(&self.definition))
    }
}

fn done(definition: &ToolDefinition) -> ToolOutput {
    ToolOutput {
        summary: definition.title.clone(),
        detail: None,
    }
}

impl Core {
    /// Checks one server of an approved proposal. A hosted one goes on from
    /// there by itself; a command waits for the user's look at its tools.
    pub(super) async fn check_proposed(
        self: &Arc<Self>,
        gateway: Arc<Gateway>,
        proposal: Uuid,
        server: Uuid,
    ) -> Result<(), CoreError> {
        let result = self.try_proposed(gateway, proposal, server).await;
        if result.is_err() && self.stands(proposal, server, ServerCheck::Declined).await {
            // The user declined it meanwhile: nothing failed.
            return Ok(());
        }
        result
    }

    async fn try_proposed(
        self: &Arc<Self>,
        gateway: Arc<Gateway>,
        proposal: Uuid,
        server: Uuid,
    ) -> Result<(), CoreError> {
        let approved = self.load_proposal(&proposal.to_string()).await?;
        let checked =
            review_server(self, gateway.clone(), approved, server, ServerStep::Check).await;
        let approved = self.load_proposal(&proposal.to_string()).await?;
        // A failed check is on the card, with its reason.
        let checked = checked.map(drop);
        let Some(review) = approved.servers.iter().find(|review| review.id == server) else {
            return checked;
        };
        if !review.hosted {
            return checked;
        }
        match (&review.check, review.asks) {
            (ServerCheck::Ready(_), _) => {
                let (chat, name) = (approved.provenance.chat, review.name.clone());
                let project = approved.project;
                let asked = approved.provenance.trigger == Trigger::Agent;
                let step = ServerStep::TurnOn(Default::default());
                let on = review_server(self, gateway, approved, server, step).await;
                if on.is_err() && self.stands(proposal, server, ServerCheck::Enabled).await {
                    // Another check was faster, and told the agent.
                    return Ok(());
                }
                on?;
                let here = self
                    .read_blocking(move |conn| servers_in_project(conn, project))
                    .await?;
                // A server the user picked from a list isn't the answer to
                // anything the agent does.
                if let Some(chat) = chat
                    && asked
                    && here.iter().any(|on| on.id == server)
                {
                    self.carry_on(chat, &name);
                }
                Ok(())
            }
            (ServerCheck::Enabled, _) => Ok(()),
            (_, Some(Asks::SignIn)) => {
                let started = crate::mcp_sign_in::run(self, gateway.clone(), server, false).await;
                let state = gateway.sign_ins().borrow().get(&server).cloned();
                let Some(SignInState::Failed(error)) = state else {
                    return started;
                };
                if started.is_err() {
                    // On the card, so that another device sees it too: the
                    // sign-in's state is only here.
                    self.store
                        .write(move |ctx| match error {
                            SignInError::Unsupported => {
                                proposals::ask_for_key(ctx, proposal, server)
                            }
                            error => {
                                let problem = ConnectProblem::SignIn(error.to_string());
                                proposals::sign_in_is(ctx, proposal, server, problem)
                            }
                        })
                        .await?;
                }
                Ok(())
            }
            _ => checked,
        }
    }

    /// The user's key for a hosted server without a browser sign-in.
    pub async fn enter_server_key(
        self: &Arc<Self>,
        proposal: &str,
        server: &str,
        keys: Vec<ProposalCredential>,
    ) -> Result<(), CoreError> {
        self.enter_server_key_for(proposal, server, keys, None)
            .await
    }

    pub(crate) async fn enter_server_key_for(
        self: &Arc<Self>,
        proposal: &str,
        server: &str,
        keys: Vec<ProposalCredential>,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let approved = self.load_proposal(proposal).await?;
        let id = approved.id;
        let server = super::mcp_server_id(server)?;
        let gateway = self.running_gateway()?;
        let step = ServerStep::Keys {
            values: ServerStep::key_values(keys),
            from: requested_by.map(|device| device.to_hex().chars().take(12).collect()),
        };
        review_server(self, gateway.clone(), approved, server, step).await?;
        self.check_proposed(gateway, id, server).await
    }

    /// The user declines a server they approved, at any step before it is
    /// connected: it goes, with its keys and its sign-in on this device. No
    /// gateway tool exposes this action.
    pub async fn decline_proposal_server(
        &self,
        proposal: &str,
        server: &str,
    ) -> Result<(), CoreError> {
        self.decline_proposal_server_for(proposal, server, None)
            .await
    }

    pub(crate) async fn decline_proposal_server_for(
        &self,
        proposal: &str,
        server: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let approved = self.load_proposal(proposal).await?;
        let server = super::mcp_server_id(server)?;
        if self
            .stands(approved.id, server, ServerCheck::Declined)
            .await
        {
            return Ok(());
        }
        let step = ServerStep::Decline {
            from: requested_by.map(|device| device.to_hex().chars().take(12).collect()),
        };
        review_server(self, self.running_gateway()?, approved, server, step)
            .await
            .map(drop)
    }

    /// The names of the servers this chat's project lists in its own
    /// `.mcp.json`, while the user hasn't answered the offer to look at them.
    /// Nothing is added or started: the file is untrusted input.
    pub async fn listed_servers(&self, chat: &str) -> Result<Vec<String>, CoreError> {
        let Some(offer) = self.offer(chat).await? else {
            return Ok(Vec::new());
        };
        Ok(offer
            .servers
            .into_iter()
            .map(|server| server.name)
            .collect())
    }

    /// The user's answer. To `review`, each server gets its own card in the
    /// chat, with what the file says now; Connect and Approve stay theirs.
    /// Returns how many cards there are.
    pub async fn answer_listed_servers(&self, chat: &str, review: bool) -> Result<u32, CoreError> {
        self.answer_listed_servers_for(chat, review, None).await
    }

    pub(crate) async fn answer_listed_servers_for(
        &self,
        chat: &str,
        review: bool,
        requested_by: Option<&DeviceId>,
    ) -> Result<u32, CoreError> {
        let Some(offer) = self.offer(chat).await? else {
            return Ok(0);
        };
        let (chat, count) = (offer.chat, offer.servers.len());
        let servers = if count == 1 { "server" } else { "servers" };
        let title = match review {
            true => format!("Ask about the {count} MCP {servers} the project lists"),
            false => format!("Not now for the {count} MCP {servers} the project lists"),
        };
        let action = Arc::new(OfferAction {
            definition: user_action("mcp.answer_list", &title),
            store: self.store.clone(),
            offer: Mutex::new(Some(offer)),
            review,
            staged: AtomicU32::new(0),
        });
        run_for_user_in(self, action.clone(), requested_by, Some(chat)).await?;
        Ok(action.staged.load(Ordering::Relaxed))
    }

    async fn offer(&self, chat: &str) -> Result<Option<Offer>, CoreError> {
        let chat: ChatId = chat.parse().map_err(|_| CoreError::not_found("chat"))?;
        self.read_blocking(move |conn| {
            let Some(record) = chats::get(conn, chat)? else {
                return Ok(None);
            };
            // Only a chat that could propose servers itself.
            if !record.user_started || record.archived {
                return Ok(None);
            }
            let Some(folder) = chats::folder(conn, record.project)? else {
                return Ok(None);
            };
            if proposals::list_offered(conn, &folder)? {
                return Ok(None);
            }
            let known: Vec<_> = list_mcp_servers(conn)?
                .into_iter()
                .map(|server| server.definition.name.to_lowercase())
                .collect();
            let mut servers = crate::repo_servers::read(std::path::Path::new(&folder));
            servers.retain(|server| !known.contains(&server.name.to_lowercase()));
            Ok((!servers.is_empty()).then_some(Offer {
                chat,
                project: record.project,
                folder,
                servers,
            }))
        })
        .await
    }

    /// Settings: tries a server and starts its browser sign-in if it wants
    /// one (Add server, Sign In, Try Again).
    pub async fn connect_mcp_server(
        self: &Arc<Self>,
        server: &str,
    ) -> Result<McpConnection, CoreError> {
        let server = super::mcp_server_id(server)?;
        let gateway = self.running_gateway()?;
        let record = self.hosted_server(server).await?;
        let folder = self.chats.folder(ProjectId::GENERAL).await;
        let folder = folder.map_err(|message| CoreError::Invalid { message })?;
        let title = format!("Connect {}", record.definition.name);
        let keys = key_count(&record);
        let action = Arc::new(ConnectAction {
            definition: user_action("mcp.connect", &title),
            gateway: gateway.clone(),
            server: record,
            folder,
            result: Mutex::default(),
        });
        let ran = run_for_user(self, action.clone()).await;
        let result = lock(&action.result).take();
        let Some(result) = result else {
            ran?;
            return Err(CoreError::Invalid {
                message: "The connection check stopped.".into(),
            });
        };
        // It lets anyone connect, but refused a call.
        let refused = matches!(
            gateway.sign_ins().borrow().get(&server),
            Some(SignInState::Needed { .. })
        );
        match result {
            Ok(tools) if !refused => {
                let marks = self
                    .read_blocking(move |conn| tool_marks(conn, server))
                    .await?;
                Ok(McpConnection::Connected {
                    tools: listed_tools(&action.server, tools, &marks),
                })
            }
            Ok(_) | Err(ConnectProblem::SignInNeeded) => {
                let started = crate::mcp_sign_in::run(self, gateway.clone(), server, false).await;
                match gateway.sign_ins().borrow().get(&server) {
                    Some(SignInState::Failed(SignInError::Unsupported)) => {
                        Ok(McpConnection::without_sign_in(keys))
                    }
                    _ => started.map(|()| McpConnection::SignIn),
                }
            }
            Err(problem) => Ok(McpConnection::failed(problem, keys)),
        }
    }

    /// Settings: the key of a server without a browser sign-in, on this
    /// device.
    pub async fn set_mcp_server_key(&self, server: &str, key: String) -> Result<(), CoreError> {
        self.set_mcp_server_key_for(server, key, None).await
    }

    pub(crate) async fn set_mcp_server_key_for(
        &self,
        server: &str,
        key: String,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let record = self.hosted_server(super::mcp_server_id(server)?).await?;
        let title = format!("Save the key of {}", record.definition.name);
        // The store refuses one that waits on its card, and one whose key has
        // a name already has no sign-in.
        let first = key_count(&record) == 0 && !record.pending_review;
        let ask = if first {
            let folder = self.chats.folder(ProjectId::GENERAL).await;
            let folder = folder.map_err(|message| CoreError::Invalid { message })?;
            Some(Ask {
                gateway: self.running_gateway()?,
                folder,
                answer: self.mcp_offer,
            })
        } else {
            None
        };
        let action = Arc::new(KeyAction {
            definition: user_action("mcp.set_key", &title),
            store: self.store.clone(),
            secrets: self.mcp_secrets.clone(),
            server: record,
            key: Zeroizing::new(key),
            ask,
        });
        run_for_user_on(self, action, requested_by).await
    }

    /// A server's page: the address the user typed. Returns the server's ID,
    /// a new one for another host ([`WriteCtx::set_mcp_address`]).
    pub async fn set_mcp_server_address(
        &self,
        server: &str,
        address: String,
    ) -> Result<String, CoreError> {
        let record = self.hosted_server(super::mcp_server_id(server)?).await?;
        let id = Arc::new(Mutex::new(record.id));
        let title = format!("Change the address of {}", record.definition.name);
        self.edit_server("mcp.set_address", &title, {
            let id = id.clone();
            move |ctx| {
                let now = ctx.set_mcp_address(record.id, &address)?;
                *lock(&id) = now;
                Ok(())
            }
        })
        .await?;
        let id = *lock(&id);
        Ok(id.to_string())
    }

    /// A server's page: a new value for one of its secrets, on this device.
    pub async fn replace_mcp_secret(
        &self,
        server: &str,
        setting: &str,
        value: String,
    ) -> Result<(), CoreError> {
        self.replace_mcp_secret_for(server, setting, value, None)
            .await
    }

    pub(crate) async fn replace_mcp_secret_for(
        &self,
        server: &str,
        setting: &str,
        value: String,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let record = self.any_server(super::mcp_server_id(server)?).await?;
        let title = format!("Replace {setting} of {}", record.definition.name);
        let (secrets, setting) = (self.mcp_secrets.clone(), setting.to_owned());
        let value = Zeroizing::new(value);
        self.edit_server_for("mcp.set_key", &title, requested_by, move |ctx| {
            ctx.replace_mcp_secret(record.id, &setting, |definition| {
                let value = match definition.transport {
                    McpTransport::Http { .. } => header_value(&setting, value.to_string()),
                    McpTransport::Stdio { .. } => value.clone(),
                };
                if !is_credential(&value) {
                    return Err(StoreError::Refused("Enter the new value."));
                }
                save_credential(secrets.as_ref(), record.id, &setting, &value)
            })
        })
        .await
    }

    /// A server's page: what one of its tools counts as from now on, for the
    /// version of it the user saw.
    pub async fn set_mcp_tool_mark(
        &self,
        server: &str,
        tool: &str,
        mark: ToolMarkKind,
        definition: String,
    ) -> Result<(), CoreError> {
        let record = self.any_server(super::mcp_server_id(server)?).await?;
        let word = match mark {
            ToolMarkKind::Read => "Reads",
            ToolMarkKind::Change => "Changes",
            ToolMarkKind::Critical => "Critical",
        };
        let title = format!("Mark {tool} of {} as {word}", record.definition.name);
        let tool = tool.to_owned();
        self.edit_server("mcp.set_mark", &title, move |ctx| {
            let server = get_mcp_server(ctx.conn(), record.id)?;
            if server
                .ok_or(StoreError::NotFound("MCP server"))?
                .pending_review
            {
                return Err(StoreError::Refused(
                    "Finish connecting this server on its card in the chat.",
                ));
            }
            let mark = StoredMark {
                risk: mark.into(),
                definition_hash: DefinitionHash(definition),
            };
            ctx.set_tool_mark(record.id, &tool, &mark)
        })
        .await
    }

    pub(super) async fn edit_server(
        &self,
        name: &str,
        title: &str,
        change: impl FnOnce(&mut WriteCtx<'_>) -> Result<(), StoreError> + Send + 'static,
    ) -> Result<(), CoreError> {
        self.edit_server_for(name, title, None, change).await
    }

    async fn edit_server_for(
        &self,
        name: &str,
        title: &str,
        requested_by: Option<&DeviceId>,
        change: impl FnOnce(&mut WriteCtx<'_>) -> Result<(), StoreError> + Send + 'static,
    ) -> Result<(), CoreError> {
        let action = Arc::new(EditAction {
            definition: user_action(name, title),
            store: self.store.clone(),
            change: Mutex::new(Some(Box::new(change))),
        });
        run_for_user_on(self, action, requested_by).await
    }

    pub(super) async fn any_server(&self, server: Uuid) -> Result<McpServerRecord, CoreError> {
        self.read_blocking(move |conn| get_mcp_server(conn, server))
            .await?
            .ok_or_else(|| CoreError::not_found("MCP server"))
    }

    /// Settings connects and gives keys to web servers only: a command runs
    /// after its own card.
    async fn hosted_server(&self, server: Uuid) -> Result<McpServerRecord, CoreError> {
        let record = self.any_server(server).await?;
        match record.definition.transport {
            McpTransport::Http { .. } => Ok(record),
            McpTransport::Stdio { .. } => Err(CoreError::Invalid {
                message: "Only a web server connects here.".into(),
            }),
        }
    }

    /// Goes on with a card's server once its browser sign-in worked.
    pub(super) fn finish_sign_ins(self: &Arc<Self>) {
        let Some(gateway) = self.gateway.clone() else {
            return;
        };
        let states = gateway.sign_ins();
        let core = Arc::downgrade(self);
        let gateway = Arc::downgrade(&gateway);
        self.runtime.spawn(supervised(move || {
            let (mut states, core, gateway) = (states.clone(), core.clone(), gateway.clone());
            async move {
                let mut done = std::collections::HashSet::new();
                while states.changed().await.is_ok() {
                    let signed_in: std::collections::HashSet<Uuid> = states
                        .borrow_and_update()
                        .iter()
                        .filter(|(_, state)| **state == SignInState::SignedIn)
                        .map(|(server, _)| *server)
                        .collect();
                    let (Some(core), Some(gateway)) = (core.upgrade(), gateway.upgrade()) else {
                        return;
                    };
                    for server in signed_in.difference(&done).copied() {
                        let (core, gateway) = (core.clone(), gateway.clone());
                        core.runtime.clone().spawn(async move {
                            if let Some(proposal) = core.waiting_proposal(server).await {
                                // A failure is on the card.
                                let _ = core.check_proposed(gateway, proposal.id, server).await;
                            }
                        });
                    }
                    done = signed_in;
                }
            }
        }));
    }

    async fn stands(&self, proposal: Uuid, server: Uuid, check: ServerCheck) -> bool {
        self.load_proposal(&proposal.to_string())
            .await
            .is_ok_and(|proposal| {
                proposal
                    .servers
                    .iter()
                    .any(|review| review.id == server && review.check == check)
            })
    }

    async fn waiting_proposal(&self, server: Uuid) -> Option<Proposal> {
        self.read_blocking(move |conn| proposals::waiting_for(conn, server))
            .await
            .ok()
            .flatten()
    }

    /// Tells the agent its server is there, once its turn is over. The note
    /// names nothing the server said about itself (D19).
    fn carry_on(self: &Arc<Self>, chat: ChatId, server: &str) {
        let note = format!(
            "[Aitvaras] The user connected the MCP server {server}. Its tools are available in \
             this chat now, through the aitvaras MCP server; if you don't see them, look with \
             its find_tools. Carry on with what the user asked for."
        );
        let core = Arc::downgrade(self);
        let mut changes = self.store.subscribe();
        self.runtime.spawn(async move {
            let deadline = tokio::time::Instant::now() + CARRY_ON;
            loop {
                let Some(core) = core.upgrade() else {
                    return;
                };
                // After Stop nothing goes on by itself: the user's next
                // message finds the tools.
                let stopped = core
                    .read_blocking(move |conn| chats::get(conn, chat))
                    .await
                    .ok()
                    .flatten()
                    .is_none_or(|record| record.automation_paused);
                if stopped {
                    return;
                }
                match core.chats.send_note(chat, &note).await {
                    Err(ChatError::Busy) => {}
                    _ => return,
                }
                drop(core);
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => return,
                    () = a_chat_changed(&mut changes) => {}
                }
            }
        });
    }
}

async fn a_chat_changed(changes: &mut broadcast::Receiver<Change>) {
    loop {
        match changes.recv().await {
            Ok(Change::Chats) | Err(broadcast::error::RecvError::Lagged(_)) => return,
            Ok(_) => {}
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use aitvaras_agents::launch::{LaunchSpec, Profile};
    use aitvaras_model::Mode;
    use aitvaras_testkit::RecordingNotifier;
    use aitvaras_testkit::tracker::World;
    use aitvaras_tools::socket::HANDSHAKE;
    use aitvaras_tools::{CallState, LaunchContext};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::sync::watch;

    use super::*;
    use crate::proposals::StoredMcpSecrets;
    use crate::{CoreConfig, GatewayHelper, McpServerInput, McpServerKind};

    #[test]
    fn settings_asks_for_a_key_again_only_when_it_was_refused() {
        let asks = |problem: Option<&str>| McpConnection::NeedsKey {
            problem: problem.map(Into::into),
        };
        let refused = asks(Some("The server didn't accept this key."));
        let failed = McpConnection::failed;
        assert_eq!(failed(ConnectProblem::KeyRefused, 1), refused);
        assert_eq!(failed(ConnectProblem::KeyMissing, 1), asks(None));
        assert_eq!(McpConnection::without_sign_in(1), refused);
        assert_eq!(McpConnection::without_sign_in(0), asks(None));
        // Settings can replace one key, not several.
        for (keys, replaceable) in [(0, false), (1, true), (2, false)] {
            let wanted = McpConnection::Failed {
                problem: "The server didn't answer in time.".into(),
                has_key: replaceable,
            };
            assert_eq!(failed(ConnectProblem::Timeout, keys), wanted);
        }
    }

    /// What an agent gets for its call of a tool.
    async fn call(core: &Core, dir: &std::path::Path, tool: &str) -> String {
        let gateway = core.running_gateway().unwrap();
        let (_sender, state) = watch::channel(CallState {
            mode: Mode::Ask,
            turn: Some("turn-1".into()),
        });
        let spec = LaunchSpec::new(dir, Profile::default_home("default"));
        let launch = LaunchContext::new(&spec, "claude", None, Some(ProjectId::GENERAL), state);
        let registration = gateway.register_launch(launch).unwrap();
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        tokio::spawn(gateway.serve_stream(theirs));
        let (read, mut write) = tokio::io::split(ours);
        let hello = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }});
        let ready = serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let list = serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
        let call = serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": tool, "arguments": {}}});
        let token = registration.token().expose();
        let mut lines = BufReader::new(read).lines();
        for (line, answer) in [
            (format!("{HANDSHAKE} {token}"), None),
            (hello.to_string(), Some("\"id\":1")),
            (ready.to_string(), None),
            (list.to_string(), Some("\"id\":2")),
            (call.to_string(), Some("\"id\":3")),
        ] {
            write
                .write_all(format!("{line}\n").as_bytes())
                .await
                .unwrap();
            let Some(answer) = answer else { continue };
            loop {
                let line = lines.next_line().await.unwrap().unwrap();
                if line.contains(answer) {
                    if answer.ends_with('3') {
                        return line;
                    }
                    break;
                }
            }
        }
        unreachable!()
    }

    /// Settings' Sign In also helps with a server that lets anyone connect
    /// and refuses only the calls.
    #[tokio::test(flavor = "multi_thread")]
    async fn settings_signs_in_to_a_server_whose_calls_need_it() {
        let world = World::start().await;
        world.change(|b| {
            b.valid = vec![String::new()];
            b.calls_need_sign_in = true;
        });
        let dir = tempfile::tempdir().unwrap();
        let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
        config.home = Some(dir.path().to_path_buf());
        config.gateway_helper = Some(GatewayHelper {
            program: "/nonexistent/aitvaras-mcp".into(),
            args: vec![],
        });
        config.mcp_secrets = Some(Arc::new(StoredMcpSecrets(Arc::new(
            aitvaras_mesh::MemorySecretStore::new(),
        ))));
        let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
        let input = McpServerInput {
            name: "tracker".into(),
            kind: McpServerKind::Http,
            target: world.url(),
            args: vec![],
            settings: vec![],
            runs_locally_only: false,
            all_projects: true,
        };
        let server = core.add_mcp_server(input).await.unwrap();
        let connected = core.connect_mcp_server(&server).await.unwrap();
        assert!(matches!(connected, McpConnection::Connected { .. }));

        let refused = call(&core, dir.path(), "tracker__check").await;
        assert!(refused.contains("sign in"), "{refused}");
        let connected = core.connect_mcp_server(&server).await.unwrap();
        assert_eq!(connected, McpConnection::SignIn);
    }
}
