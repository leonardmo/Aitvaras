//! The user's servers for agents, after one yes per server and chat (D39,
//! `docs/features/areas.md`).
//!
//! Two tools behind the gateway:
//! - `aitvaras_ask_server` asks the user for one: only look, or look and
//!   change.
//! - `aitvaras_server` runs a command there.
//!
//! Aitvaras holds the area, never the agent's word: it runs the user's own `ssh`
//! itself (`ssh.rs`), through a connection that knows only the server of the
//! yes (`connection.rs`), and sorts every command by fixed rules
//! ([`aitvaras_commands::on_server`]).

mod card;
mod config;
mod connection;
mod ssh;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aitvaras_commands::{ServerRisk, on_server};
use aitvaras_model::{
    ASK_SERVER_TOOL, ApprovalScope, ChatId, FixedCall, RESULT_NOTE, Risk, SERVER_TOOL, Screening,
    Tool, ToolDefinition, ToolError, ToolOutput, plain_name,
};
use aitvaras_policy::Engine;
use aitvaras_store::servers::Area;
use aitvaras_store::{Store, StoreError, chats, restricted, servers, worktrees};
use aitvaras_tools::{AitvarasTool, CallState, LaunchContext};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::github::{clean, hides};
pub use card::{ServerCard, server_card};
use config::Roots;
use connection::{Connection, Connections, Ended, Refused};
pub use ssh::{Place, Ssh};

const MOST_COMMAND: usize = 16 * 1024;
const USUAL_TIME: u64 = 120;
const MOST_TIME: u64 = 600;
/// Why a change in such a chat always asks: the reviewer would take that
/// task for the user's words.
const BRIEF: &str = "An agent wrote this chat's task, not you";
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
}

/// The tools, for [`aitvaras_tools::Gateway::add_tool`].
#[derive(Clone)]
pub struct ServerTools(Arc<Shared>);

impl std::fmt::Debug for ServerTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServerTools")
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
        }))
    }

    /// Another `ssh`, for tests.
    pub fn with_ssh(self, ssh: Ssh) -> Self {
        self.0.connections.set_ssh(ssh);
        self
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
        let name = server.to_owned();
        let ended = self
            .0
            .store
            .write(move |ctx| servers::end(ctx, chat, &name))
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
            .read(|conn| servers::get(conn, self.chat, server))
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
        self.shared.connections.ssh().find(server, &roots).await
    }

    /// The card's facts, looked up.
    async fn fix_ask(self: &Arc<Self>, input: &Value) -> Result<FixedCall, ToolError> {
        let server = name(input)?;
        let change = match input["access"].as_str() {
            Some("look") => false,
            Some("change") => true,
            _ => {
                return Err(ToolError::InvalidInput(
                    "`access` is look or change.".into(),
                ));
            }
        };
        let place = self.find(&server).await.map_err(failed)?.place;
        let now = self
            .yes(&server)?
            .filter(|yes| yes.place.still(&place).is_some());
        let input = json!({
            "server": server,
            "access": if change { "change" } else { "look" },
            "place": place.shown(),
            "keys": place.fingerprints(),
            "may_look": now.is_some(),
            "reason": input["reason"].as_str().and_then(|text| plain_name(text, 300)),
        });
        Ok(FixedCall {
            tool: Arc::new(FixedAsk {
                call: Arc::clone(self),
                definition: ask_definition(),
                server,
                place,
                already: now.is_some_and(|now| now.changes || !change),
                wide: AtomicBool::new(false),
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
        let sorted = on_server(&command);
        let yes = self.yes(&server)?;
        self.covers(&server, yes.as_ref(), sorted.looks)?;
        let by_user = self
            .shared
            .store
            .read(|conn| chats::get(conn, self.chat))
            .map_err(store_failed)?
            .is_some_and(|chat| chat.user_started);
        let brief = (!sorted.looks && !by_user).then_some(BRIEF);
        let mut definition = run_definition();
        definition.risk = match (sorted.risks.is_empty(), sorted.looks) {
            (false, _) => Risk::Confirmable,
            (true, true) => Risk::Read,
            (true, false) => Risk::ReversibleWrite,
        };
        definition.always_asks = !sorted.risks.is_empty() || brief.is_some();
        let does: Vec<_> = sorted.risks.iter().map(|risk| risk.words()).collect();
        let input = json!({
            "server": server,
            "command": command,
            "timeout_seconds": seconds,
            "place": yes.map(|yes| yes.place.shown()),
            "looks": sorted.looks,
            "does": does,
            "asks_because": brief,
        });
        Ok(FixedCall {
            tool: Arc::new(FixedRun {
                call: Arc::clone(self),
                definition,
                server,
                command,
                looks: sorted.looks,
                risks: sorted.risks,
                limit: Duration::from_secs(seconds),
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

    /// The user's yes, or Full access. The error is for the agent.
    async fn allow(&self, server: &str, place: &Place, wide: bool) -> Result<String, ToolError> {
        // Nobody read a card, so nothing stays allowed after it.
        if self.full_access() {
            return Ok(format!(
                "Allowed while the chat has Full access. Use {SERVER_TOOL}."
            ));
        }
        let (chat, area) = (
            self.chat,
            Area {
                server: server.to_owned(),
                place: serde_json::to_string(place).map_err(|error| failed(error.to_string()))?,
                changes: wide,
            },
        );
        let changes = self
            .shared
            .store
            .write(move |ctx| {
                servers::allow(ctx, chat, &area)?;
                Ok(servers::get(ctx.conn(), chat, &area.server)?.is_some_and(|area| area.changes))
            })
            .await
            .map_err(|_| failed("This chat can't get a server any more."))?;
        Ok(if changes {
            format!(
                "The user lets this chat look at {server} and change it, until they end it. Use \
                 {SERVER_TOOL}. Deleting, restarting and a few other things still ask them."
            )
        } else {
            format!(
                "The user lets this chat only look at {server}, until they end it. Use \
                 {SERVER_TOOL} with commands that only read."
            )
        })
    }

    async fn connection(&self, server: &str) -> Result<Arc<Connection>, ToolError> {
        let free = self.full_access();
        let yes = self.yes(server)?;
        let place = yes.filter(|_| !free).map(|yes| yes.place);
        if !free && place.is_none() {
            self.covers(server, None, false)?;
        }
        let key = (self.chat, server.to_owned());
        let connections = &self.shared.connections;
        match connections
            .get(&key, place.as_ref(), self.find(server))
            .await
        {
            Ok(connection) => Ok(connection),
            Err(Refused::Changed) if free => Err(failed(format!(
                "{NOTHING_RAN} {server} showed another host key than the one this device knows. \
                 That can be an attack. Tell the user: only they can check and change it."
            ))),
            Err(Refused::Changed) => {
                let (chat, name) = key;
                // Nothing goes there again without a new yes.
                let _ = self
                    .shared
                    .store
                    .write(move |ctx| servers::end(ctx, chat, &name))
                    .await;
                Err(failed(format!(
                    "{NOTHING_RAN} {server} isn't the server the user allowed any more: its host \
                     key, address or user changed. That can be an attack. Tell the user: only \
                     they can check it, and then allow it again."
                )))
            }
            Err(Refused::Closed) => Err(closed(server)),
            Err(Refused::Other(why)) => Err(failed(format!("{NOTHING_RAN} {why}"))),
        }
    }

    async fn run(&self, step: &FixedRun) -> Result<ToolOutput, ToolError> {
        let server = &step.server;
        let connection = self.connection(server).await?;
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
            "Asks the user to let this chat work on one of their servers over SSH. They choose \
             between only looking, and looking and changing. After that, {SERVER_TOOL} runs \
             commands there without asking each time, until they end it. Ask once, when the task \
             needs it, and for change only if it needs one."
        ),
        risk: Risk::Confirmable,
        input_schema: json!({
            "type": "object",
            "properties": {
                "server": {
                    "type": "string",
                    "description": "Its name in the user's SSH settings, or its host name. No \
                                    user, port or option."
                },
                "access": { "type": "string", "enum": ["look", "change"] },
                "reason": {
                    "type": "string",
                    "description": "One short sentence for the user: what you need it for"
                }
            },
            "required": ["server", "access", "reason"]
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
             read run at once. Deleting, restarting, security settings, passwords and sending \
             data away ask the user each time, so do those in steps of their own."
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

/// The question for one server, looked up.
#[derive(Debug)]
struct FixedAsk {
    call: Arc<Call>,
    definition: ToolDefinition,
    server: String,
    place: Place,
    /// The chat has what it asks for.
    already: bool,
    /// The user chose the wider yes.
    wide: AtomicBool,
}

#[async_trait]
impl Tool for FixedAsk {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        format!("Work on {} ({})", self.server, self.place.shown())
    }

    fn screen(&self, _input: &Value) -> Screening {
        if self.already && !self.call.full_access() {
            return Screening::Refused(format!(
                "The user allowed this already. Use {SERVER_TOOL}."
            ));
        }
        Screening::Usual
    }

    /// Full access runs everything there, so the question has no point.
    fn asks_in_full_access(&self) -> bool {
        false
    }

    fn approved(&self, scope: ApprovalScope) {
        self.wide
            .store(scope == ApprovalScope::Wide, Ordering::SeqCst);
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let wide = self.wide.load(Ordering::SeqCst);
        let summary = self.call.allow(&self.server, &self.place, wide).await?;
        let kind = if wide { "look and change" } else { "only look" };
        Ok(ToolOutput {
            summary,
            detail: Some(format!("{}: {kind}", self.place.shown())),
        })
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

    fn asks_in_full_access(&self) -> bool {
        false
    }

    /// The yes is for this one command.
    fn remembers(&self) -> bool {
        false
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        self.call.run(self).await
    }
}
