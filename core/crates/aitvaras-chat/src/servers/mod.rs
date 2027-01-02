//! The user's servers for agents, after one yes per server and chat (D42,
//! `docs/features/areas.md`).
//!
//! Two tools behind the gateway:
//! - `aitvaras_ask_server` asks the user for those the task needs, each with
//!   its own answer: only look, or look and change. A server whose identity
//!   nobody confirmed is a question of its own before that (`identity.rs`).
//! - `aitvaras_server` runs a command there.
//!
//! Aitvaras holds the area, never the agent's word: it runs the user's own `ssh`
//! itself (`ssh.rs`), through a connection that knows only the server of the
//! yes (`connection.rs`), and sorts every command by fixed rules
//! ([`aitvaras_commands::on_server`]).

mod agents;
mod card;
mod config;
mod connection;
mod identity;
mod ssh;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aitvaras_commands::{ServerRisk, on_server};
use aitvaras_model::{
    ASK_SERVER_TOOL, ApprovalScope, ChatId, FixedCall, RESULT_NOTE, Risk, SERVER_TOOL, Screening,
    Tool, ToolDefinition, ToolError, ToolOutput, plain_name,
};
use aitvaras_policy::Engine;
use aitvaras_ssh_keys::KeyError;
use aitvaras_ssh_keys::agent::LoginKey;
use aitvaras_store::agent_keys::AgentServer;
use aitvaras_store::agent_keys::{self, Held};
use aitvaras_store::servers::Area;
use aitvaras_store::{Store, StoreError, chats, restricted, servers, worktrees};
use aitvaras_tools::{AitvarasTool, CallState, LaunchContext};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::github::{clean, hides};
use agents::AgentKeys;
pub use agents::{CannotSign, KeyAsk, Pick, Prepared, key_asks, prepare};
pub use card::{
    KeyNeed, ServerAsk, ServerCard, ServerConfirm, answer_scope, answer_words, server_card,
    time_words,
};
use config::Roots;
use connection::{AgentSignIn, Connection, Connections, Ended, Refused};
use identity::Known;
pub use ssh::{Place, SignIn, Ssh, fingerprints};

const MOST_COMMAND: usize = 16 * 1024;
const USUAL_TIME: u64 = 120;
const MOST_TIME: u64 = 600;
/// The most servers one question names. An answer has a bit for each.
const MOST_SERVERS: usize = 8;
/// After so many questions the user turned down, an agent asks no more until
/// they write again.
const MOST_NO: usize = 3;
const NOTHING_RAN: &str = "Nothing ran there.";

fn failed(why: impl Into<String>) -> ToolError {
    ToolError::Failed(why.into())
}

fn store_failed(_: StoreError) -> ToolError {
    failed("Aitvaras can't read its own settings right now.")
}

struct Shared {
    store: Store,
    engine: Arc<Engine>,
    connections: Connections,
    keys: AgentKeys,
    minds: Mutex<Minds>,
}

/// What Aitvaras keeps in mind while it runs. Losing it asks once more, never less.
#[derive(Debug, Default)]
struct Minds {
    /// Names whose server showed another key than expected.
    doubts: HashSet<String>,
    /// Unknown addresses the user lets a chat contact.
    may_look: HashSet<(ChatId, String)>,
    /// What the user turned down in a chat since their last message there,
    /// with how many they had written.
    no: HashMap<ChatId, TurnedDown>,
}

#[derive(Debug, Default)]
struct TurnedDown {
    /// The user's messages by then.
    messages: usize,
    /// Cards on which they allowed nothing.
    cards: usize,
    asked: Vec<BTreeSet<String>>,
}

impl Shared {
    fn minds(&self) -> MutexGuard<'_, Minds> {
        self.minds.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn doubts(&self, server: &str) -> bool {
        self.minds().doubts.contains(server)
    }

    fn doubt(&self, server: &str) {
        self.minds().doubts.insert(server.to_owned());
    }

    fn trust(&self, server: &str) {
        self.minds().doubts.remove(server);
    }

    fn may_look(&self, chat: ChatId, address: &str) {
        self.minds().may_look.insert((chat, address.to_owned()));
    }

    /// How many messages the user wrote in `chat`. In a chat an agent started
    /// they can be an agent's, so none counts there.
    fn messages(&self, chat: ChatId) -> usize {
        let count = self.store.read(|conn| {
            let by_user = chats::get(conn, chat)?.is_some_and(|chat| chat.user_started);
            Ok(if by_user {
                chats::user_messages(conn, chat, 0)?.1
            } else {
                0
            })
        });
        count.unwrap_or(0)
    }

    /// One card's noes. `all`: nothing on it was allowed.
    fn turned_down(&self, chat: ChatId, asked: Vec<BTreeSet<String>>, all: bool) {
        if asked.is_empty() {
            return;
        }
        let messages = self.messages(chat);
        let mut minds = self.minds();
        let no = minds.no.entry(chat).or_default();
        if no.messages != messages {
            *no = TurnedDown {
                messages,
                ..TurnedDown::default()
            };
        }
        no.cards += usize::from(all);
        no.asked.extend(asked);
    }

    /// Refuses a question the user turned down already, or a wider one, until
    /// they write something new. A smaller one is fine.
    fn nagged(&self, chat: ChatId, asked: &BTreeSet<String>) -> Screening {
        let now = self.messages(chat);
        let minds = self.minds();
        let no = minds.no.get(&chat).filter(|no| no.messages == now);
        if no.is_some_and(|no| no.cards >= MOST_NO || no.asked.iter().any(|no| no.is_subset(asked)))
        {
            return Screening::Refused(
                "The user turned this down. Don't ask for it again by yourself, and don't look \
                 for a way around it: go on without it or tell them what you would need."
                    .into(),
            );
        }
        Screening::Usual
    }
}

/// The tools, for [`aitvaras_tools::Gateway::add_tool`].
#[derive(Clone)]
pub struct ServerTools(Arc<Shared>);

impl std::fmt::Debug for ServerTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServerTools")
    }
}

impl Shared {
    /// Where a server of the user's settings is. Nothing connects.
    async fn find(&self, server: &str) -> Result<ssh::Found, String> {
        let folders = self.store.read(|conn| {
            let projects = chats::folders(conn)?.into_iter().map(|(_, path)| path);
            let trees = worktrees::list(conn)?.into_iter().map(|tree| tree.path);
            Ok(projects.chain(trees).map(PathBuf::from).collect::<Vec<_>>())
        });
        let folders = folders.map_err(|error| store_failed(error).to_string())?;
        let own = |address: &str| {
            self.store
                .read(|conn| servers::known(conn, &self.store.device_hex(), address))
                .map_err(|error| store_failed(error).to_string())
        };
        // The user gave the name, so looking for it tells nobody anything new.
        let ssh = self.connections.ssh();
        ssh.find(server, &Roots::new(folders), own, |_| true).await
    }
}

#[derive(Debug)]
struct Offer {
    tools: ServerTools,
    ask: bool,
}

impl ServerTools {
    /// `dir` holds the connections' sockets: private to the user, and where no
    /// sandbox reaches. It is made when the first one needs it.
    pub fn new(store: Store, engine: Arc<Engine>, dir: PathBuf) -> Self {
        ServerTools(Arc::new(Shared {
            connections: Connections::new(store.clone(), dir),
            store,
            engine,
            keys: AgentKeys::default(),
            minds: Mutex::default(),
        }))
    }

    /// Another `ssh`, for tests.
    pub fn with_ssh(self, ssh: Ssh) -> Self {
        self.0.connections.set_ssh(ssh);
        self
    }

    /// The agents' login key in this device's secure hardware (D48). Without
    /// one it exists in memory only.
    pub fn with_login_key(self, key: Arc<dyn LoginKey>) -> Self {
        self.0.keys.set_login(key);
        self
    }

    /// [`Self::with_login_key`], once the app has read it. What was approved
    /// for another key doesn't count any more.
    pub fn set_login_key(&self, key: Arc<dyn LoginKey>) {
        self.0.keys.set_login(key);
    }

    /// Takes the user's approval for the agents' key, as their device signed
    /// it, if it is the one that the card asked for. Before the card's answer.
    pub async fn take_approval(&self, ask: &KeyAsk, approval: &str) -> Result<(), KeyError> {
        let shared = &self.0;
        shared
            .keys
            .take(&shared.store, ask.number(), approval)
            .await
    }

    /// Looks up a server by its name here, for the list in Settings. Nothing
    /// signs in. The error is for the user.
    pub async fn look_up(&self, name: &str) -> Result<AgentServer, String> {
        agents::as_entry(name, &self.0.find(name).await?)
    }

    /// Asks for the approval that [`Self::test`] needs.
    pub fn ask_test(&self, server: &str) -> Result<KeyAsk, String> {
        self.0.keys.ask_test(&self.0.store, server)
    }

    /// Signs in once with the agents' key, to see whether the server takes it.
    /// The error is for the user.
    pub async fn test(&self, ask: &KeyAsk, approval: &str) -> Result<(), String> {
        let shared = &self.0;
        let held = (shared.keys.checked(&shared.store, ask.number(), approval))
            .map_err(|error| format!("This approval doesn't count: {error}."))?;
        let server = (shared.store)
            .read(|conn| agent_keys::server(conn, ask.server()))
            .map_err(|error| store_failed(error).to_string())?
            .ok_or("This server isn't in the list any more.")?;
        let found = shared.find(&server.name).await?;
        let found = agents::by_agents_key(&server.name, found, &server)?;
        let login = shared.keys.login().map_err(|error| error.to_string())?;
        shared
            .connections
            .test(&server.name, &found, AgentSignIn { login, held })
            .await
    }

    /// Takes it back, when the card's answer didn't count after all.
    pub async fn drop_approval(&self, ask: &KeyAsk) {
        let number = ask.id();
        let drop = (self.0.store).write(move |ctx| agent_keys::use_up(ctx, &number));
        let _ = drop.await;
    }

    /// Ends what a crashed run left open. Also done before the first use.
    pub async fn start(&self) {
        self.0.connections.watch().await;
    }

    /// The user ends the chat's work on `server`: nothing more goes there
    /// without a new yes, its connection closes, and what runs through it
    /// stops, in Full access too.
    pub async fn end(&self, chat: ChatId, server: &str) -> Result<(), StoreError> {
        self.start().await;
        let (me, name) = (self.0.store.device_hex(), server.to_owned());
        let ended = self
            .0
            .store
            .write(move |ctx| servers::end(ctx, &me, chat, &name))
            .await;
        // Whether or not that could be written.
        self.0.connections.end(&(chat, server.to_owned()));
        ended.map(|_| ())
    }

    /// Closes every connection, when Aitvaras quits.
    pub async fn shutdown(&self) {
        self.0.connections.shutdown().await;
    }

    /// For tests: whether [`Self::shutdown`] ran.
    #[doc(hidden)]
    pub fn is_shut_down(&self) -> bool {
        self.0.connections.is_shut_down()
    }

    pub fn all(&self) -> Vec<Arc<dyn AitvarasTool>> {
        [true, false]
            .into_iter()
            .map(|ask| {
                let tools = self.clone();
                Arc::new(Offer { tools, ask }) as Arc<dyn AitvarasTool>
            })
            .collect()
    }
}

impl AitvarasTool for Offer {
    fn for_launch(&self, launch: &LaunchContext) -> Option<Arc<dyn Tool>> {
        let chat = launch.chat?;
        // Not for one that never leaves its sandbox (Lockdown, background
        // jobs).
        launch.writing()?;
        let shared = self.tools.0.clone();
        // What a command says leaves this device, like a search on the web.
        let mark = shared
            .store
            .read(|conn| restricted::mark(conn, chat))
            .ok()?;
        if !restricted::may_browse(mark) {
            return None;
        }
        let call = Arc::new(Call {
            shared,
            chat,
            folder: launch.cwd.clone(),
            state: launch.state.clone(),
        });
        let definition = if self.ask {
            ask_definition()
        } else {
            run_definition()
        };
        Some(Arc::new(ServerTool(call, definition)))
    }
}

/// One launch's view.
struct Call {
    shared: Arc<Shared>,
    chat: ChatId,
    folder: PathBuf,
    state: watch::Receiver<CallState>,
}

impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Call")
            .field("chat", &self.chat)
            .finish_non_exhaustive()
    }
}

/// The user's yes to a server, as it is now.
struct Yes {
    changes: bool,
    place: Place,
}

impl Call {
    fn full_access(&self) -> bool {
        let mode = self.state.borrow().mode;
        self.shared.engine.in_full_access(self.chat, mode)
    }

    fn yes(&self, server: &str) -> Result<Option<Yes>, ToolError> {
        let area = self
            .shared
            .store
            .read(|conn| servers::get(conn, &self.shared.store.device_hex(), self.chat, server))
            .map_err(store_failed)?;
        Ok(area.and_then(|area| {
            Some(Yes {
                changes: area.changes,
                place: serde_json::from_str(&area.place).ok()?,
            })
        }))
    }

    /// Where agents write on this device.
    fn roots(&self) -> Result<Roots, ToolError> {
        let folders = self.shared.store.read(|conn| {
            let projects = chats::folders(conn)?.into_iter().map(|(_, path)| path);
            let trees = worktrees::list(conn)?.into_iter().map(|tree| tree.path);
            Ok(projects.chain(trees).map(PathBuf::from).collect::<Vec<_>>())
        });
        let folders = folders.map_err(store_failed)?;
        Ok(Roots::new(folders.into_iter().chain([self.folder.clone()])))
    }

    async fn find(&self, server: &str) -> Result<ssh::Found, String> {
        let roots = self.roots().map_err(|error| error.to_string())?;
        let store = &self.shared.store;
        let own = |address: &str| {
            store
                .read(|conn| servers::known(conn, &store.device_hex(), address))
                .map_err(|error| store_failed(error).to_string())
        };
        let may_look = |address: &str| {
            let key = (self.chat, address.to_owned());
            self.shared.minds().may_look.contains(&key)
        };
        let ssh = self.shared.connections.ssh();
        let found = ssh.find(server, &roots, own, may_look).await?;
        agents::whose_key(store, server, found)
    }

    /// What the card has to ask the approval key for, too.
    fn ask_key(
        &self,
        server: &str,
        place: &Place,
        command: Option<&str>,
    ) -> Result<Option<KeyAsk>, ToolError> {
        let shared = &self.shared;
        shared
            .keys
            .ask(&shared.store, self.chat, server, place, command)
    }

    /// Where a command would go and by whose key, before anything connects.
    async fn place_of(&self, server: &str, yes: Option<&Yes>) -> Result<Option<Place>, ToolError> {
        if !self.full_access() {
            return Ok(yes.map(|yes| yes.place.clone()));
        }
        // Looking it up takes a moment, which most users need never wait for.
        let any = self.shared.store.read(agent_keys::any_in_use);
        if !any.map_err(store_failed)? {
            return Ok(None);
        }
        let found = self.find(server).await;
        Ok(Some(
            found
                .map_err(|why| failed(format!("{NOTHING_RAN} {why}")))?
                .place,
        ))
    }

    /// The approval to sign in with at `place`, where one is needed. One for a
    /// single command is used up here, and only for the step it was asked for.
    async fn sign_in(
        &self,
        place: &Place,
        step: &FixedRun,
    ) -> Result<Option<AgentSignIn>, Refused> {
        if place.sign_in == SignIn::Own {
            return Ok(None);
        }
        let shared = &self.shared;
        let held = shared
            .keys
            .held(&shared.store, self.chat, &step.server, place);
        let held = held.map_err(|_| Refused::NoApproval)?;
        let mine = step.key.as_ref().map(KeyAsk::id);
        let fits = |held: &Held| match &held.command {
            None => true,
            Some(command) => *command == step.command && Some(&held.number) == mine.as_ref(),
        };
        let held = held
            .into_iter()
            .filter(fits)
            .min_by_key(|held| held.command.is_some());
        let held = held.ok_or(Refused::NoApproval)?;
        if held.command.is_some() {
            let number = held.number.clone();
            let taken = shared
                .store
                .write(move |ctx| agent_keys::use_up(ctx, &number))
                .await;
            if !taken.unwrap_or(false) {
                return Err(Refused::NoApproval);
            }
        }
        let login = shared.keys.login().map_err(|_| Refused::NoApproval)?;
        Ok(Some(AgentSignIn { login, held }))
    }

    /// The card's facts, looked up: whose server it is first, one at a time,
    /// then all that the task needs on one card.
    async fn fix_ask(self: &Arc<Self>, input: &Value) -> Result<FixedCall, ToolError> {
        let invalid = |why: String| Err(ToolError::InvalidInput(why));
        let asked = input["servers"].as_array().map_or(&[][..], Vec::as_slice);
        if asked.is_empty() || asked.len() > MOST_SERVERS {
            return invalid(format!("`servers` names 1 to {MOST_SERVERS} servers."));
        }
        let mut names = Vec::new();
        for ask in asked {
            let change = match ask["access"].as_str() {
                Some("look") => false,
                Some("change") => true,
                _ => return invalid("`access` is look or change.".into()),
            };
            let server = name(ask)?;
            if names.iter().any(|(name, _)| *name == server) {
                return invalid(format!("{server} is in `servers` twice."));
            }
            names.push((server, change));
        }
        let mut wanted = Vec::new();
        let mut shown = Vec::new();
        for (server, change) in names {
            let identity = self.identify(&server).await.map_err(failed)?;
            let place = match self.ask_who(&server, identity) {
                Known::Yes(found) => found.place,
                Known::Ask(first) => return Ok(first),
            };
            let now = self
                .yes(&server)?
                .filter(|yes| yes.place.still(&place).is_some());
            if now.as_ref().is_some_and(|now| now.changes || !change) && !self.full_access() {
                continue;
            }
            let mut line = json!({
                "server": server,
                "access": if change { "change" } else { "look" },
                "place": place.shown(),
                "keys": place.fingerprints(),
                "may_look": now.is_some(),
            });
            // In Full access nobody is asked here, and so not for a key.
            let key = match self.full_access() {
                true => None,
                false => self.ask_key(&server, &place, None)?,
            };
            if let Some(key) = &key {
                line[agents::ASKED] = json!(key);
            }
            shown.push(line);
            wanted.push(Wanted {
                server,
                place,
                change,
                key,
            });
        }
        let input = json!({
            "servers": shown,
            "reason": input["reason"].as_str().and_then(|text| plain_name(text, 300)),
        });
        Ok(FixedCall {
            tool: Arc::new(FixedAsk {
                call: Arc::clone(self),
                definition: ask_definition(),
                wanted,
                shown: AtomicBool::new(false),
                answer: Mutex::default(),
            }),
            input,
        })
    }

    async fn fix_run(self: &Arc<Self>, input: &Value) -> Result<FixedCall, ToolError> {
        let server = name(input)?;
        let command = input["command"]
            .as_str()
            .map(|command| command.replace("\r\n", "\n"))
            .filter(|command| !command.trim().is_empty())
            .ok_or_else(|| ToolError::InvalidInput("`command` is missing.".into()))?;
        if command.len() > MOST_COMMAND {
            return Err(ToolError::InvalidInput(
                "`command` is too long. Send it in parts.".into(),
            ));
        }
        if hides(&command) {
            return Err(ToolError::InvalidInput(
                "`command` has characters that don't show, or long gaps. The user must be able to \
                 see all of it, so write it without them."
                    .into(),
            ));
        }
        let seconds = match &input["timeout_seconds"] {
            Value::Null => USUAL_TIME,
            value => value
                .as_u64()
                .filter(|seconds| (1..=MOST_TIME).contains(seconds))
                .ok_or_else(|| {
                    ToolError::InvalidInput(format!("`timeout_seconds` is 1 to {MOST_TIME}."))
                })?,
        };
        // Before the command is read, which can take a moment.
        let yes = self.yes(&server)?;
        if yes.is_none() {
            self.covers(&server, None, false)?;
        }
        let text = command.clone();
        let sorted = tokio::task::spawn_blocking(move || on_server(&text))
            .await
            .map_err(|_| failed("Aitvaras can't read this command."))?;
        self.covers(&server, yes.as_ref(), sorted.looks)?;
        let place = self.place_of(&server, yes.as_ref()).await?;
        let key = match &place {
            Some(place) => self.ask_key(&server, place, Some(&command))?,
            None => None,
        };
        let mut definition = run_definition();
        // Only the user's own check makes an approval, so only they answer.
        definition.always_asks =
            key.is_some() || sorted.risks.iter().any(|risk| risk.always_asks());
        definition.risk = match (definition.always_asks, sorted.looks) {
            (true, _) => Risk::Confirmable,
            (false, true) => Risk::Read,
            (false, false) => Risk::ReversibleWrite,
        };
        let does: Vec<_> = sorted.risks.iter().map(|risk| risk.words()).collect();
        let mut input = json!({
            "server": server,
            "command": command,
            "timeout_seconds": seconds,
            "place": yes.map(|yes| yes.place.shown()),
            "looks": sorted.looks,
            "does": does,
        });
        if let Some(key) = &key {
            input[agents::ASKED] = json!(key);
            input["place"] = json!(place.map(|place| place.shown()));
        }
        Ok(FixedCall {
            tool: Arc::new(FixedRun {
                call: Arc::clone(self),
                definition,
                server,
                command,
                looks: sorted.looks,
                risks: sorted.risks,
                limit: Duration::from_secs(seconds),
                key,
                shown: AtomicBool::new(false),
                yes: AtomicBool::new(false),
            }),
            input,
        })
    }

    /// Whether the chat may do this there at all. A card for the single step
    /// doesn't replace that.
    fn covers(&self, server: &str, yes: Option<&Yes>, looks: bool) -> Result<(), ToolError> {
        if self.full_access() {
            return Ok(());
        }
        match yes {
            Some(yes) if yes.changes || looks => Ok(()),
            Some(_) => Err(failed(format!(
                "{NOTHING_RAN} The user lets this chat only look at {server}, and this isn't on \
                 Aitvaras's short list of commands that only read. Look with a simpler command, or \
                 if the task needs a change, ask them with {ASK_SERVER_TOOL} and access change."
            ))),
            None => Err(failed(format!(
                "{NOTHING_RAN} The user hasn't allowed {server} in this chat. If the task needs \
                 it, ask them with {ASK_SERVER_TOOL}."
            ))),
        }
    }

    /// The user's answer, or Full access. The error is for the agent.
    async fn allow(&self, wanted: &[Wanted], answer: ApprovalScope) -> Result<String, ToolError> {
        // Nobody read a card, so nothing stays allowed after it.
        if self.full_access() {
            return Ok(format!(
                "Allowed while the chat has Full access. Use {SERVER_TOOL}."
            ));
        }
        // A plain yes, as from a notification, is the narrow one.
        let (look, change, always) = match answer {
            ApprovalScope::Servers {
                look,
                change,
                always,
            } => (look, change, always),
            _ => (u16::MAX, 0, false),
        };
        let (mut areas, mut told, mut no) = (Vec::new(), String::new(), Vec::new());
        for (at, wanted) in wanted.iter().enumerate() {
            let has = |mask: u16| mask & (1 << at) != 0;
            let server = &wanted.server;
            let changes = has(change);
            told.push_str(&match (changes, has(look)) {
                (true, _) => format!("{server}: look and change. "),
                (_, true) => {
                    // The user chose the narrower one on the card.
                    if wanted.change && matches!(answer, ApprovalScope::Servers { .. }) {
                        no.push(BTreeSet::from([wanted.changing()]));
                    }
                    format!("{server}: only look, with commands that only read. ")
                }
                _ => {
                    no.push(BTreeSet::from([wanted.looking()]));
                    format!("{server}: not allowed, so don't ask for it again. ")
                }
            });
            if changes || has(look) {
                let place = serde_json::to_string(&wanted.place)
                    .map_err(|error| failed(error.to_string()))?;
                areas.push((
                    wanted.place.shown(),
                    Area {
                        server: server.clone(),
                        place,
                        changes,
                    },
                ));
            }
        }
        self.shared.turned_down(self.chat, no, areas.is_empty());
        let (chat, me) = (self.chat, self.shared.store.device_hex());
        self.shared
            .store
            .write(move |ctx| {
                for (shown, area) in &areas {
                    servers::allow(ctx, chat, area)?;
                    if always {
                        servers::allow_always(ctx, &me, chat, shown, area)?;
                    }
                }
                Ok(())
            })
            .await
            .map_err(|_| failed("This chat can't get a server any more."))?;
        let until = if always {
            "It counts for this project's chats until they take it back."
        } else {
            "It counts for this chat until they end it."
        };
        Ok(format!(
            "The user's answer: {told}{until} Use {SERVER_TOOL}. Deleting data, restarting a \
             machine and a few other things still ask them."
        ))
    }

    async fn connection(&self, step: &FixedRun) -> Result<Arc<Connection>, ToolError> {
        let server = step.server.as_str();
        let free = self.full_access();
        let yes = self.yes(server)?;
        let allowed = yes.map(|yes| yes.place);
        let place = allowed.clone().filter(|_| !free);
        if !free {
            if place.is_none() {
                self.covers(server, None, false)?;
            }
            // By the project's yes: the user sees it in this chat, too.
            let (me, chat, name) = (self.shared.store.device_hex(), self.chat, server.to_owned());
            let store = &self.shared.store;
            store
                .write(move |ctx| servers::join(ctx, &me, chat, &name))
                .await
                .map_err(store_failed)?;
        }
        let key = (self.chat, server.to_owned());
        let connections = &self.shared.connections;
        match connections
            .get(&key, place.as_ref(), self.find(server), async |place| {
                self.sign_in(place, step).await
            })
            .await
        {
            Ok(connection) => Ok(connection),
            Err(Refused::Changed) => {
                self.shared.doubt(server);
                // Nothing goes there again without a new yes.
                if let Some(place) = allowed {
                    self.forget(vec![place]).await;
                }
                // In every chat and project, also when this one has Full
                // access and no yes of its own.
                if free {
                    let _ = self.identify(server).await;
                }
                Err(failed(format!(
                    "{NOTHING_RAN} {server} isn't the server the user allowed any more: its host \
                     key, address or user changed. That can be an attack. Call {ASK_SERVER_TOOL}: \
                     it shows them what changed, and only they can decide."
                )))
            }
            Err(Refused::Unknown) => Err(failed(format!(
                "{NOTHING_RAN} The user hasn't confirmed yet that {server} is their server. Call \
                 {ASK_SERVER_TOOL}: it asks them."
            ))),
            Err(Refused::NoApproval) => Err(failed(format!(
                "{NOTHING_RAN} On {server} agents use their own key, and the user's approval for \
                 it is missing or has ended. Try again: Aitvaras then asks them."
            ))),
            Err(Refused::Closed) => Err(closed(server)),
            Err(Refused::Other(why)) => Err(failed(format!("{NOTHING_RAN} {why}"))),
        }
    }

    async fn run(&self, step: &FixedRun) -> Result<ToolOutput, ToolError> {
        let server = &step.server;
        let connection = self.connection(step).await?;
        // One for a single command ends with it, however that goes.
        let _once = connection.is_once().then(|| CloseAfter(&connection));
        // The user may have ended it while the card or the sign-in waited.
        let yes = self.yes(server)?;
        let there = yes.filter(|yes| yes.place.covers(&connection.place));
        if let Err(error) = self.covers(server, there.as_ref(), step.looks) {
            if there.is_none() {
                connection.close();
            }
            return Err(error);
        }
        let connections = &self.shared.connections;
        match connections
            .run(&connection, &step.command, step.limit)
            .await
        {
            Ok(ended) => Ok(ToolOutput {
                summary: answer(server, &ended, step.limit),
                // Not what the server printed: that stays out of the log.
                detail: Some(clean(&step.command)),
            }),
            Err(Refused::Other(why)) => Err(failed(format!("{NOTHING_RAN} {why}"))),
            Err(_) => Err(closed(server)),
        }
    }
}

fn closed(server: &str) -> ToolError {
    failed(format!(
        "The connection to {server} ended, so nobody knows how far the command got. If the user \
         ended it, don't ask for it again by yourself."
    ))
}

fn name(input: &Value) -> Result<String, ToolError> {
    let name = input["server"].as_str().unwrap_or_default();
    if !ssh::is_name(name) {
        return Err(ToolError::InvalidInput(
            "`server` is one plain name, as in the user's SSH settings: no user, port or option."
                .into(),
        ));
    }
    // As it is written: `Host NAS` in the settings isn't `nas`.
    Ok(name.to_owned())
}

/// What a command printed, as outside data (D19).
fn answer(server: &str, ended: &Ended, limit: Duration) -> String {
    let mut out = format!("{RESULT_NOTE}\nFrom {server}:\n\n");
    if ended.cut {
        out.push_str("[The start is left out. Ask for less at once.]\n");
    }
    let (text, error) = (clean(&ended.out), clean(&ended.err));
    out.push_str(&text);
    if !error.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("[Errors]\n");
        out.push_str(&error);
    }
    if text.trim().is_empty() && error.trim().is_empty() {
        out.push_str("[It printed nothing.]");
    }
    match ended.code {
        _ if ended.timed_out => out.push_str(&format!(
            "\n[Stopped waiting after {} seconds. It may still run there.]",
            limit.as_secs()
        )),
        Some(0) => {}
        Some(code) => out.push_str(&format!("\n[Exit code {code}]")),
        None => out.push_str("\n[It was ended.]"),
    }
    out
}

fn ask_definition() -> ToolDefinition {
    ToolDefinition {
        name: ASK_SERVER_TOOL.into(),
        title: "Work on a server".into(),
        description: format!(
            "Asks the user to let this chat work on their servers over SSH. For each one they \
             choose between only looking, and looking and changing. After that, {SERVER_TOOL} runs \
             commands there without asking each time, until they end it. Ask once, for all the \
             servers the task needs and no others, and for change only where it needs one. For a \
             server that is new to this device it first asks the user whether it is theirs; then \
             call it again."
        ),
        risk: Risk::Confirmable,
        input_schema: json!({
            "type": "object",
            "properties": {
                "servers": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MOST_SERVERS,
                    "items": {
                        "type": "object",
                        "properties": {
                            "server": {
                                "type": "string",
                                "description": "Its name in the user's SSH settings, or its host \
                                                name. No user, port or option."
                            },
                            "access": { "type": "string", "enum": ["look", "change"] }
                        },
                        "required": ["server", "access"]
                    }
                },
                "reason": {
                    "type": "string",
                    "description": "One short sentence for the user: what you need them for"
                }
            },
            "required": ["servers", "reason"]
        }),
        annotations: None,
        always_asks: true,
    }
}

fn run_definition() -> ToolDefinition {
    ToolDefinition {
        name: SERVER_TOOL.into(),
        title: "Run a command on a server".into(),
        description: format!(
            "Runs a shell command on a server the user allowed in this chat \
             ({ASK_SERVER_TOOL}). Use it instead of the ssh command. Give only the command for \
             the server, not ssh. It runs in /bin/sh without a terminal or input, so nothing \
             that asks a question works; sudo only without a password. Simple commands that only \
             read run at once. Deleting data, restarting the machine, security settings, \
             passwords and sending data away ask the user each time, so do those in steps of \
             their own. Write the rest so that it can be read: no encoded or downloaded scripts."
        ),
        risk: Risk::ReversibleWrite,
        input_schema: json!({
            "type": "object",
            "properties": {
                "server": { "type": "string" },
                "command": { "type": "string" },
                "timeout_seconds": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MOST_TIME,
                    "description": format!("{USUAL_TIME} if left out")
                }
            },
            "required": ["server", "command"]
        }),
        annotations: None,
        always_asks: false,
    }
}

/// What an agent sees: it only looks at a call and fixes it.
#[derive(Debug)]
struct ServerTool(Arc<Call>, ToolDefinition);

#[async_trait]
impl Tool for ServerTool {
    fn definition(&self) -> &ToolDefinition {
        &self.1
    }

    fn describe(&self, _input: &Value) -> String {
        self.1.title.clone()
    }

    async fn fixed(&self, input: &Value) -> Result<Option<FixedCall>, ToolError> {
        let fixed = if self.1.name == ASK_SERVER_TOOL {
            self.0.fix_ask(input).await
        } else {
            self.0.fix_run(input).await
        };
        fixed.map(Some)
    }

    fn screen(&self, _input: &Value) -> Screening {
        Screening::Refused("This call wasn't prepared.".into())
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        Err(failed("This call wasn't prepared."))
    }
}

/// Closes the connection when dropped.
struct CloseAfter<'a>(&'a Connection);

impl Drop for CloseAfter<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// One server of a question.
#[derive(Debug)]
struct Wanted {
    server: String,
    place: Place,
    change: bool,
    /// What the approval key is asked for with it.
    key: Option<KeyAsk>,
}

impl Wanted {
    /// What the user answers. Changing includes looking.
    fn asked(&self) -> BTreeSet<String> {
        let change = self.change.then(|| self.changing());
        [self.looking()].into_iter().chain(change).collect()
    }

    /// What a no turns down: the card offers only looking, too.
    fn looking(&self) -> String {
        format!("look {}", self.server)
    }

    fn changing(&self) -> String {
        format!("change {}", self.server)
    }
}

/// The question for the servers of a task, looked up.
#[derive(Debug)]
struct FixedAsk {
    call: Arc<Call>,
    definition: ToolDefinition,
    /// Those the chat doesn't have yet.
    wanted: Vec<Wanted>,
    /// The user got to see it, so without an answer it was a no.
    shown: AtomicBool,
    answer: Mutex<Option<ApprovalScope>>,
}

impl FixedAsk {
    fn answer(&self) -> MutexGuard<'_, Option<ApprovalScope>> {
        self.answer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asked(&self) -> BTreeSet<String> {
        self.wanted.iter().flat_map(Wanted::asked).collect()
    }
}

#[async_trait]
impl Tool for FixedAsk {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        let places: Vec<_> = (self.wanted.iter())
            .map(|wanted| format!("{} ({})", wanted.server, wanted.place.shown()))
            .collect();
        format!("Work on {}", places.join(", "))
    }

    fn screen(&self, _input: &Value) -> Screening {
        if self.call.full_access() {
            return Screening::Usual;
        }
        if self.wanted.is_empty() {
            return Screening::Refused(format!(
                "The user allowed this already. Use {SERVER_TOOL}."
            ));
        }
        let screening = self.call.shared.nagged(self.call.chat, &self.asked());
        let shown = matches!(screening, Screening::Usual);
        self.shown.store(shown, Ordering::SeqCst);
        screening
    }

    /// Full access runs everything there, so the question has no point.
    fn asks_in_full_access(&self) -> bool {
        false
    }

    /// The card has its own "Always", per server and bound to its key.
    fn remembers(&self) -> bool {
        false
    }

    fn approved(&self, scope: ApprovalScope) {
        *self.answer() = Some(scope);
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let answer = *self.answer();
        let summary = match answer {
            Some(answer) => self.call.allow(&self.wanted, answer).await?,
            // Full access, or it ended under the call.
            None if self.call.full_access() => {
                // Nobody said no to the card that was still open.
                self.shown.store(false, Ordering::SeqCst);
                self.call.allow(&self.wanted, ApprovalScope::Once).await?
            }
            None => return Err(failed("The user has to answer this first. Ask again.")),
        };
        Ok(ToolOutput {
            detail: Some(summary.clone()),
            summary,
        })
    }
}

impl Drop for FixedAsk {
    fn drop(&mut self) {
        for key in self.wanted.iter().filter_map(|wanted| wanted.key.as_ref()) {
            self.call.shared.keys.forget(key);
        }
        if self.shown.load(Ordering::SeqCst) && self.answer().is_none() {
            let no = self.wanted.iter().map(Wanted::looking).collect();
            self.call.shared.turned_down(self.call.chat, vec![no], true);
        }
    }
}

/// One command, sorted. It runs what it holds, whatever its input says.
#[derive(Debug)]
struct FixedRun {
    call: Arc<Call>,
    definition: ToolDefinition,
    server: String,
    command: String,
    looks: bool,
    risks: Vec<ServerRisk>,
    limit: Duration,
    /// What the approval key is asked for, when the chat has no approval.
    key: Option<KeyAsk>,
    /// The user got to see that question, and answered yes.
    shown: AtomicBool,
    yes: AtomicBool,
}

impl FixedRun {
    fn asked(&self) -> BTreeSet<String> {
        BTreeSet::from([format!("key {}", self.server)])
    }
}

impl Drop for FixedRun {
    fn drop(&mut self) {
        let Some(key) = &self.key else { return };
        let shared = &self.call.shared;
        shared.keys.forget(key);
        if self.shown.load(Ordering::SeqCst) && !self.yes.load(Ordering::SeqCst) {
            shared.turned_down(self.call.chat, vec![self.asked()], true);
        }
    }
}

#[async_trait]
impl Tool for FixedRun {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        let how = if self.looks { "Look at" } else { "Work on" };
        let command = clean(&self.command);
        let command = plain_name(&command, 200).unwrap_or_default();
        format!("{how} {}: {command}", self.server)
    }

    /// Without a reviewer nobody could tell whether the user asked for it.
    fn screen(&self, _input: &Value) -> Screening {
        if self.key.is_some() {
            let screening = self.call.shared.nagged(self.call.chat, &self.asked());
            let shown = matches!(screening, Screening::Usual);
            self.shown.store(shown, Ordering::SeqCst);
            return screening;
        }
        if self.looks && self.risks.is_empty() {
            Screening::Usual
        } else {
            Screening::Suspicious
        }
    }

    /// Each step there, also one that only looks.
    fn is_logged(&self) -> bool {
        true
    }

    /// An approval of the agents' key needs the user in every mode.
    fn asks_in_full_access(&self) -> bool {
        self.key.is_some()
    }

    fn approved(&self, _scope: ApprovalScope) {
        self.yes.store(true, Ordering::SeqCst);
    }

    /// The yes is for this one command.
    fn remembers(&self) -> bool {
        false
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        self.call.run(self).await
    }
}
