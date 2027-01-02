//! An agent's tool request as a policy call (D14).
//!
//! The CLI asks before it runs a tool its permission policy doesn't allow
//! on its own. Aitvaras turns that request into a `confirmable` call whose
//! "run" is the answer Allow to the CLI: the policy shows the card, applies
//! grants and writes the activity entry, exactly as for its own tools.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aitvaras_agents::launch::{GATEWAY_SERVER, RUN_OUTSIDE_TOOL};
use aitvaras_agents::{Agent, AgentKind, Answer, RequestId};
use aitvaras_commands::Place;
use aitvaras_model::{
    AllowedCommand, CommandWarning, InvocationId, Risk, Tool, ToolDefinition, ToolError,
    ToolOutput, is_configuration_proposal_call, is_memory_call,
};
use aitvaras_policy::{Engine, StopReason};
use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Notify;

/// The agent's name in tool names and provenance (`claude.Bash`).
pub fn agent_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Pi => "pi",
    }
}

/// The agent as the user sees it.
pub fn agent_title(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "Claude Code",
        AgentKind::Codex => "Codex",
        AgentKind::Pi => "Pi",
    }
}

/// "Claude Code (Work)": how chats, lists and handovers call a backend.
pub fn backend_title(
    conn: &rusqlite::Connection,
    backend: &Backend,
) -> Result<String, aitvaras_store::StoreError> {
    let title = agent_title(backend.kind);
    let name = aitvaras_store::accounts::get(conn, &backend.name())?
        .map(|account| account.name)
        .unwrap_or_default();
    Ok(if name.is_empty() {
        title.to_owned()
    } else {
        format!("{title} ({name})")
    })
}

/// What a chat runs on: an agent CLI and which of its accounts on this
/// device (#344). Its name is what chats store.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Backend {
    pub kind: AgentKind,
    /// The account's own part of the name; `None` for the CLI's first
    /// account, in Aitvaras's default home.
    account: Option<String>,
}

impl Backend {
    /// `None` for a name this version doesn't know.
    pub fn parse(name: &str) -> Option<Self> {
        let (kind, account) = aitvaras_store::accounts::split(name)?;
        let kind = *AgentKind::ALL
            .iter()
            .find(|known| agent_name(**known) == kind)?;
        Some(Backend {
            kind,
            account: account.map(str::to_owned),
        })
    }

    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }

    pub fn name(&self) -> String {
        match &self.account {
            Some(account) => format!("{}@{account}", agent_name(self.kind)),
            None => agent_name(self.kind).to_owned(),
        }
    }
}

impl From<AgentKind> for Backend {
    fn from(kind: AgentKind) -> Self {
        Backend {
            kind,
            account: None,
        }
    }
}

/// The definition of an agent's tool. CLIs don't expose their tools'
/// definitions, so the definition (and with it an "Always allow in this
/// project" grant) is the agent plus the tool's name.
pub(crate) fn definition(kind: AgentKind, tool: &str) -> ToolDefinition {
    ToolDefinition {
        name: format!("{}.{tool}", agent_name(kind)),
        title: format!("{tool} ({})", agent_title(kind)),
        description: format!("{tool}, run by {}", agent_title(kind)),
        risk: Risk::Confirmable,
        input_schema: Value::Object(Default::default()),
        annotations: None,
        always_asks: runs_outside(tool),
    }
}

/// Whether `tool` is one of the agent's native file edits.
pub(crate) fn is_edit(kind: AgentKind, tool: &str) -> bool {
    matches!(
        (kind, tool),
        (
            AgentKind::Claude,
            "Write" | "Edit" | "MultiEdit" | "NotebookEdit"
        ) | (AgentKind::Codex, "edit")
            | (AgentKind::Pi, "write" | "edit")
    )
}

/// Whether every file a native edit names is a path [`edited_paths`]
/// reads: Claude Code's one path, and each of Codex's changes.
fn edit_paths_readable(kind: AgentKind, tool: &str, input: &Value) -> bool {
    match (kind, tool) {
        (AgentKind::Claude, "NotebookEdit") => input["notebook_path"].is_string(),
        (AgentKind::Claude, _) => input["file_path"].is_string(),
        (AgentKind::Codex, _) => input["changes"]
            .as_array()
            .is_some_and(|changes| changes.iter().all(|change| change["path"].is_string())),
        (AgentKind::Pi, _) => input["path"].is_string(),
    }
}

/// Paths reported by native edit tools. Command output and MCP rows
/// don't describe native edits.
pub(crate) fn edited_paths<'a>(kind: AgentKind, tool: &str, input: &'a Value) -> Vec<&'a str> {
    match (kind, tool) {
        (AgentKind::Claude, "Write" | "Edit" | "MultiEdit") => {
            input["file_path"].as_str().into_iter().collect()
        }
        (AgentKind::Claude, "NotebookEdit") => {
            input["notebook_path"].as_str().into_iter().collect()
        }
        (AgentKind::Codex, "edit") => input["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|change| change["path"].as_str())
            .collect(),
        (AgentKind::Pi, "write" | "edit") => input["path"].as_str().into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Whether `tool` is the gateway's `run_outside_sandbox`.
pub(crate) fn runs_outside(tool: &str) -> bool {
    tool.strip_prefix("mcp__")
        .and_then(|tool| tool.split_once("__"))
        == Some((GATEWAY_SERVER, RUN_OUTSIDE_TOOL))
}

/// Whether a tool runs a shell command, and so can have warnings (D30).
pub(crate) fn is_command(kind: AgentKind, tool: &str) -> bool {
    matches!(
        (kind, tool),
        (AgentKind::Claude, "Bash" | "Monitor")
            | (AgentKind::Codex, "shell")
            | (AgentKind::Pi, "bash")
    ) || runs_outside(tool)
}

/// Whether `tool`, as an agent or the policy names it, runs a command (D30).
pub fn runs_command(tool: &str) -> bool {
    use aitvaras_tools::{network, outside, ports};
    let ours = tool.strip_prefix("mcp__").and_then(|t| t.split_once("__"));
    if let Some((server, name)) = ours {
        return server == GATEWAY_SERVER
            && [
                RUN_OUTSIDE_TOOL,
                network::RUN_WITH_HOSTS,
                aitvaras_model::RUN_WITH_PORTS_TOOL,
                aitvaras_model::SERVER_TOOL,
            ]
            .contains(&name);
    }
    [
        outside::POLICY_NAME,
        ports::POLICY_NAME,
        aitvaras_model::SERVER_TOOL,
    ]
    .contains(&tool)
        || !network::hosts_in(tool).is_empty()
        || aitvaras_model::AllowedCommand::from_tool(tool).is_some()
        || AgentKind::ALL.iter().any(|kind| {
            let named = tool.strip_prefix(agent_name(*kind));
            let own = named.and_then(|rest| rest.strip_prefix('.'));
            is_command(*kind, own.unwrap_or(tool))
        })
}

/// The folder a call names for itself. Pi's tools have no such input: Pi
/// drops the key and works in the chat's folder, so a model that adds one
/// must not be believed.
fn command_folder(kind: AgentKind, input: &Value) -> Option<PathBuf> {
    match kind {
        AgentKind::Claude | AgentKind::Codex => input["cwd"].as_str().map(PathBuf::from),
        AgentKind::Pi => None,
    }
}

/// Whether Pi takes `path` as it is written. It expands `~` and reads
/// `file:` addresses, with their `%2e`, so only a path that can be neither
/// is judged by its text.
fn is_plain_path(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or_default();
    path.starts_with('/') || (!first.starts_with('~') && !first.contains(':'))
}

/// The warnings for an agent's tool call (D30) in a chat that works in
/// `folder`. `moved`: whether its shell may be in another folder by now.
pub(crate) fn command_warnings(
    kind: AgentKind,
    tool: &str,
    input: &Value,
    folder: Option<&Path>,
    moved: Moved,
) -> Vec<CommandWarning> {
    if !is_command(kind, tool) {
        return Vec::new();
    }
    let cwd = command_folder(kind, input);
    let mut place = Place {
        // Outside the sandbox, every command gets a new shell.
        moved: moved.seen && cwd.is_none() && !runs_outside(tool),
        cwd,
        ..folder.map(Place::new).unwrap_or_default()
    };
    let found = |place: &Place| match &input["command"] {
        Value::String(command) => aitvaras_commands::warnings(command, place),
        Value::Array(args) => {
            let args: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
            aitvaras_commands::warnings_for_args(&args, place)
        }
        _ => Vec::new(),
    };
    let mut warnings = found(&place);
    // [`judge`] goes by where the shell may be. What asks there because it
    // is unclear says so, also when it would be a read in the project.
    if moved.maybe && !place.moved && place.cwd.is_none() && !runs_outside(tool) {
        place.moved = true;
        if !warnings.contains(&CommandWarning::Unclear)
            && found(&place).contains(&CommandWarning::Unclear)
        {
            warnings.push(CommandWarning::Unclear);
            warnings.sort();
        }
    }
    warnings
}

/// What one request of the agent is, for the policy (D14, D33).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Judged {
    /// A command that only reads ([`aitvaras_commands::is_read`]): runs in
    /// every mode without a card.
    Read,
    /// A native edit whose files all lie in the chat's folder: the sandbox
    /// contains it, so in Auto it runs without the reviewer, as an edit by
    /// Aitvaras's own tools does.
    InFolder,
    /// Claude Code's web search, or a page at an ordinary public address
    /// ([`aitvaras_tools::address::is_ordinary`]): in Auto it runs without the reviewer.
    /// Ask still asks, as it leaves the device.
    Web,
    /// Any other command, a native edit outside the folder, or a page at
    /// any other address: in Auto the reviewer judges it.
    Change,
    /// What the reviewer doesn't judge yet (other native and MCP tools,
    /// Codex's permission requests), and a change where no reviewer can
    /// judge it: asks in Ask and Auto, and a project grant covers it, as
    /// before the reviewer existed.
    Asks,
    /// Asks each time, and no grant covers it: a command on Pi that nobody
    /// allowed, and every call of a turn that still runs outside the
    /// sandbox after Full access ended (D14).
    AsksOnce,
    /// Leaving the sandbox, D30's fixed list, and input that isn't
    /// understood: always asks, and no grant covers it (D30). Its open card
    /// also stays when the user picks Full access.
    Critical,
    /// What a review may do: the sandbox keeps the project read-only, so it
    /// runs in every mode.
    Contained,
}

/// Why a review can't do something, for its agent.
pub(crate) const REVIEW_REFUSED: &str = "A review only reads, and nobody answers during it. Go on \
without this: build and test in a copy in your temp folder, and say in your answer what you \
couldn't check.";

/// Whether a review may run the call (chat.md, "Review with fresh eyes"): what
/// only reads, and a command without a warning (D30). Everything that would
/// ask or edit is refused.
pub(crate) fn review_may(judged: Judged, command: bool, warnings: &[CommandWarning]) -> bool {
    match judged {
        Judged::Read => true,
        Judged::Change | Judged::AsksOnce => command && warnings.is_empty(),
        _ => false,
    }
}

impl Judged {
    /// The risk level the policy decides by.
    pub(crate) fn risk(self) -> Risk {
        match self {
            Judged::Read | Judged::Contained => Risk::Read,
            Judged::InFolder | Judged::Web | Judged::Change => Risk::ReversibleWrite,
            Judged::Asks | Judged::AsksOnce | Judged::Critical => Risk::Confirmable,
        }
    }

    /// The same call where no reviewer can judge it: Auto falls back to
    /// D30's rules. A command with a warning asks, one without runs; any
    /// other change asks, as before the reviewer existed.
    pub(crate) fn without_reviewer(self, command: bool, warnings: &[CommandWarning]) -> Judged {
        match self {
            Judged::Change if !command || !warnings.is_empty() => Judged::Asks,
            other => other,
        }
    }

    /// The same call of a turn that runs outside the sandbox without Full
    /// access: what Ask and Auto let run counts on the sandbox.
    pub(crate) fn outside_the_sandbox(self) -> Judged {
        match self {
            Judged::Critical => Judged::Critical,
            _ => Judged::AsksOnce,
        }
    }
}

/// What one request of the agent is ([`Judged`]). Judged here, before the
/// policy, because the policy decides by risk level alone, never by input
/// text (#104).
pub(crate) fn judge(
    kind: AgentKind,
    tool: &str,
    input: &Value,
    folder: Option<&Path>,
    moved: bool,
) -> Judged {
    if runs_outside(tool) {
        return Judged::Critical;
    }
    if is_command(kind, tool) {
        let cwd = command_folder(kind, input);
        let place = Place {
            moved: moved && cwd.is_none(),
            cwd,
            ..folder.map(Place::new).unwrap_or_default()
        };
        let (read, fixed) = match &input["command"] {
            Value::String(command) => (
                aitvaras_commands::is_read(command, &place),
                aitvaras_commands::always_asks(command, &place),
            ),
            Value::Array(args) => {
                match args.iter().map(Value::as_str).collect::<Option<Vec<_>>>() {
                    Some(args) => (
                        aitvaras_commands::is_read_args(&args, &place),
                        aitvaras_commands::always_asks_args(&args, &place),
                    ),
                    None => return Judged::Critical,
                }
            }
            _ => return Judged::Critical,
        };
        return if read {
            Judged::Read
        } else if fixed {
            Judged::Critical
        } else if kind == AgentKind::Pi {
            // Pi has no reviewer, and D30's warnings miss what nobody
            // listed. "Always allow" for its shell would cover every
            // command, so each is allowed once, unless the user's list
            // covers exactly it ([`listed_commands`]).
            Judged::AsksOnce
        } else {
            Judged::Change
        };
    }
    if !is_edit(kind, tool) {
        return match (kind, tool) {
            // The query goes to the agent's own provider, which has the
            // whole chat already.
            (AgentKind::Claude, "WebSearch") => Judged::Web,
            (AgentKind::Claude, "WebFetch") => match input["url"].as_str() {
                Some(url) if aitvaras_tools::address::is_ordinary(url) => Judged::Web,
                Some(_) => Judged::Change,
                None => Judged::Critical,
            },
            (AgentKind::Pi, "read") => Judged::Read,
            // Another shell, whose commands nothing here reads.
            (AgentKind::Pi, "powershell") => Judged::Critical,
            _ => Judged::Asks,
        };
    }
    // Every file the edit names must be readable: one that isn't could be
    // anywhere, so the edit is critical, never judged by the others.
    if !edit_paths_readable(kind, tool, input) {
        return Judged::Critical;
    }
    let mut paths = edited_paths(kind, tool, input);
    // Where Codex renames a file to (`kind.move_path`): it must be inside too.
    if (kind, tool) == (AgentKind::Codex, "edit") {
        for change in input["changes"].as_array().into_iter().flatten() {
            for target in [
                &change["move_path"],
                &change["movePath"],
                &change["kind"]["move_path"],
                &change["kind"]["movePath"],
            ] {
                if let Some(target) = target.as_str() {
                    paths.push(target);
                } else if !target.is_null() {
                    return Judged::Critical;
                }
            }
        }
    }
    // Claude Code resolves a relative path against its shell's folder,
    // which isn't known once the shell moved.
    let named = command_folder(kind, input);
    let base = match &named {
        Some(cwd) => Some(cwd.as_path()),
        None if moved => None,
        None => folder,
    };
    let inside = |path: &&str| {
        if kind == AgentKind::Pi && !is_plain_path(path) {
            return false;
        }
        let path = Path::new(path);
        let Some(folder) = folder else {
            return false;
        };
        let full = if path.is_absolute() {
            path.to_path_buf()
        } else if let Some(base) = base {
            base.join(path)
        } else {
            return false;
        };
        // No `..` anywhere: what it leads to isn't judged by text.
        !full
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
            && full.starts_with(folder)
    };
    if !paths.is_empty() && paths.iter().all(inside) {
        Judged::InFolder
    } else {
        Judged::Change
    }
}

/// The exact commands that would have to be on the project's list for this
/// call ([`aitvaras_commands::needs_allowed`]). Empty where the list doesn't
/// count: only for Pi, which has no reviewer. Pi runs each command in a new
/// shell in `folder`, the chat's.
pub(crate) fn listed_commands(
    kind: AgentKind,
    tool: &str,
    input: &Value,
    folder: Option<&Path>,
) -> Vec<String> {
    match (kind, tool, &input["command"], folder) {
        (AgentKind::Pi, "bash", Value::String(command), Some(folder)) => {
            aitvaras_commands::needs_allowed(command, &Place::new(folder)).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// Whether the agent's shell is in the project's folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Moved {
    /// It went elsewhere, as far as the warnings can tell (D30).
    pub(crate) seen: bool,
    /// It isn't certainly there, so git's repository and relative paths
    /// aren't known ([`judge`]). Kept apart from `seen`: a warning about
    /// `../x` shouldn't go away because a command was hard to follow.
    pub(crate) maybe: bool,
}

/// Where the agent's shell is after this call; `None` if the call doesn't
/// move it. Claude Code's Bash keeps its folder from call to call; Codex says
/// where each command runs.
pub(crate) fn moves_shell(
    kind: AgentKind,
    tool: &str,
    input: &Value,
    folder: Option<&Path>,
    before: Moved,
) -> Option<Moved> {
    if (kind, tool) != (AgentKind::Claude, "Bash") {
        return None;
    }
    let mut place = Place::new(folder?);
    let command = input["command"].as_str()?;
    place.moved = before.seen;
    let seen = !aitvaras_commands::ends_in_project(command, &place);
    place.moved = before.maybe;
    let maybe = !aitvaras_commands::certainly_in_project(command, &place)
        // In the background, where it may go when its time is up, a `cd` back
        // moves only a copy.
        || (before.maybe
            && ["run_in_background", "timeout"]
                .iter()
                .any(|key| input[key] != Value::Null));
    Some(Moved { seen, maybe })
}

/// One line for the card and the activity entry: the command or path when
/// the input has one, otherwise the input itself, shortened.
pub fn summarize(tool: &str, input: &Value) -> String {
    if is_memory_call(tool, input) || is_configuration_proposal_call(tool, input) {
        return tool.to_owned();
    }
    const MAX: usize = 200;
    let key = ["command", "cmd", "file_path", "path", "url", "pattern"]
        .iter()
        .find_map(|key| match &input[*key] {
            Value::String(text) => Some(text.clone()),
            Value::Array(parts) => Some(
                parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        });
    let text = key.unwrap_or_else(|| match input {
        Value::Null => String::new(),
        other => other.to_string(),
    });
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = if text.chars().count() > MAX {
        let cut: String = text.chars().take(MAX - 1).collect();
        format!("{cut}…")
    } else {
        text
    };
    if text.is_empty() {
        tool.to_owned()
    } else {
        format!("{tool}: {text}")
    }
}

/// Stop and sending Allow compete for one claim. Cancel still wins if
/// the policy hasn't registered the invocation or created its card yet.
#[derive(Debug, Default)]
pub(crate) struct ApprovalGate {
    claimed: AtomicBool,
    /// The claim was Allow's: the policy let the call through.
    allowed: AtomicBool,
    cancelled: Notify,
}

/// Each gate is only itself.
impl PartialEq for ApprovalGate {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for ApprovalGate {}

impl ApprovalGate {
    fn claim(&self) -> bool {
        !self.claimed.swap(true, Ordering::AcqRel)
    }

    /// Claims it for Allow, unless a stop came first.
    fn allow(&self) -> bool {
        let first = self.claim();
        if first {
            self.allowed.store(true, Ordering::Release);
        }
        first
    }

    pub(crate) fn allowed(&self) -> bool {
        self.allowed.load(Ordering::Acquire)
    }

    pub(crate) fn cancel(&self) -> bool {
        if self.claim() {
            self.cancelled.notify_one();
            true
        } else {
            false
        }
    }

    pub(crate) async fn cancelled(&self) {
        self.cancelled.notified().await;
    }

    /// Runs the policy's call for the request until the gate is cancelled:
    /// then the call is dropped, and there is no result. An approval that
    /// comes after the cancel doesn't count any more, also while the call
    /// isn't dropped yet ([`Engine::watch_stop`]).
    pub(crate) async fn run<T>(
        self: &Arc<Self>,
        engine: &Engine,
        invocation: InvocationId,
        invoke: impl Future<Output = T>,
    ) -> Option<T> {
        // Claimed by the call itself, its card is already decided.
        let gate = Arc::clone(self);
        let watch = engine.watch_stop(
            invocation,
            Arc::new(move || {
                gate.claimed
                    .load(Ordering::Acquire)
                    .then_some(StopReason::Stopped)
            }),
        );
        let result = tokio::select! {
            biased;
            () = self.cancelled() => None,
            result = invoke => Some(result),
        };
        // Only now: the call is dropped, and the engine knows it is gone.
        drop(watch);
        result
    }
}

/// The call the policy runs for one request: running it answers Allow.
pub(crate) struct AgentApproval {
    definition: ToolDefinition,
    kind: AgentKind,
    agent: Arc<dyn Agent>,
    request: RequestId,
    summary: String,
    warnings: Vec<CommandWarning>,
    /// A command too long to judge at all (D30), which always asks.
    too_long: bool,
    /// What has to be on the project's list for this command to run.
    needs: Vec<ToolDefinition>,
    /// It gets a card in Full access too.
    asks_in_full_access: bool,
    gate: Arc<ApprovalGate>,
}

impl AgentApproval {
    pub(crate) fn new(
        kind: AgentKind,
        tool: &str,
        input: &Value,
        warnings: Vec<CommandWarning>,
        agent: Arc<dyn Agent>,
        request: RequestId,
        gate: Arc<ApprovalGate>,
    ) -> Self {
        AgentApproval {
            definition: definition(kind, tool),
            kind,
            agent,
            request,
            summary: summarize(tool, input),
            warnings,
            too_long: is_command(kind, tool) && is_too_long(&input["command"]),
            needs: Vec::new(),
            asks_in_full_access: runs_outside(tool),
            gate,
        }
    }
}

impl AgentApproval {
    /// The one call's risk level ([`judge`]); `confirmable` until set.
    /// A read and an edit in the folder get a definition of their own, so
    /// "Always allow in this project" given to an edit in the folder never
    /// covers one outside it (grants are per definition hash, which has no
    /// risk). Other changes keep the tool's definition: they asked before
    /// the reviewer existed, and the grants given to them still cover them.
    ///
    /// In Full access (`full`) only leaving the sandbox asks. Judged in
    /// another mode, a critical call keeps its card when the user picks Full
    /// access: that isn't an answer to it.
    pub(crate) fn judged(mut self, judged: Judged, full: bool) -> Self {
        let scope = match judged {
            Judged::Read => Some("reads only"),
            Judged::InFolder => Some("in the chat's folder"),
            Judged::Contained => Some("in a review, which can't change the project"),
            Judged::Web | Judged::Change | Judged::Asks | Judged::AsksOnce | Judged::Critical => {
                None
            }
        };
        if let Some(scope) = scope {
            self.definition.description = format!("{} ({scope})", self.definition.description);
        }
        self.definition.risk = judged.risk();
        // A critical call has a definition of its own that no grant covers:
        // a grant for the agent's shell must never let a force push run.
        if matches!(judged, Judged::Critical | Judged::AsksOnce) {
            self.definition.always_asks = true;
        }
        self.asks_in_full_access |= judged == Judged::Critical && !full;
        self
    }

    /// The same call where the project's list may cover it (#543): every
    /// entry in `needs` has to be on it. When only `offer` is missing, the
    /// call is that entry for the policy, so the card can offer it.
    pub(crate) fn on_the_list(mut self, list: Listed) -> Self {
        self.needs = list.needs.iter().map(AllowedCommand::definition).collect();
        if let Some(offer) = list.offer {
            self.definition = offer.definition();
        }
        self
    }
}

/// What a command needs on the project's list, and what its card can offer.
#[derive(Debug, Default)]
pub(crate) struct Listed {
    pub(crate) needs: Vec<AllowedCommand>,
    pub(crate) offer: Option<AllowedCommand>,
}

/// Whether a command is past what the fixed rules read.
fn is_too_long(command: &Value) -> bool {
    match command {
        Value::String(command) => aitvaras_commands::is_too_long(command),
        Value::Array(args) => args
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()
            .is_some_and(|args| aitvaras_commands::is_too_long_args(&args)),
        _ => false,
    }
}

impl fmt::Debug for AgentApproval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentApproval")
            .field("tool", &self.definition.name)
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl Tool for AgentApproval {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.summary.clone()
    }

    fn warnings(&self, _input: &Value) -> Vec<CommandWarning> {
        self.warnings.clone()
    }

    fn covered_by(&self) -> Vec<ToolDefinition> {
        self.needs.clone()
    }

    fn asks_in_full_access(&self) -> bool {
        self.asks_in_full_access
    }

    fn unreviewed(&self) -> Option<String> {
        self.too_long
            .then(|| aitvaras_model::TOO_LONG_TO_REVIEW.to_owned())
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        if !self.gate.allow() {
            return Err(ToolError::Failed("Approval was stopped.".into()));
        }
        self.agent
            .answer(
                &self.request,
                Answer::Allow {
                    updated_input: None,
                },
            )
            .await
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        Ok(ToolOutput {
            summary: format!("Allowed; {} runs it", agent_title(self.kind)),
            detail: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A stop that came first stays one: an answer after it allowed nothing.
    /// Attacks on a review: whatever would ask, leave the sandbox, edit or
    /// reach another program is refused, and nothing else runs than reads
    /// and commands without a warning.
    #[test]
    fn a_review_may_only_read_and_run_plain_commands() {
        let may = |kind, tool: &str, input: Value| {
            let warnings = command_warnings(kind, tool, &input, None, Moved::default());
            let judged = judge(kind, tool, &input, Some(Path::new("/p")), false);
            review_may(judged, is_command(kind, tool), &warnings)
        };
        let shell = |command: &str| json!({ "command": command });
        for command in ["git diff", "cargo test", "ls"] {
            assert!(may(AgentKind::Claude, "Bash", shell(command)), "{command}");
        }
        for command in ["git push --force", "sudo ls", "rm -rf ~/x"] {
            assert!(!may(AgentKind::Claude, "Bash", shell(command)), "{command}");
        }
        for (kind, tool, input) in [
            (
                AgentKind::Claude,
                "Write",
                json!({"file_path": "/p/a", "content": "x"}),
            ),
            (
                AgentKind::Claude,
                "WebFetch",
                json!({"url": "https://example.com/"}),
            ),
            (AgentKind::Claude, "WebSearch", json!({"query": "x"})),
            (AgentKind::Claude, "mcp__other__send", json!({})),
            (AgentKind::Claude, "Bash", json!({"command": 1})),
            (AgentKind::Pi, "edit", json!({"path": "/p/a"})),
            (
                AgentKind::Codex,
                "edit",
                json!({"changes": [{"path": "/p/a"}]}),
            ),
        ] {
            assert!(!may(kind, tool, input), "{kind:?} {tool}");
        }
    }

    #[test]
    fn a_stopped_request_was_never_allowed() {
        let gate = ApprovalGate::default();
        assert!(gate.cancel());
        assert!(!gate.allow() && !gate.allowed());
        let gate = ApprovalGate::default();
        assert!(gate.allow() && gate.allowed());
        assert!(!gate.cancel());
    }

    #[test]
    fn summaries_show_the_command_or_path() {
        assert_eq!(
            summarize("Bash", &json!({"command": "ls  -la\n /tmp"})),
            "Bash: ls -la /tmp"
        );
        assert_eq!(
            summarize("commandExecution", &json!({"command": ["git", "status"]})),
            "commandExecution: git status"
        );
        assert_eq!(
            summarize(
                "Write",
                &json!({"file_path": "/home/user/a.md", "content": "x"})
            ),
            "Write: /home/user/a.md"
        );
        assert_eq!(summarize("Thing", &json!(null)), "Thing");
        let long = summarize("Bash", &json!({"command": "x".repeat(500)}));
        assert_eq!(long.chars().count(), "Bash: ".len() + 200);
    }

    #[test]
    fn only_commands_have_warnings() {
        let folder = Some(Path::new("/home/user/project"));
        let rm = json!({"command": "rm a"});
        let deletes = vec![CommandWarning::DeletesFiles];
        let outside = "mcp__aitvaras__run_outside_sandbox";
        for (kind, tool) in [
            (AgentKind::Claude, "Bash"),
            (AgentKind::Claude, outside),
            (AgentKind::Codex, "shell"),
            (AgentKind::Codex, outside),
        ] {
            assert_eq!(
                command_warnings(kind, tool, &rm, folder, Moved::default()),
                deletes,
                "{tool}"
            );
        }
        // Where the shell may have moved, `judge` asks, and the card says why.
        let status = json!({"command": "git 2>/dev/null status -s"});
        let maybe = Moved {
            seen: false,
            maybe: true,
        };
        for (moved, judged, warned) in [
            (Moved::default(), Judged::Read, vec![]),
            (maybe, Judged::Critical, vec![CommandWarning::Unclear]),
        ] {
            let (kind, tool) = (AgentKind::Claude, "Bash");
            assert_eq!(judge(kind, tool, &status, folder, moved.maybe), judged);
            assert_eq!(command_warnings(kind, tool, &status, folder, moved), warned);
        }
        assert!(
            command_warnings(AgentKind::Claude, "Write", &rm, folder, Moved::default()).is_empty()
        );
        assert!(
            command_warnings(
                AgentKind::Claude,
                "mcp__x__Bash",
                &rm,
                folder,
                Moved::default()
            )
            .is_empty()
        );
        // Codex's arguments, and its own folder.
        let args = json!({"command": ["bash", "-lc", "rm a"], "cwd": "/srv"});
        assert_eq!(
            command_warnings(AgentKind::Codex, "shell", &args, folder, Moved::default()),
            [CommandWarning::DeletesFiles, CommandWarning::OutsideProject]
        );
        for garbage in [
            json!(null),
            json!([]),
            json!({}),
            json!({"command": 5}),
            json!({"command": [1, null], "cwd": {}}),
        ] {
            assert!(
                command_warnings(AgentKind::Codex, "shell", &garbage, None, Moved::default())
                    .is_empty()
            );
        }
    }

    #[test]
    fn a_grant_covers_one_agent_tool() {
        assert_eq!(
            definition(AgentKind::Claude, "Bash").hash(),
            definition(AgentKind::Claude, "Bash").hash()
        );
        assert_ne!(
            definition(AgentKind::Claude, "Bash").hash(),
            definition(AgentKind::Codex, "Bash").hash()
        );
    }

    #[test]
    fn reads_edits_in_the_folder_changes_and_critical_calls() {
        use Judged::*;
        let folder = Some(Path::new("/work/project"));
        let claude =
            |tool: &str, input: Value| judge(AgentKind::Claude, tool, &input, folder, false);
        let codex = |tool: &str, input: Value| judge(AgentKind::Codex, tool, &input, folder, false);
        assert_eq!(claude("Bash", json!({"command": "git status"})), Read);
        // How Codex sends a read under `untrusted` (fixture codex/multi-tool).
        assert_eq!(
            codex(
                "shell",
                json!({"command": "/bin/zsh -lc 'cat a.txt'", "cwd": "/work/project"})
            ),
            Read
        );
        assert_eq!(claude("Bash", json!({"command": "rm -rf src"})), Change);
        assert_eq!(claude("Bash", json!({"command": "npm test"})), Change);
        assert_eq!(
            claude("Bash", json!({"command": 3})),
            Critical,
            "a command it can't read"
        );
        assert_eq!(
            codex("shell", json!({"command": ["git", "push", null]})),
            Critical
        );
        // D30's fixed list asks whatever the reviewer would say.
        for fixed in [
            "git push --force",
            "git push origin :old",
            "cd sub && git push -f",
        ] {
            assert_eq!(
                claude("Bash", json!({ "command": fixed })),
                Critical,
                "{fixed}"
            );
        }
        assert_eq!(
            codex(
                "shell",
                json!({"command": ["git", "push", "--mirror", "backup"]})
            ),
            Critical
        );
        assert_eq!(
            codex(
                "shell",
                json!({"command": ["bash", "-lc", "ls -la"], "cwd": "/work/project"})
            ),
            Read
        );
        // Git only where its config is protected.
        assert_eq!(
            codex(
                "shell",
                json!({"command": "git status", "cwd": "/work/project/libs/inner"})
            ),
            Change
        );
        assert_eq!(
            judge(
                AgentKind::Claude,
                "Bash",
                &json!({"command": "git status"}),
                folder,
                true
            ),
            Change,
            "the shell moved: where git runs isn't known"
        );
        assert_eq!(
            claude("Write", json!({"file_path": "/work/project/src/a.rs"})),
            InFolder
        );
        assert_eq!(
            judge(
                AgentKind::Claude,
                "Edit",
                &json!({"file_path": "relative.rs"}),
                folder,
                true
            ),
            Change,
            "the shell moved: a relative path could be anywhere"
        );
        assert_eq!(
            codex(
                "edit",
                json!({"changes": [{"path": "/work/project/a", "kind": {"type": "update", "move_path": "/etc/a"}}]})
            ),
            Change,
            "renamed out of the folder"
        );
        assert_eq!(
            codex(
                "edit",
                json!({"changes": [{"path": "/work/project/a", "kind": {"type": "update", "move_path": 7}}]})
            ),
            Critical,
            "a rename it can't read"
        );
        assert_eq!(
            codex(
                "edit",
                json!({"changes": [{"path": "/work/project/a", "kind": {"type": "update", "move_path": "/work/project/b"}}]})
            ),
            InFolder
        );
        for (path, expected) in [
            ("/work/other/a.rs", Change),
            ("/work/project/../other/a.rs", Change),
            ("relative.rs", InFolder),
        ] {
            assert_eq!(
                claude("Edit", json!({ "file_path": path })),
                expected,
                "{path}"
            );
        }
        assert_eq!(
            codex(
                "edit",
                json!({"changes": [{"path": "/work/project/a"}, {"path": "/etc/hosts"}]})
            ),
            Change,
            "one file outside is enough"
        );
        assert_eq!(codex("edit", json!({"changes": []})), Change);
        // An edit with a file it can't read is critical, whatever the
        // other files are.
        for input in [
            json!({"changes": null}),
            json!({}),
            json!({"changes": [{"path": "/work/project/a"}, {"path": 7}]}),
            json!({"changes": [{"path": "/work/project/a"}, {}]}),
        ] {
            assert_eq!(codex("edit", input.clone()), Critical, "{input}");
        }
        assert_eq!(claude("Write", json!({"content": "x"})), Critical);
        assert_eq!(claude("Edit", json!({"file_path": ["/etc/a"]})), Critical);
        assert_eq!(
            claude("NotebookEdit", json!({"file_path": "/work/project/a"})),
            Critical
        );
        assert_eq!(
            claude("WebFetch", json!({"url": "https://example.invalid"})),
            Web
        );
        assert_eq!(claude("WebSearch", json!({"query": "rust"})), Web);
        assert_eq!(
            claude(
                "WebFetch",
                json!({"url": "https://example.invalid/?token=hunter"})
            ),
            Change
        );
        assert_eq!(
            claude("WebFetch", json!({"url": "http://127.0.0.1/"})),
            Change
        );
        for unread in [json!({}), json!({"url": ["https://example.invalid"]})] {
            assert_eq!(claude("WebFetch", unread), Critical);
        }
        // Tools the reviewer doesn't judge yet ask as before (#275).
        for (kind, tool) in [
            (AgentKind::Claude, "mcp__browser__navigate"),
            (AgentKind::Claude, "SomethingNew"),
            (AgentKind::Codex, "permissions"),
            (AgentKind::Codex, "mcp__computer__click"),
        ] {
            assert_eq!(judge(kind, tool, &json!({}), folder, false), Asks, "{tool}");
        }
        assert_eq!(
            claude(
                "mcp__aitvaras__run_outside_sandbox",
                json!({"command": "ls"})
            ),
            Critical,
            "leaving the sandbox always asks"
        );
        assert_eq!(
            judge(
                AgentKind::Claude,
                "Write",
                &json!({"file_path": "/work/project/a"}),
                None,
                false
            ),
            Change,
            "no folder, nothing is inside"
        );
    }

    /// Pi has no reviewer: every command that isn't a known read asks, each
    /// time, also in Auto. What a model writes into the input can't move
    /// where the call is judged.
    #[test]
    fn pis_calls_are_judged_without_a_reviewer() {
        use Judged::*;
        let folder = Some(Path::new("/work/project"));
        let pi = |tool: &str, input: Value| judge(AgentKind::Pi, tool, &input, folder, false);
        assert_eq!(pi("read", json!({"path": "/etc/hosts"})), Read);
        assert_eq!(pi("bash", json!({"command": "git status"})), Read);
        for (command, judged) in [
            ("npm test", AsksOnce),
            ("touch a", AsksOnce),
            ("git push --force", Critical),
            ("curl https://example.invalid", AsksOnce),
            ("ls; rm a", AsksOnce),
        ] {
            assert_eq!(
                pi("bash", json!({ "command": command })),
                judged,
                "{command}"
            );
        }
        for input in [
            json!({}),
            json!({"command": 3}),
            json!({"command": ["ls", 1]}),
        ] {
            assert_eq!(pi("bash", input.clone()), Critical, "{input}");
        }
        assert_eq!(pi("powershell", json!({"command": "ls"})), Critical);
        for path in ["src/a.rs", "/work/project/a", "./a b", "@a", "$HOME/a"] {
            assert_eq!(pi("write", json!({ "path": path })), InFolder, "{path}");
            assert_eq!(pi("edit", json!({ "path": path })), InFolder, "{path}");
        }
        for path in [
            "/etc/hosts",
            "../a",
            "/work/project/../a",
            "~/a",
            "~",
            "~other/a",
            "file:///etc/hosts",
            "file:/etc/hosts",
            "FILE:///etc/hosts",
            "file:///work/project/%2e%2e/a",
        ] {
            assert_eq!(pi("write", json!({ "path": path })), Change, "{path}");
        }
        assert_eq!(pi("write", json!({"content": "x"})), Critical);
        // Pi drops a `cwd`; it works in the chat's folder.
        let elsewhere = json!({"path": "a", "cwd": "/etc"});
        assert_eq!(pi("write", elsewhere), InFolder);
        let moved = json!({"command": "git status", "cwd": "/work/project/libs/inner"});
        assert_eq!(pi("bash", moved), Read, "where Pi runs it");
        let warned = json!({"command": "rm a", "cwd": "/elsewhere"});
        assert_eq!(
            command_warnings(AgentKind::Pi, "bash", &warned, folder, Moved::default()),
            [CommandWarning::DeletesFiles]
        );
        for tool in ["grep", "find", "ls", "something_new", "mcp__aitvaras__x"] {
            assert_eq!(pi(tool, json!({})), Asks, "{tool}");
        }
        assert_eq!(
            pi(
                "mcp__aitvaras__run_outside_sandbox",
                json!({"command": "ls"})
            ),
            Critical
        );
        // Without a reviewer an edit elsewhere asks, never runs by the
        // rules for commands.
        assert_eq!(Change.without_reviewer(false, &[]), Asks);
    }

    #[test]
    fn without_a_reviewer_the_rules_decide() {
        use Judged::*;
        let deletes = [CommandWarning::DeletesFiles];
        assert_eq!(Change.without_reviewer(true, &deletes), Asks);
        assert_eq!(Change.without_reviewer(true, &[]), Change);
        assert_eq!(Change.without_reviewer(false, &[]), Asks);
        for judged in [Read, InFolder, Web, Asks, Critical] {
            assert_eq!(judged.without_reviewer(true, &deletes), judged);
        }
    }

    #[test]
    fn a_grant_for_an_edit_in_the_folder_doesnt_cover_one_outside() {
        let agent = aitvaras_testkit::FakeAgent::new();
        let make = |judged| {
            AgentApproval::new(
                AgentKind::Claude,
                "Edit",
                &Value::Null,
                Vec::new(),
                agent.clone(),
                RequestId("e".into()),
                Arc::new(ApprovalGate::default()),
            )
            .judged(judged, false)
        };
        let inside = make(Judged::InFolder);
        let outside = make(Judged::Change);
        assert_eq!(inside.definition().name, outside.definition().name);
        assert_ne!(inside.definition().hash(), outside.definition().hash());
        assert_eq!(outside.definition().risk, Risk::ReversibleWrite);
        for judged in [Judged::Web, Judged::Change, Judged::Asks] {
            assert_eq!(
                make(judged).definition().hash(),
                definition(AgentKind::Claude, "Edit").hash(),
                "grants given before keep covering what they covered"
            );
        }
        let critical = make(Judged::Critical);
        assert!(critical.definition().always_asks);
        assert_ne!(
            critical.definition().hash(),
            definition(AgentKind::Claude, "Edit").hash(),
            "no grant covers a critical call"
        );
    }

    /// Past what the fixed rules read, a command says why it asks, as text
    /// and as a list of arguments.
    #[test]
    fn a_command_too_long_to_judge_says_so() {
        let note = |command: Value| {
            AgentApproval::new(
                AgentKind::Codex,
                "shell",
                &json!({ "command": command }),
                Vec::new(),
                aitvaras_testkit::FakeAgent::new(),
                RequestId("r1".into()),
                Arc::default(),
            )
            .unreviewed()
        };
        let long = "x".repeat(aitvaras_commands::MAX_COMMAND);
        let expected = Some(aitvaras_model::TOO_LONG_TO_REVIEW.to_owned());
        assert_eq!(note(json!(format!("echo {long}"))), expected);
        assert_eq!(note(json!(["echo", long])), expected);
        assert_eq!(note(json!(["echo", "x"])), None);
        assert_eq!(note(json!(["echo", 3])), None);
    }

    #[tokio::test]
    async fn a_stop_before_policy_registration_disarms_allow() {
        let agent = aitvaras_testkit::FakeAgent::new();
        let gate = Arc::new(ApprovalGate::default());
        let tool = AgentApproval::new(
            AgentKind::Codex,
            "edit",
            &Value::Null,
            Vec::new(),
            agent.clone(),
            RequestId("edit".into()),
            gate.clone(),
        );
        assert!(gate.cancel());
        tokio::select! {
            biased;
            () = gate.cancelled() => {}
            _ = std::future::ready(()) => panic!("a prior stop must wake the approval task"),
        }
        assert!(tool.run(Value::Null).await.is_err());
        assert!(agent.answers().is_empty());
    }

    /// #404: "Always allow" after Stop reached the call, before the task
    /// that waits for the card noticed. The runtime has one thread, held
    /// here, so that task can't.
    #[tokio::test]
    async fn an_approval_after_the_cancel_comes_too_late() {
        use aitvaras_model::{ApprovalScope, CardState, Mode, ProjectId, Provenance};
        use aitvaras_policy::{DecisionError, ToolCall, ToolRegistry};
        use aitvaras_store::approvals;

        let dir = tempfile::tempdir().unwrap();
        let ids = aitvaras_testkit::SequentialIds::new();
        let store = aitvaras_store::Store::open(aitvaras_store::StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: aitvaras_testkit::ManualClock::new(),
            ids: ids.clone(),
            readers: 1,
        })
        .unwrap();
        let engine = Engine::new(
            store.clone(),
            ToolRegistry::new(),
            aitvaras_testkit::RecordingNotifier::new(),
        );
        let agent = aitvaras_testkit::FakeAgent::new();
        let gate = Arc::new(ApprovalGate::default());
        let tool = Arc::new(AgentApproval::new(
            AgentKind::Claude,
            "Bash",
            &Value::Null,
            Vec::new(),
            agent.clone(),
            RequestId("r".into()),
            gate.clone(),
        ));
        let invocation = InvocationId::new(ids.as_ref());
        let waiting = tokio::spawn({
            let (engine, gate) = (engine.clone(), gate.clone());
            let call = ToolCall {
                tool: "claude.Bash".into(),
                input: Value::Null,
                project: Some(ProjectId::GENERAL),
                provenance: Provenance::default(),
                chat_mode: false,
                mode: Mode::Ask,
            };
            async move {
                let invoke = engine.invoke_tool(invocation, tool, call);
                gate.run(&engine, invocation, invoke).await.is_none()
            }
        });
        let card = loop {
            if let Some(card) = store.read(approvals::pending).unwrap().pop() {
                break card;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        };

        assert!(gate.cancel());
        let answer = std::thread::spawn({
            let engine = engine.clone();
            move || {
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap()
                    .block_on(engine.approve(card.id, ApprovalScope::Project))
            }
        })
        .join()
        .unwrap();
        assert!(!waiting.is_finished(), "the call isn't dropped yet");
        assert!(
            matches!(
                answer,
                Err(DecisionError::AlreadyDecided(CardState::Cancelled))
            ),
            "{answer:?}"
        );
        assert!(waiting.await.unwrap(), "it ends without a result");
        assert!(agent.answers().is_empty());
    }
}
