//! Claude Code over stream-json plus its control protocol.
//!
//! The CLI runs as `claude -p --input-format stream-json --output-format
//! stream-json`. User messages and control responses go in on stdin; events,
//! control requests (`can_use_tool`) and results come out on stdout.
//! Approvals use `--permission-prompt-tool stdio`, so every permission
//! prompt arrives as a `can_use_tool` request that Aitvaras answers.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use serde_json::{Map, Value, json};

use crate::agent::{Agent, AgentKind, Answer, PermissionPolicy, SessionStart};
use crate::capability::{CapabilityTable, Feature, Support};
use crate::claude_usage::{Asking, by_key};
use crate::error::AgentError;
use crate::event::{
    AgentEvent, CommandInfo, CompactTrigger, FailureKind, InputId, McpServerInfo, PlanStep,
    Question, QuestionOption, RateLimit, RequestId, RequestKind, RetryCause, Role, SetupReport,
    StepStatus, ToolStatus, TurnOrigin, TurnOutcome, Usage, WakeReason,
};
use crate::input::{self, CatchUp, MentionContext, Segment, TurnInput};
use crate::launch::{
    GATEWAY_SERVER, GATEWAY_TOOL_TIMEOUT, Gateway, LaunchSpec, McpOrigin, McpReach,
    RUN_OUTSIDE_TOOL, RUN_WITH_HOSTS_TOOL, RUN_WITH_PORTS_TOOL, SET_CHAT_TITLE_TOOL,
    SET_STEPS_TOOL,
};
use crate::link::{Link, Out, Protocol};
use crate::steps;
use crate::transport::Transport;

pub static CAPABILITIES: CapabilityTable = CapabilityTable::new("Claude Code", support);

fn support(feature: Feature) -> Support {
    match feature {
        Feature::Attachments => Support::Native("image and PDF content blocks"),
        Feature::NativeResume => Support::Native("--resume"),
        Feature::NativeFork => Support::Native("--resume with --fork-session"),
        Feature::NativeCompaction => Support::Native("/compact, compact_boundary events"),
        Feature::PlanMode => Support::Native("plan permission mode; ExitPlanMode is the plan card"),
        Feature::Questions => Support::Native("AskUserQuestion through can_use_tool"),
        Feature::Approvals => Support::Native("--permission-prompt-tool stdio (can_use_tool)"),
        Feature::Usage => Support::Native(
            "last assistant input, cache and output counts; matching result model window; no context breakdown; get_usage (experimental), else rate_limit_event",
        ),
        Feature::WakeUps => {
            Support::Native("wake-ups, cron, Monitor and background tasks start turns")
        }
        Feature::LiveCommandOutput => Support::Generic,
        Feature::Effort => Support::Native("--effort"),
        Feature::Mcp => Support::Native(
            "--mcp-config with --strict-mcp-config; plugin servers off through mcp_toggle",
        ),
        Feature::Interrupt => Support::Native("interrupt control request"),
        Feature::SlashCommands => Support::Native("commands and skills from init, sent as typed"),
        Feature::InTextMentions => Support::Generic,
        Feature::Steering => Support::Native("user frames during a turn join the session queue"),
        Feature::EditOverlap => {
            Support::Native("PreToolUse callback with advisory context for native edits")
        }
        Feature::ToolLockdown => {
            Support::Native("--tools WebSearch, --restricted, --strict-mcp-config")
        }
    }
}

/// How long the CLI has to give a message back.
const TAKE_BACK: Duration = Duration::from_secs(3);

/// Commands the CLI runs itself without the model. The catch-up stays
/// pending when one of these is sent (#86).
const CONTROL_COMMANDS: &[&str] = &[
    "compact", "clear", "context", "cost", "usage", "model", "status", "help",
];

/// The command line for one launch. Strict by default: `--strict-mcp-config`
/// drops the CLI's configured servers unless the profile is Sensitive, and
/// the adapter switches off what the flag doesn't cover (plugin servers)
/// when it starts.
/// No preset drops project instructions, skills or commands (#91).
pub fn arguments(spec: &LaunchSpec, start: &SessionStart) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        "--permission-prompt-tool",
        "stdio",
    ]
    .map(String::from)
    .into();
    args.extend([
        "--permission-mode".into(),
        permission_mode(spec.policy).into(),
    ]);
    // No sandbox in a sandbox (D31): Aitvaras's sandbox is the boundary,
    // and Claude Code's own (nested Seatbelt) would fail inside it. With
    // Full access in a user's chat there is no sandbox at all.
    // Claude Code's own classifier never judges a call during Plan:
    // Aitvaras's policy does (D14, #251).
    let mut settings = json!({
        "sandbox": { "enabled": false },
        "useAutoModeDuringPlan": false,
    });
    if !spec.one_shot {
        // Without it, thinking arrives as blocks with no text. The panel
        // shows the summary (chat.md, "Thinking"). A version that doesn't
        // know the setting ignores it.
        settings["showThinkingSummaries"] = json!(true);
    }
    let mut deny = Vec::new();
    if !spec.web {
        deny.push("WebSearch".to_owned());
    }
    // Aitvaras opens pages itself (D36): Claude Code's own tool does it from
    // inside the sandbox, which few sites are reachable from (D31). A bare
    // name takes the tool away, so the agent doesn't try it first.
    if !spec.web || spec.gateway_decides() {
        deny.push("WebFetch".to_owned());
    }
    if spec.policy == PermissionPolicy::Lockdown {
        // Deny wins over any allow rule in the user's or project's
        // settings, so the adapter's own check (`lockdown_allows`) isn't
        // the only one that keeps it out of the Aitvaras chat (D31).
        for tool in [RUN_OUTSIDE_TOOL, RUN_WITH_HOSTS_TOOL, RUN_WITH_PORTS_TOOL] {
            deny.push(format!("mcp__{GATEWAY_SERVER}__{tool}"));
        }
    }
    if !deny.is_empty() {
        settings["permissions"]["deny"] = json!(deny);
    }
    if spec.policy != PermissionPolicy::Lockdown {
        // Ask rules come before the mode and any allow rule, and a hook's
        // allow doesn't skip them: the user's saved rules, a skill's
        // `allowed-tools` and Claude Code's own read-only commands all
        // reach Aitvaras, which answers reads itself and has the rest
        // decided by its policy and, in Auto, the reviewer (D14, D33, #251).
        settings["permissions"]["ask"] = json!(ASK_TOOLS);
    }
    if spec.gateway_decides() {
        settings["permissions"]["allow"] = json!([format!("mcp__{GATEWAY_SERVER}")]);
    }
    args.extend(["--settings".into(), settings.to_string()]);
    if let Some(model) = &spec.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = &spec.effort {
        args.extend(["--effort".into(), effort.clone()]);
    }
    match start {
        SessionStart::New => {}
        SessionStart::Resume { session } => args.extend(["--resume".into(), session.clone()]),
        SessionStart::Fork { session, at } => {
            args.extend(["--resume".into(), session.clone(), "--fork-session".into()]);
            if let Some(at) = at {
                args.extend(["--resume-session-at".into(), at.clone()]);
            }
        }
    }
    for dir in &spec.extra_dirs {
        args.extend(["--add-dir".into(), dir.to_string_lossy().into_owned()]);
    }
    if let Some(instructions) = &spec.instructions {
        args.extend(["--append-system-prompt".into(), instructions.clone()]);
        // A resumed session otherwise keeps the text of its first launch,
        // with memories the user has deleted since.
        args.extend(["--system-prompt-snapshot".into(), "off".into()]);
    }
    if spec.one_shot {
        // One answer, no tools, no project setup: a background job.
        args.extend([
            "--tools".into(),
            String::new(),
            "--setting-sources".into(),
            String::new(),
        ]);
    } else if spec.policy == PermissionPolicy::Lockdown {
        let tools = if spec.web { "WebSearch" } else { "" };
        args.extend(["--tools".into(), tools.into(), "--restricted".into()]);
    }
    if let Some(gateway) = spec.gateway.as_ref().filter(|_| !spec.one_shot) {
        args.extend(["--mcp-config".into(), mcp_config(gateway).to_string()]);
        // They never have a card, also where the CLI asks for the others.
        let free: Vec<String> = [
            (spec.allow_chat_title, SET_CHAT_TITLE_TOOL),
            (spec.offers_steps(AgentKind::Claude), SET_STEPS_TOOL),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, tool)| format!("mcp__{GATEWAY_SERVER}__{tool}"))
        .collect();
        if !free.is_empty() {
            args.extend(["--allowedTools".into(), free.join(",")]);
        }
    }
    if !spec.mcp_reach().cli_servers {
        args.push("--strict-mcp-config".into());
    }
    args
}

/// The tools that ask Aitvaras in every mode of a chat (D14).
pub const ASK_TOOLS: &[&str] = &[
    "Bash",
    "Monitor",
    "Edit",
    "Write",
    "NotebookEdit",
    "WebFetch",
    "WebSearch",
];

fn permission_mode(policy: PermissionPolicy) -> &'static str {
    match policy {
        PermissionPolicy::Plan => "plan",
        // Never `acceptEdits` or `bypassPermissions`: the mode lives only in
        // Aitvaras (D14), so it can change during a turn.
        PermissionPolicy::Ask
        | PermissionPolicy::Auto
        | PermissionPolicy::FullAccess
        | PermissionPolicy::Lockdown => "default",
    }
}

/// The one MCP entry of every launch. The token isn't in it: Claude Code
/// passes its own environment to stdio servers.
///
/// `timeout` is this server's own limit for a call, silent or not. It counts
/// before `MCP_TOOL_TIMEOUT` and the separate limit for silence, which the
/// user's settings file and the profile's variables could lower.
fn mcp_config(gateway: &Gateway) -> Value {
    json!({ "mcpServers": { GATEWAY_SERVER: {
        "type": "stdio",
        "command": gateway.helper.to_string_lossy(),
        "args": gateway.args,
        "timeout": GATEWAY_TOOL_TIMEOUT.as_millis() as u64,
    } } })
}

/// Claude Code's own servers: the IDE and the Chrome extension.
const BUILT_IN_SERVERS: &[&str] = &["ide", "claude-in-chrome"];

/// Where a server Claude Code reports comes from, from `mcp_status`'s
/// `scope` (`dynamic`, `user`, `project`, `local`, `claudeai`, `managed`, …)
/// and `source` (`dynamic` for `--mcp-config`, `plugin`, …), when known.
/// Plugin servers report the scope `dynamic` too, so the source decides.
/// Anything unknown counts as the CLI's own and stays off unless the profile
/// is Sensitive.
pub fn origin(name: &str, scope: Option<&str>, source: Option<&str>) -> McpOrigin {
    let passed_at_launch =
        matches!(scope, None | Some("dynamic")) && matches!(source, None | Some("dynamic"));
    if name == GATEWAY_SERVER && passed_at_launch {
        McpOrigin::Aitvaras
    } else if BUILT_IN_SERVERS.contains(&name) && source != Some("plugin") {
        McpOrigin::BuiltIn
    } else if scope == Some("claudeai") || name.starts_with("claude.ai ") {
        McpOrigin::AccountConnector
    } else {
        McpOrigin::Cli
    }
}

/// Claude Code behind a [`Transport`].
pub struct ClaudeAdapter {
    link: Link<ClaudeProtocol>,
    cwd: PathBuf,
    config_home: Option<PathBuf>,
    next_request: AtomicU64,
    is_file: FileProbe,
    reach: McpReach,
    instruction_bytes: u64,
    /// What `initialize` reported (#282).
    models: std::sync::Mutex<Vec<crate::models::ModelInfo>>,
}

/// Decides whether a path is a file. Injected so replays don't depend on
/// the disk.
pub type FileProbe = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

impl std::fmt::Debug for ClaudeAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeAdapter")
            .field("link", &self.link)
            .field("cwd", &self.cwd)
            .finish_non_exhaustive()
    }
}

impl ClaudeAdapter {
    /// `cwd` and `config_home` are used to resolve `@file` mentions and the
    /// files of skills and commands.
    pub fn new(
        transport: Arc<dyn Transport>,
        cwd: impl Into<PathBuf>,
        config_home: Option<PathBuf>,
    ) -> Self {
        Self {
            link: Link::new(transport, ClaudeProtocol::default()),
            cwd: cwd.into(),
            config_home,
            next_request: AtomicU64::new(1),
            is_file: Arc::new(Path::is_file),
            reach: McpReach::default(),
            instruction_bytes: 0,
            models: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub fn with_edit_hook(self, hook: Option<Arc<dyn EditHook>>) -> Self {
        self.link.with(|p| p.edit_hook = hook);
        self
    }

    /// The MCP servers this launch may load besides the gateway
    /// ([`LaunchSpec::mcp_reach`]). Others are switched off at start.
    pub fn with_mcp_reach(mut self, reach: McpReach) -> Self {
        self.reach = reach;
        self
    }

    /// The instructions passed through `--append-system-prompt` at launch.
    pub fn with_instructions(mut self, instructions: Option<&str>) -> Self {
        self.instruction_bytes = instructions.map_or(0, |text| text.len() as u64);
        self
    }

    /// The policy the CLI was launched with (see [`arguments`]). Under
    /// lockdown the adapter itself declines every tool outside Aitvaras's
    /// MCP tools and web search.
    pub fn with_policy(self, policy: PermissionPolicy) -> Self {
        self.link
            .with(|p| p.lockdown = policy == PermissionPolicy::Lockdown);
        self
    }

    /// For the process that was launched with `spec`.
    pub fn launched(
        transport: Arc<dyn Transport>,
        spec: &LaunchSpec,
        edit_hook: Option<Arc<dyn EditHook>>,
    ) -> Self {
        Self::new(transport, &spec.cwd, spec.profile.home.clone())
            .with_edit_hook(edit_hook)
            .with_steps(spec.offers_steps(AgentKind::Claude))
            .with_policy(spec.policy)
            .with_one_shot(spec.one_shot)
            .with_instructions(spec.instructions.as_deref())
            .with_mcp_reach(spec.mcp_reach())
    }

    /// Whether the agent has Aitvaras's step list, which it is reminded of.
    pub fn with_steps(self, offered: bool) -> Self {
        self.link.with(|p| p.offers_steps = offered);
        self
    }

    /// The process is for one short question (`LaunchSpec::one_shot`).
    pub fn with_one_shot(self, one_shot: bool) -> Self {
        self.link.with(|p| p.one_shot = one_shot);
        self
    }

    /// Replace the file check used for `@file` mentions and command files.
    pub fn with_file_probe(mut self, probe: FileProbe) -> Self {
        self.is_file = probe;
        self
    }

    /// Strict MCP for what `--strict-mcp-config` doesn't cover: plugin
    /// servers, and the CLI's own servers on a profile that isn't
    /// Sensitive. Runs before the first turn, so the model never sees their
    /// tools. Remembers every server's origin for the setup report.
    async fn switch_off_servers(&self) -> Result<(), AgentError> {
        let status = self
            .control(json!({ "subtype": "mcp_status" }), Duration::from_secs(30))
            .await?;
        let mut off = Vec::new();
        let mut origins = HashMap::new();
        for server in status["mcpServers"].as_array().into_iter().flatten() {
            let Some(name) = server["name"].as_str() else {
                continue;
            };
            let origin = origin(name, server["scope"].as_str(), server["source"].as_str());
            origins.insert(name.to_owned(), origin);
            if !self.reach.allows(origin, name) && server["status"] != "disabled" {
                off.push(name.to_owned());
            }
        }
        self.link.with(|p| p.origins = origins);
        for name in off {
            self.control(
                json!({ "subtype": "mcp_toggle", "serverName": name, "enabled": false }),
                Duration::from_secs(30),
            )
            .await?;
        }
        Ok(())
    }

    fn request_id(&self) -> String {
        format!(
            "aitvaras-{}",
            self.next_request.fetch_add(1, Ordering::Relaxed)
        )
    }

    /// Sends an input: into the running turn only (`steer`), or as a turn.
    async fn deliver(&self, input: TurnInput, steer: bool) -> Result<CatchUp, AgentError> {
        let commands = self.commands_with_paths();
        let context = MentionContext {
            commands: &commands,
            project: &self.cwd,
        };
        let segments = input.segments(&context, &|path| (self.is_file)(path));
        let text = input::resolve_paths(&segments);
        let leading = input::leading_command(&segments);
        let control = matches!(
            leading,
            Some(Segment::Command { name, .. }) if CONTROL_COMMANDS.contains(&name.as_str())
        );
        // Claude runs a command only as a message of its own.
        if steer && leading.is_some() {
            return Err(AgentError::InvalidState("a command needs its own turn"));
        }
        let (text_to_send, catch_up, added) = match (&input.catch_up, leading) {
            (None, _) => (text.clone(), CatchUp::None, 0),
            // Control commands never reach the model; the catch-up waits
            // for the next message (#86).
            (Some(_), _) if control => (text.clone(), CatchUp::Deferred, 0),
            // Claude runs a command only when it starts its own message, and
            // every message is its own turn. So a prompt command with a
            // catch-up is sent as the catch-up plus the command's file, which
            // the agent reads and follows.
            (
                Some(catch_up),
                Some(Segment::Command {
                    name,
                    path: Some(path),
                    ..
                }),
            ) => {
                let args = text
                    .strip_prefix(&format!("/{name}"))
                    .unwrap_or_default()
                    .trim_start();
                let line = if args.is_empty() {
                    format!("Follow the instructions in {path}.")
                } else {
                    format!("Follow the instructions in {path} with these arguments: {args}")
                };
                let text = format!("{catch_up}\n\n{line}");
                let added = text.len() - args.len();
                (text, CatchUp::Sent, added)
            }
            // A command without a file (built-in or plugin): send it as a
            // command and keep the catch-up for later, never wrap it.
            (Some(_), Some(_)) => (text.clone(), CatchUp::Deferred, 0),
            (Some(catch_up), None) => (
                format!("{catch_up}\n\n{text}"),
                CatchUp::Sent,
                catch_up.len() + 2,
            ),
        };
        // The fact line goes only before a plain message: a command must
        // start its own message to run as a command.
        let (text_to_send, added) = match (&input.facts, leading) {
            (Some(facts), None) => (
                format!("{facts}\n\n{text_to_send}"),
                added + facts.len() + 2,
            ),
            _ => (text_to_send, added),
        };
        let frame = self
            .user_frame(Some(input.id), &text_to_send, &input.attachments)
            .await?;
        let started = self.link.with(|p| {
            // Checked in the same step as the input is noted: the turn may
            // have ended meanwhile, and then the message must not start one.
            if steer && p.turn.as_ref().is_none_or(|turn| turn.interrupted) {
                return None;
            }
            if steer {
                p.steered.insert(input.id);
            }
            if added > 0 {
                p.pending_context_bytes.insert(input.id, added as u64);
            }
            Some(p.queue_input(input.id, control.then_some(text)))
        });
        let started = started.ok_or(AgentError::InvalidState("no turn is running"))?;
        if started {
            self.link.emit([AgentEvent::TurnStarted {
                origin: TurnOrigin::User,
            }]);
        }
        if let Err(error) = self.link.send(&frame).await {
            self.link.with(|p| p.forget_input(input.id));
            return Err(error);
        }
        Ok(catch_up)
    }

    async fn control(&self, request: Value, timeout: Duration) -> Result<Value, AgentError> {
        self.control_as(self.request_id(), request, timeout).await
    }

    async fn control_as(
        &self,
        id: String,
        request: Value,
        timeout: Duration,
    ) -> Result<Value, AgentError> {
        let frame = json!({ "type": "control_request", "request_id": id, "request": request });
        match self.link.request(id, &frame, timeout).await? {
            Ok(response) => Ok(response),
            Err(_) => Err(AgentError::Protocol("control request refused")),
        }
    }

    /// Fill in the files of skills and commands from the usual locations.
    fn commands_with_paths(&self) -> Vec<CommandInfo> {
        let mut commands = self.link.with(|p| p.commands.clone());
        for command in &mut commands {
            if command.path.is_none() {
                command.path = command_path(
                    &command.name,
                    &self.cwd,
                    self.config_home.as_deref(),
                    self.is_file.as_ref(),
                );
                if command
                    .path
                    .as_deref()
                    .is_some_and(|path| path.ends_with("SKILL.md"))
                {
                    command.skill = true;
                }
            }
        }
        commands
    }

    async fn user_frame(
        &self,
        id: Option<InputId>,
        text: &str,
        attachments: &[crate::input::Attachment],
    ) -> Result<Value, AgentError> {
        let content = if attachments.is_empty() {
            Value::String(text.to_owned())
        } else {
            let mut blocks = Vec::new();
            if !text.is_empty() {
                blocks.push(json!({ "type": "text", "text": text }));
            }
            for attachment in attachments {
                blocks.extend(attachment_blocks(attachment).await?);
            }
            Value::Array(blocks)
        };
        let mut frame =
            json!({ "type": "user", "message": { "role": "user", "content": content } });
        if let Some(id) = id {
            frame["uuid"] = json!(id.0.to_string());
        }
        Ok(frame)
    }
}

/// An attachment's note and, for an image or a PDF that fits, its
/// contents. Other files are referenced by path; the agent reads them
/// itself.
async fn attachment_blocks(
    attachment: &crate::input::Attachment,
) -> Result<Vec<Value>, AgentError> {
    let kind = if attachment.media_type.starts_with("image/") {
        Some("image")
    } else if attachment.media_type == "application/pdf"
        && tokio::fs::metadata(&attachment.path)
            .await
            .is_ok_and(|meta| meta.len() <= crate::input::MAX_INLINE_PDF)
    {
        Some("document")
    } else {
        None
    };
    let note = json!({ "type": "text", "text": attachment.note(kind.is_some()) });
    let Some(kind) = kind else {
        return Ok(vec![note]);
    };
    let bytes = tokio::fs::read(&attachment.path)
        .await
        .map_err(|_| AgentError::InvalidState("an attachment can't be read"))?;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(vec![
        note,
        json!({ "type": kind, "source": { "type": "base64", "media_type": attachment.media_type, "data": data } }),
    ])
}

/// The file behind a skill or command name, if one exists in the project or
/// the profile's CLI home.
fn command_path(
    name: &str,
    cwd: &Path,
    config_home: Option<&Path>,
    is_file: &(dyn Fn(&Path) -> bool + Send + Sync),
) -> Option<String> {
    if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
        return None;
    }
    let file = name.replace(':', "/");
    let mut roots = vec![cwd.join(".claude")];
    roots.extend(config_home.map(Path::to_path_buf));
    roots.iter().find_map(|root| {
        [
            root.join("skills").join(&file).join("SKILL.md"),
            root.join("commands").join(format!("{file}.md")),
        ]
        .into_iter()
        .find(|candidate| is_file(candidate))
        .map(|path| path.to_string_lossy().into_owned())
    })
}

#[async_trait]
impl Agent for ClaudeAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    async fn models(&self) -> Result<Vec<crate::models::ModelInfo>, AgentError> {
        Ok(self
            .models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    fn capabilities(&self) -> &'static CapabilityTable {
        &CAPABILITIES
    }

    async fn start(&self, _start: SessionStart) -> Result<(), AgentError> {
        // Resume and fork are launch arguments; the handshake is the same.
        let mut init = json!({"subtype":"initialize"});
        let (edits, steps) = self.link.with(|p| {
            (
                p.edit_hook.is_some() && !p.lockdown,
                p.offers_steps && !p.lockdown,
            )
        });
        if edits {
            init["hooks"]["PreToolUse"] = json!([{
                "matcher":"^(Edit|Write|MultiEdit|NotebookEdit)$",
                "hookCallbackIds":[EDIT_HOOK], "timeout":2
            }]);
        }
        if steps {
            init["hooks"]["PostToolUse"] = json!([{
                "hookCallbackIds":[STEPS_HOOK], "timeout":2
            }]);
        }
        let response = self.control(init, Duration::from_secs(30)).await?;
        let commands: Vec<CommandInfo> = response["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|command| {
                Some(CommandInfo {
                    name: command["name"].as_str()?.to_owned(),
                    description: command["description"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    path: None,
                    skill: false,
                })
            })
            .collect();
        self.link.with(|p| p.merge_commands(commands));
        *self.models.lock().unwrap_or_else(|e| e.into_inner()) =
            crate::models::from_claude(&response);
        self.switch_off_servers().await?;
        // Nothing waits for the answer, and nothing depends on it.
        if let Some(question) = self.link.with(ClaudeProtocol::ask_usage) {
            let _ = self.link.send(&question).await;
        }
        if self.instruction_bytes > 0 {
            self.link.emit([AgentEvent::ContextAdded {
                bytes: self.instruction_bytes,
            }]);
        }
        Ok(())
    }

    fn takes_facts(&self, input: &TurnInput) -> bool {
        self.link.with(|p| {
            input
                .command(&MentionContext {
                    commands: &p.commands,
                    project: &self.cwd,
                })
                .is_none()
        })
    }

    async fn send(&self, input: TurnInput) -> Result<CatchUp, AgentError> {
        self.deliver(input, false).await
    }

    async fn steer(&self, input: TurnInput) -> Result<(), AgentError> {
        self.deliver(input, true).await.map(|_| ())
    }

    async fn take_back(&self, input: InputId) -> bool {
        if !self.link.with(|p| p.steered.contains(&input)) {
            return false;
        }
        let request = json!({
            "subtype": "cancel_async_message",
            "message_uuid": input.0.to_string(),
        });
        let id = self.request_id();
        // The answer itself takes it out, also one that comes too late for
        // this call: the CLI doesn't go on with it then.
        self.link.with(|p| p.cancels.insert(id.clone(), input));
        self.control_as(id, request, TAKE_BACK)
            .await
            .is_ok_and(|answer| answer["cancelled"] == true)
    }

    async fn next_event(&self) -> Option<AgentEvent> {
        self.link.next_event().await
    }

    fn last_sign(&self) -> Option<tokio::time::Instant> {
        self.link.last_sign()
    }

    fn last_answer(&self) -> Option<tokio::time::Instant> {
        self.link.last_answer()
    }

    fn works_in_background(&self) -> bool {
        self.link.with(|p| !p.tasks.is_empty())
    }

    async fn answer(&self, request: &RequestId, answer: Answer) -> Result<(), AgentError> {
        let pending = self
            .link
            .with(|p| p.requests.get(&request.0).cloned())
            .ok_or(AgentError::UnknownRequest)?;
        let payload = match (&pending.kind, answer) {
            (PendingKind::Approval, Answer::Allow { updated_input }) => {
                json!({ "behavior": "allow", "updatedInput": updated_input.unwrap_or(pending.input.clone()) })
            }
            (PendingKind::Approval | PendingKind::Questions, Answer::Deny { reason }) => {
                if let Some(call) = &pending.call {
                    let reason = reason.clone();
                    self.link.with(|p| p.denied.insert(call.clone(), reason));
                }
                json!({ "behavior": "deny", "message": reason })
            }
            (PendingKind::Plan, Answer::ApprovePlan) => {
                json!({ "behavior": "allow", "updatedInput": pending.input })
            }
            (PendingKind::Plan, Answer::RejectPlan { feedback }) => {
                if let Some(call) = &pending.call {
                    let feedback = feedback.clone();
                    self.link.with(|p| p.denied.insert(call.clone(), feedback));
                }
                json!({ "behavior": "deny", "message": feedback })
            }
            (PendingKind::Questions, Answer::Answers(answers)) => {
                let mut updated = pending.input.as_object().cloned().unwrap_or_default();
                let joined: Map<String, Value> = answers
                    .into_iter()
                    .map(|(question, chosen)| (question, Value::String(chosen.join(", "))))
                    .collect();
                updated.insert("answers".into(), Value::Object(joined));
                json!({ "behavior": "allow", "updatedInput": updated })
            }
            _ => {
                return Err(AgentError::InvalidAnswer(
                    "answer type doesn't match the request",
                ));
            }
        };
        self.link.with(|p| p.requests.remove(&request.0));
        let frame = json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": request.0, "response": payload }
        });
        self.link.send(&frame).await?;
        self.link.emit([AgentEvent::RequestResolved {
            id: request.clone(),
        }]);
        Ok(())
    }

    async fn interrupt(&self) -> Result<(), AgentError> {
        if !self.link.with(|p| p.interrupt()) {
            return Err(AgentError::InvalidState("no turn is running"));
        }
        // The CLI would go on with what it hasn't read, right after the stop.
        let waiting: Vec<InputId> = self.link.with(|p| p.steered.iter().copied().collect());
        let taking = async {
            for input in waiting {
                self.take_back(input).await;
            }
        };
        // A CLI that doesn't answer mustn't hold up the stop.
        let _ = tokio::time::timeout(TAKE_BACK, taking).await;
        self.control(json!({ "subtype": "interrupt" }), Duration::from_secs(5))
            .await
            .map(|_| ())
    }

    async fn compact(&self) -> Result<(), AgentError> {
        self.send(TurnInput::text(InputId(uuid::Uuid::new_v4()), "/compact"))
            .await
            .map(|_| ())
    }

    async fn set_policy(&self, policy: PermissionPolicy) -> Result<(), AgentError> {
        // Lockdown is launch-wide both ways: leaving it would stop the
        // adapter declining.
        if self.link.with(|p| p.lockdown) {
            return Err(AgentError::InvalidState("lockdown is set at launch"));
        }
        if policy == PermissionPolicy::Lockdown {
            return Err(AgentError::InvalidState("lockdown is set at launch"));
        }
        self.control(
            json!({ "subtype": "set_permission_mode", "mode": permission_mode(policy) }),
            Duration::from_secs(5),
        )
        .await
        .map(|_| ())
    }

    async fn shutdown(&self) {
        self.link.close().await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingKind {
    Approval,
    Plan,
    Questions,
}

#[derive(Clone, Debug)]
struct PendingRequest {
    kind: PendingKind,
    call: Option<String>,
    input: Value,
}

#[derive(Debug, Default)]
struct Turn {
    steps: steps::Watch,
    /// Inputs the CLI acknowledged in this turn.
    accepted: Vec<InputId>,
    /// The last thing that happened was a tool finishing.
    after_tool: bool,
    /// It said something since the last tool result, apart from those that
    /// leave an answer the answer (`steps::keeps_answer`).
    said: bool,
    /// It hit a limit: when that resets, and its name.
    usage_limit: Option<(Option<u64>, Option<String>)>,
    failure: Option<FailureKind>,
    interrupted: bool,
    /// Opened for messages the last turn left, and nothing came in it yet.
    waits: bool,
    /// What the CLI gave back of them.
    given_back: Vec<InputId>,
    /// Context use from the last top-level assistant message.
    context: Option<(String, u64)>,
    /// The last top-level assistant message, where a fork can branch.
    last_assistant: Option<String>,
}

/// A local command that runs without the model, waiting for its output.
#[derive(Debug)]
struct LocalCommand {
    input: Option<InputId>,
    text: String,
    output: Option<String>,
}

#[derive(Debug, Default)]
struct ClaudeProtocol {
    compacting: bool,
    edit_hook: Option<Arc<dyn EditHook>>,
    /// The agent has Aitvaras's step list, and is reminded of it.
    offers_steps: bool,
    session: Option<String>,
    commands: Vec<CommandInfo>,
    turn: Option<Turn>,
    /// Sent but not yet acknowledged, oldest first.
    pending: Vec<InputId>,
    pending_context_bytes: HashMap<InputId, u64>,
    /// Pending inputs that were sent into a running turn.
    steered: HashSet<InputId>,
    /// Requests that take a message back, by request ID.
    cancels: HashMap<String, InputId>,
    /// Pending inputs that are control commands, with their text.
    control_inputs: HashMap<InputId, String>,
    requests: HashMap<String, PendingRequest>,
    denied: HashMap<String, String>,
    started_tools: HashSet<String>,
    /// The running calls of the step list.
    quiet_calls: HashSet<String>,
    streamed_thinking: HashSet<String>,
    streaming_message: Option<String>,
    local_command: Option<LocalCommand>,
    last_wake: Option<WakeReason>,
    /// Commands and subagents that run, by their call, and whether they
    /// started in the background.
    tasks: HashMap<String, bool>,
    /// The CLI says when they start and end.
    tells_tasks: bool,
    refused: bool,
    lockdown: bool,
    one_shot: bool,
    usage: Asking,
    /// Origins of the CLI's MCP servers, from `mcp_status` at start.
    origins: HashMap<String, McpOrigin>,
}

impl ClaudeProtocol {
    /// The frame that asks for the account's limits, when it's time to. A
    /// one-shot run, such as a review, is over soon and no one watches it.
    fn ask_usage(&mut self) -> Option<Value> {
        if self.one_shot || self.refused {
            return None;
        }
        self.usage.question()
    }

    fn merge_commands(&mut self, commands: Vec<CommandInfo>) {
        for command in commands {
            match self
                .commands
                .iter_mut()
                .find(|known| known.name == command.name)
            {
                Some(known) if known.description.is_empty() => {
                    known.description = command.description
                }
                Some(_) => {}
                None => self.commands.push(command),
            }
        }
    }

    /// Record a sent input. Returns whether it starts a turn.
    fn queue_input(&mut self, id: InputId, control: Option<String>) -> bool {
        self.pending.push(id);
        if let Some(text) = control {
            self.control_inputs.insert(id, text);
        }
        if self.turn.is_none() {
            self.turn = Some(Turn::default());
            true
        } else {
            false
        }
    }

    /// The oldest sent control command not yet answered.
    fn oldest_control(&self) -> Option<(InputId, String)> {
        self.pending
            .iter()
            .find_map(|id| self.control_inputs.get(id).map(|text| (*id, text.clone())))
    }

    fn interrupt(&mut self) -> bool {
        match &mut self.turn {
            Some(turn) => {
                turn.interrupted = true;
                true
            }
            None => false,
        }
    }

    /// Drops an input the CLI didn't get or gave back.
    fn forget_input(&mut self, id: InputId) {
        self.pending_context_bytes.remove(&id);
        self.pending.retain(|pending| *pending != id);
        self.steered.remove(&id);
        self.control_inputs.remove(&id);
    }

    /// The turn that waited for a message the CLI gave back after all: no
    /// `result` comes for it.
    fn end_empty_turn(&mut self, out: &mut Out) {
        let empty = self.turn.as_ref().is_some_and(|turn| {
            turn.waits
                && turn.accepted.is_empty()
                && turn.last_assistant.is_none()
                && turn.context.is_none()
                && !turn.after_tool
        });
        if empty
            && self.pending.is_empty()
            && self.started_tools.is_empty()
            && let Some(turn) = self.turn.take()
        {
            out.events.push(AgentEvent::TurnUnread {
                inputs: turn.given_back,
            });
        }
    }

    fn accept(&mut self, id: InputId, out: &mut Out) {
        self.steered.remove(&id);
        if let Some(index) = self.pending.iter().position(|pending| *pending == id) {
            self.pending.remove(index);
            if let Some(turn) = &mut self.turn {
                turn.accepted.push(id);
            }
            out.events.push(AgentEvent::InputAccepted { input: id });
            if let Some(bytes) = self.pending_context_bytes.remove(&id) {
                out.events.push(AgentEvent::ContextAdded { bytes });
            }
        }
    }

    /// Work arrived: make sure a turn is open, starting an autonomous one if
    /// nobody sent anything.
    fn ensure_turn(&mut self, reason: Option<WakeReason>, out: &mut Out) {
        if self.turn.is_none() {
            self.turn = Some(Turn::default());
            let origin = if self.pending.is_empty() {
                TurnOrigin::Autonomous(reason.or(self.last_wake).unwrap_or(WakeReason::Unknown))
            } else {
                TurnOrigin::User
            };
            out.events.push(AgentEvent::TurnStarted { origin });
        }
        // Inputs are bound only by their echo (--replay-user-messages).
        // Guessing from order credited queued inputs to turns that weren't
        // theirs.
    }

    fn system(&mut self, frame: &Value, out: &mut Out) {
        match frame["subtype"].as_str() {
            Some("init") => {
                if frame["apiKeySource"]
                    .as_str()
                    .is_some_and(|source| source != "none")
                {
                    self.refuse(out);
                    return;
                }
                let tools = strings(&frame["tools"]);
                let skills = strings(&frame["skills"]);
                let mut commands: Vec<CommandInfo> = strings(&frame["slash_commands"])
                    .into_iter()
                    .map(|name| CommandInfo {
                        skill: skills.contains(&name),
                        name,
                        description: String::new(),
                        path: None,
                    })
                    .collect();
                for skill in &skills {
                    if !commands.iter().any(|command| &command.name == skill) {
                        commands.push(CommandInfo {
                            name: skill.clone(),
                            description: String::new(),
                            path: None,
                            skill: true,
                        });
                    }
                }
                self.merge_commands(commands);
                for command in &mut self.commands {
                    command.skill |= skills.contains(&command.name);
                }
                let mcp_servers = frame["mcp_servers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|server| server["status"] != "disabled")
                    .filter_map(|server| {
                        let name = server["name"].as_str()?.to_owned();
                        Some(McpServerInfo {
                            origin: self
                                .origins
                                .get(&name)
                                .copied()
                                .unwrap_or_else(|| origin(&name, None, None)),
                            status: server["status"].as_str().unwrap_or("unknown").to_owned(),
                            name,
                        })
                    })
                    .collect();
                out.events.push(AgentEvent::Setup(SetupReport {
                    cli_version: frame["claude_code_version"].as_str().map(String::from),
                    model: frame["model"].as_str().map(String::from),
                    tools,
                    commands: self.commands.clone(),
                    mcp_servers,
                }));
            }
            // The status is null when no answer came at all.
            Some("api_retry") if self.turn.is_some() || !self.pending.is_empty() => {
                out.events.push(AgentEvent::Retrying {
                    cause: if frame["error_status"].is_null() {
                        RetryCause::Network
                    } else {
                        RetryCause::Provider
                    },
                });
            }
            // "compacting", then null, also when it failed.
            Some("status") if self.compacting || frame["status"] == "compacting" => {
                self.compacting = frame["status"] == "compacting";
                out.events.push(AgentEvent::Compacting {
                    running: self.compacting,
                });
            }
            Some("compact_boundary") => {
                if let Some(turn) = &mut self.turn {
                    turn.context = None;
                }
                let metadata = &frame["compact_metadata"];
                let trigger = if metadata["trigger"].as_str() == Some("manual") {
                    CompactTrigger::Manual
                } else {
                    CompactTrigger::Auto
                };
                out.events.push(AgentEvent::Compacted {
                    trigger,
                    tokens_before: metadata["pre_tokens"].as_u64(),
                });
            }
            Some("task_started") => {
                self.tells_tasks = true;
                if let Some(task) = task_of(frame) {
                    let background = frame["is_backgrounded"] == true;
                    self.tasks.insert(task.to_owned(), background);
                }
            }
            Some("task_notification") => {
                self.last_wake = Some(WakeReason::BackgroundTask);
                if let Some(task) = task_of(frame) {
                    self.tasks.remove(task);
                }
                // A call moved to the background has its result already, so
                // only this says that it ended.
                if let (Some("failed" | "stopped"), Some(call)) =
                    (frame["status"].as_str(), frame["tool_use_id"].as_str())
                {
                    out.events.push(AgentEvent::CallGivenUp {
                        call: call.to_owned(),
                    });
                }
            }
            _ => {
                if let Some(output) = local_output(frame) {
                    self.command_output(output, out);
                }
            }
        }
    }

    fn refuse(&mut self, out: &mut Out) {
        self.refused = true;
        if self.turn.take().is_some() {
            let inputs = std::mem::take(&mut self.pending);
            out.events.push(AgentEvent::TurnEnded {
                inputs,
                outcome: TurnOutcome::Failed(FailureKind::ApiKey),
                without_answer: false,
                fork_point: None,
            });
        }
        out.events.push(AgentEvent::Exited {
            failure: Some(FailureKind::ApiKey),
        });
        out.close = true;
    }

    fn stream(&mut self, event: &Value, out: &mut Out) {
        match event["type"].as_str() {
            Some("message_start") => {
                self.streaming_message = event["message"]["id"].as_str().map(String::from)
            }
            Some("content_block_delta") => {
                let delta = &event["delta"];
                let item = self.streaming_message.clone();
                if let Some(text) = delta["text"].as_str().filter(|text| !text.is_empty()) {
                    out.events.push(AgentEvent::TextDelta {
                        item,
                        text: text.to_owned(),
                    });
                } else if let Some(thinking) =
                    delta["thinking"].as_str().filter(|text| !text.is_empty())
                {
                    if let Some(id) = &item {
                        self.streamed_thinking.insert(id.clone());
                    }
                    out.events.push(AgentEvent::ThinkingDelta {
                        item,
                        text: thinking.to_owned(),
                    });
                }
            }
            _ => {}
        }
    }

    fn assistant(&mut self, frame: &Value, out: &mut Out) {
        let message = &frame["message"];
        if let Some(error) = frame["error"].as_str()
            && let Some(turn) = &mut self.turn
        {
            match error {
                "authentication_failed" => turn.failure = Some(FailureKind::SignedOut),
                "rate_limit" | "rate_limit_error" | "usage_limit" | "usage_limit_reached" => {
                    turn.usage_limit.get_or_insert_default();
                }
                _ => turn.failure = Some(FailureKind::Provider),
            }
        }
        // A local command's output comes back as a synthetic message,
        // sometimes before the command's own echo.
        let local = frame.get("local_command_run").is_some()
            || (message["model"].as_str() == Some("<synthetic>")
                && (self.local_command.is_some() || self.oldest_control().is_some()));
        if local && let Some(text) = message_text(&message["content"]) {
            if self.local_command.is_none()
                && let Some((input, command)) = self.oldest_control()
            {
                self.local_command = Some(LocalCommand {
                    input: Some(input),
                    text: command,
                    output: None,
                });
            }
            self.command_output(local_output_text(&text).unwrap_or(text), out);
            return;
        }
        if let Some(turn) = &mut self.turn
            && message["model"] != "<synthetic>"
            && frame["parent_tool_use_id"].is_null()
        {
            let usage = &message["usage"];
            // The input buckets are disjoint. Include the assistant's output
            // and replace an earlier sample even if this one is unusable.
            let tokens = [
                "input_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
                "output_tokens",
            ]
            .into_iter()
            .try_fold(0_u64, |sum, key| sum.checked_add(usage[key].as_u64()?));
            turn.context = message["model"].as_str().map(str::to_owned).zip(tokens);
        }
        if let (Some(uuid), Some(turn)) = (frame["uuid"].as_str(), &mut self.turn)
            && message["model"] != "<synthetic>"
        {
            turn.last_assistant = Some(uuid.to_owned());
        }
        let message_id = message["id"].as_str().map(String::from);
        let item = frame["uuid"]
            .as_str()
            .map(String::from)
            .or_else(|| message_id.clone())
            .unwrap_or_default();
        let blocks = message["content"].as_array().cloned().unwrap_or_default();
        let commentary = !steps::may_end_with(
            blocks
                .iter()
                .filter(|block| block["type"] == "tool_use")
                .map(|block| (block["name"].as_str().unwrap_or_default(), &block["input"])),
        );
        let mut texts = Vec::new();
        for block in &blocks {
            match block["type"].as_str() {
                Some("text") => texts.extend(block["text"].as_str().map(String::from)),
                Some("thinking") => {
                    let streamed = message_id
                        .as_ref()
                        .is_some_and(|id| self.streamed_thinking.contains(id));
                    if let (false, Some(text)) = (streamed, block["thinking"].as_str()) {
                        out.events.push(AgentEvent::ThinkingDelta {
                            item: message_id.clone(),
                            text: text.to_owned(),
                        });
                    }
                }
                Some("tool_use") => {
                    let Some(call) = block["id"].as_str() else {
                        continue;
                    };
                    let name = block["name"].as_str().unwrap_or("tool").to_owned();
                    self.last_wake = match name.as_str() {
                        "ScheduleWakeup" => Some(WakeReason::Wakeup),
                        "CronCreate" => Some(WakeReason::Scheduled),
                        "Monitor" => Some(WakeReason::Monitor),
                        "Bash" if block["input"]["run_in_background"] == true => {
                            Some(WakeReason::BackgroundTask)
                        }
                        _ => self.last_wake,
                    };
                    // The todo list, or Aitvaras's own, is the turn's step
                    // list. A subagent's never comes here.
                    let steps = if name == "TodoWrite" {
                        todo_steps(&block["input"]["todos"])
                    } else if steps::is_call(&name) && !self.lockdown {
                        steps::read(&block["input"]).ok()
                    } else {
                        None
                    };
                    let first = self.started_tools.insert(call.to_owned());
                    if let Some(turn) = &mut self.turn {
                        match &steps {
                            Some(steps) => turn.steps.listed(steps),
                            None if first => turn.steps.acted(),
                            None => {}
                        }
                    }
                    if let Some(steps) = steps {
                        out.events.push(AgentEvent::PlanUpdated { steps });
                    }
                    if steps::keeps_answer(&name, &block["input"]) {
                        self.quiet_calls.insert(call.to_owned());
                    }
                    if first {
                        out.events.push(AgentEvent::ToolStarted {
                            call: call.to_owned(),
                            name,
                            input: block["input"].clone(),
                        });
                    }
                }
                _ => {}
            }
        }
        let text = texts.join("\n");
        if !text.trim().is_empty() {
            if let Some(turn) = &mut self.turn {
                turn.after_tool = false;
                turn.said = true;
            }
            out.events.push(AgentEvent::Message {
                item,
                role: Role::Assistant,
                text,
                input: None,
                commentary,
            });
        }
    }

    fn user(&mut self, frame: &Value, out: &mut Out) {
        let content = &frame["message"]["content"];
        // Our own input, echoed back (--replay-user-messages). Tool results
        // carry UUIDs of their own and never match an input (#23).
        let echoed = frame["uuid"]
            .as_str()
            .and_then(|uuid| uuid::Uuid::parse_str(uuid).ok())
            .map(InputId)
            .filter(|id| {
                self.pending.contains(id)
                    || self
                        .turn
                        .as_ref()
                        .is_some_and(|turn| turn.accepted.contains(id))
            });
        if let Some(id) = echoed {
            let text = message_text(content).unwrap_or_default();
            if let Some(command) = self.control_inputs.remove(&id) {
                let known = self
                    .local_command
                    .as_ref()
                    .is_some_and(|local| local.input == Some(id));
                if !known {
                    self.local_command = Some(LocalCommand {
                        input: Some(id),
                        text: command_envelope(&text).unwrap_or(command),
                        output: None,
                    });
                }
            }
            let display = command_envelope(&text).unwrap_or(text);
            let first_echo = self.pending.contains(&id);
            self.accept(id, out);
            if first_echo {
                out.events.push(AgentEvent::Message {
                    item: id.0.to_string(),
                    role: Role::User,
                    text: display,
                    input: Some(id),
                    commentary: false,
                });
            }
            return;
        }
        if frame["isMeta"] == true
            && message_text(content)
                .is_some_and(|text| text.trim_start().starts_with("<local-command-caveat>"))
        {
            return;
        }
        if let Some(output) = local_output(frame) {
            self.command_output(output, out);
            return;
        }
        // A command the CLI echoes without our UUID (typed by the CLI itself).
        if let Some(command) = message_text(content).as_deref().and_then(command_envelope) {
            self.local_command = Some(LocalCommand {
                input: None,
                text: command,
                output: None,
            });
            return;
        }
        let blocks = content.as_array().cloned().unwrap_or_default();
        let mut results = false;
        for block in blocks.iter().filter(|block| block["type"] == "tool_result") {
            results = true;
            let Some(call) = block["tool_use_id"].as_str() else {
                continue;
            };
            let status = match self.denied.remove(call) {
                Some(reason) => ToolStatus::Denied { reason },
                None if block["is_error"] == true => ToolStatus::Failed,
                None => ToolStatus::Succeeded,
            };
            self.task_answered(call, &block["content"].to_string());
            // An answer may come before the last step list or a memory it
            // saves. It is still one.
            let quiet = self.quiet_calls.remove(call);
            if let Some(turn) = &mut self.turn {
                turn.said &= quiet;
                turn.after_tool = !turn.said;
            }
            out.events.push(AgentEvent::ToolFinished {
                call: call.to_owned(),
                status,
                output: block["content"].clone(),
            });
        }
        if !results && let Some(reason) = injected_reason(content) {
            // A reminder the CLI injected (wake-up, finished task): the
            // reason for an autonomous turn, never a user bubble.
            self.last_wake = Some(reason);
            self.ensure_turn(Some(reason), out);
        }
    }

    /// The call is over, its work maybe not.
    fn task_answered(&mut self, call: &str, output: &str) {
        if !self.tells_tasks && runs_on(output) {
            self.tasks.insert(call.to_owned(), true);
        } else if self.tasks.get(call) == Some(&false)
            && !output.to_lowercase().contains("background")
        {
            self.tasks.remove(call);
        }
    }

    fn command_output(&mut self, output: String, out: &mut Out) {
        if output.trim().is_empty() {
            return;
        }
        let Some(command) = &mut self.local_command else {
            return;
        };
        if command.output.as_deref() == Some(output.as_str()) {
            return;
        }
        command.output = Some(output.clone());
        out.events.push(AgentEvent::CommandOutput {
            input: command.input,
            command: command.text.clone(),
            output,
        });
    }

    fn control_request(&mut self, frame: &Value, out: &mut Out) {
        let Some(id) = frame["request_id"].as_str() else {
            return;
        };
        let request = &frame["request"];
        let refuse = |out: &mut Out| {
            out.frames.push(json!({
                "type": "control_response",
                "response": { "subtype": "error", "request_id": id, "error": "Unsupported request" }
            }));
        };
        if request["subtype"] != "can_use_tool" || self.requests.contains_key(id) {
            refuse(out);
            return;
        }
        let tool = request["tool_name"].as_str().unwrap_or_default();
        let input = request["input"].clone();
        let (kind, event_kind) = match tool {
            "ExitPlanMode" => match input["plan"]
                .as_str()
                .filter(|plan| !plan.trim().is_empty())
            {
                Some(plan) => (
                    PendingKind::Plan,
                    RequestKind::Plan {
                        text: plan.to_owned(),
                    },
                ),
                None => return refuse(out),
            },
            "AskUserQuestion" => match questions(&input["questions"]) {
                Some(questions) => (PendingKind::Questions, RequestKind::Questions { questions }),
                None => return refuse(out),
            },
            "" => return refuse(out),
            _ => (
                PendingKind::Approval,
                RequestKind::Approval {
                    tool: tool.to_owned(),
                    input: input.clone(),
                },
            ),
        };
        self.ensure_turn(None, out);
        let call = request["tool_use_id"].as_str().map(String::from);
        // Lockdown (the Aitvaras chat): only Aitvaras's MCP tools and web
        // search run. Anything else is declined here, before a card.
        if self.lockdown && kind == PendingKind::Approval && !lockdown_allows(tool) {
            if let Some(call) = &call {
                self.denied.insert(call.clone(), LOCKDOWN_REASON.into());
            }
            out.frames.push(json!({
                "type": "control_response",
                "response": { "subtype": "success", "request_id": id,
                    "response": { "behavior": "deny", "message": LOCKDOWN_REASON } }
            }));
            return;
        }
        self.requests.insert(
            id.to_owned(),
            PendingRequest {
                kind,
                call: call.clone(),
                input,
            },
        );
        out.events.push(AgentEvent::Request {
            id: RequestId(id.to_owned()),
            call,
            kind: event_kind,
        });
    }

    fn result(&mut self, frame: &Value, out: &mut Out) {
        let Some(turn) = self.turn.take() else { return };
        // A control command answered without the model: its output may be
        // repeated in `result`.
        if let Some(output) = frame["result"].as_str()
            && frame["num_turns"] == 0
            && self
                .local_command
                .as_ref()
                .is_some_and(|command| command.output.is_none())
        {
            let text = local_output_text(output).unwrap_or_else(|| output.to_owned());
            self.command_output(text, out);
        }
        self.local_command = None;
        let usage = &frame["usage"];
        let context_window = turn
            .context
            .as_ref()
            .and_then(|(model, _)| frame["modelUsage"][model]["contextWindow"].as_u64());
        if usage.is_object() {
            out.events.push(AgentEvent::Usage(Usage {
                input_tokens: usage["input_tokens"].as_u64(),
                output_tokens: usage["output_tokens"].as_u64(),
                cache_read_tokens: usage["cache_read_input_tokens"].as_u64(),
                cache_write_tokens: usage["cache_creation_input_tokens"].as_u64(),
                context_tokens: context_window
                    .and(turn.context.as_ref().map(|(_, tokens)| *tokens)),
                context_window,
                cost_usd: frame["total_cost_usd"].as_f64(),
                tokens_per_second: None,
            }));
        }
        let aborted = frame["terminal_reason"] == "aborted_streaming";
        let outcome = if turn.interrupted || aborted {
            TurnOutcome::Interrupted
        } else if let Some((resets_at, limit)) = turn.usage_limit {
            TurnOutcome::UsageLimit { resets_at, limit }
        } else if let Some(failure) = turn.failure {
            TurnOutcome::Failed(failure)
        } else if frame["is_error"] == false {
            TurnOutcome::Completed
        } else {
            TurnOutcome::Failed(FailureKind::Provider)
        };
        let mut inputs = turn.accepted;
        // Control commands that finished without an echo still belong here.
        inputs.extend(
            self.pending
                .iter()
                .filter(|id| self.control_inputs.contains_key(id)),
        );
        self.pending
            .retain(|id| !self.control_inputs.contains_key(id));
        self.control_inputs.retain(|id, _| !inputs.contains(id));
        self.requests.clear();
        self.started_tools.clear();
        self.quiet_calls.clear();
        self.streamed_thinking.clear();
        let without_answer = outcome == TurnOutcome::Completed && turn.after_tool;
        let carried: Vec<InputId> = self
            .pending
            .iter()
            .copied()
            .filter(|id| self.steered.contains(id))
            .collect();
        if !carried.is_empty() {
            out.events
                .push(AgentEvent::InputsCarried { inputs: carried });
        }
        out.events.push(AgentEvent::TurnEnded {
            inputs,
            outcome,
            without_answer,
            fork_point: turn.last_assistant,
        });
        // Inputs sent during this turn that the CLI hasn't answered yet get
        // a turn of their own.
        if !self.pending.is_empty() {
            self.turn = Some(Turn {
                waits: true,
                ..Turn::default()
            });
            out.events.push(AgentEvent::TurnStarted {
                origin: TurnOrigin::User,
            });
        }
    }

    fn rate_limit(&mut self, frame: &Value, out: &mut Out) {
        let info = &frame["rate_limit_info"];
        let window = info["rateLimitType"].as_str().map(String::from);
        let resets_at = window
            .as_deref()
            .and_then(|window| info["unifiedWindows"][window]["resetsAt"].as_u64())
            .or_else(|| info["resetsAt"].as_u64());
        let rejected = info["status"] == "rejected";
        if rejected && let Some(turn) = &mut self.turn {
            let name = window
                .as_deref()
                .and_then(|window| by_key(window, 100.0, resets_at))
                .map(|limit| limit.stop_name());
            turn.usage_limit = Some((resets_at, name));
        }
        out.events.push(AgentEvent::RateLimit(RateLimit {
            window,
            rejected,
            resets_at,
            limits: self.usage.in_event(info),
        }));
    }
}

const EDIT_HOOK: &str = "aitvaras-edit";
/// Answers after every tool call, as a rule with nothing.
const STEPS_HOOK: &str = "aitvaras-steps";

/// Owned by one launch. Only the native path is passed through. This hook
/// supplies context and has no access to the permission response protocol.
#[async_trait]
pub trait EditHook: Send + Sync + std::fmt::Debug {
    async fn warning(&self, path: &str) -> Option<String>;
}

impl Protocol for ClaudeProtocol {
    fn advisory(&self, frame: &Value) -> Option<crate::link::ReplyFuture> {
        let request = &frame["request"];
        if self.refused
            || self.lockdown
            || frame["type"] != "control_request"
            || request["subtype"] != "hook_callback"
        {
            return None;
        }
        if request["callback_id"] == STEPS_HOOK && self.offers_steps {
            let id = frame["request_id"].as_str()?;
            let input = &request["input"];
            // A subagent has no step list.
            let remind = input["hook_event_name"] == "PostToolUse"
                && input["agent_id"].is_null()
                && self.turn.as_ref().is_some_and(|turn| turn.steps.take());
            let response = if remind {
                json!({"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":steps::REMINDER}})
            } else {
                json!({})
            };
            let reply = json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":response}});
            return Some(Box::pin(async move { reply }));
        }
        if request["callback_id"] != EDIT_HOOK {
            return None;
        }
        let hook = self.edit_hook.clone()?;
        let id = frame["request_id"].as_str()?.to_owned();
        let event = &request["input"];
        let path = match event["tool_name"].as_str() {
            Some("Edit" | "Write" | "MultiEdit") => event["tool_input"]["file_path"].as_str(),
            Some("NotebookEdit") => event["tool_input"]["notebook_path"].as_str(),
            _ => None,
        }
        .filter(|p| event["hook_event_name"] == "PreToolUse" && p.len() <= 4096)
        .map(str::to_owned);
        Some(Box::pin(async move {
            let mut response = json!({});
            if let Some(path) = path
                && let Ok(Some(note)) =
                    tokio::time::timeout(Duration::from_millis(650), hook.warning(&path)).await
            {
                response = json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":note}});
            }
            json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":response}})
        }))
    }

    fn is_sign(&self, frame: &Value) -> bool {
        !matches!(
            frame["type"].as_str(),
            Some("control_response" | "keep_alive")
        ) && frame["subtype"] != "api_retry"
    }

    fn is_answer(&self, frame: &Value) -> bool {
        // An error the CLI words as a message has one.
        matches!(
            frame["type"].as_str(),
            Some("stream_event" | "assistant" | "rate_limit_event")
        ) && !frame["error"].is_string()
    }

    fn on_frame(&mut self, frame: Value, out: &mut Out) {
        if self.refused {
            return;
        }
        if let (None, Some(session)) = (&self.session, frame["session_id"].as_str()) {
            self.session = Some(session.to_owned());
            out.events.push(AgentEvent::SessionStarted {
                session: session.to_owned(),
            });
        }
        match frame["type"].as_str() {
            Some("control_response") => {
                let response = &frame["response"];
                if let Some(id) = response["request_id"].as_str() {
                    if let Some(limits) = self.usage.answer(id, response) {
                        out.events.extend(limits.map(|limits| {
                            AgentEvent::RateLimit(RateLimit {
                                window: None,
                                rejected: false,
                                resets_at: None,
                                limits,
                            })
                        }));
                        return;
                    }
                    if let Some(input) = self.cancels.remove(id)
                        && response["response"]["cancelled"] == true
                    {
                        self.forget_input(input);
                        if let Some(turn) = self.turn.as_mut().filter(|turn| turn.waits) {
                            turn.given_back.push(input);
                        }
                        self.end_empty_turn(out);
                    }
                    let result = if response["subtype"] == "success" {
                        Ok(response["response"].clone())
                    } else {
                        Err(response["error"].clone())
                    };
                    out.responses.push((id.to_owned(), result));
                }
            }
            Some("control_request") => self.control_request(&frame, out),
            Some("control_cancel_request") => {
                if let Some(id) = frame["request_id"].as_str()
                    && self.requests.remove(id).is_some()
                {
                    out.events.push(AgentEvent::RequestResolved {
                        id: RequestId(id.to_owned()),
                    });
                }
            }
            Some("system") => self.system(&frame, out),
            // Subagent internals stay inside the subagent's tool row.
            Some("user") if !frame["parent_tool_use_id"].is_null() => {
                let content = frame["message"]["content"].as_array();
                let failed = content
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "tool_result" && block["is_error"] == true);
                out.events.extend(
                    failed
                        .filter_map(|block| block["tool_use_id"].as_str())
                        .map(|call| AgentEvent::CallGivenUp {
                            call: call.to_owned(),
                        }),
                );
            }
            Some("stream_event" | "assistant") if !frame["parent_tool_use_id"].is_null() => {}
            Some("stream_event") => {
                self.ensure_turn(None, out);
                self.stream(&frame["event"], out);
            }
            Some("assistant") => {
                self.ensure_turn(None, out);
                self.assistant(&frame, out);
            }
            Some("user") => self.user(&frame, out),
            Some("rate_limit_event") => self.rate_limit(&frame, out),
            Some("result") => {
                self.result(&frame, out);
                out.frames.extend(self.ask_usage());
            }
            _ => {}
        }
    }

    fn on_closed(&mut self, out: &mut Out) {
        if self.refused {
            return;
        }
        let failure = self.turn.take().map(|turn| {
            let failure = turn.failure.unwrap_or(FailureKind::Crashed);
            let mut inputs = turn.accepted;
            inputs.append(&mut self.pending);
            out.events.push(AgentEvent::TurnEnded {
                inputs,
                outcome: TurnOutcome::Failed(failure),
                without_answer: false,
                fork_point: turn.last_assistant.clone(),
            });
            failure
        });
        out.events.push(AgentEvent::Exited { failure });
    }
}

const LOCKDOWN_REASON: &str = "Not available in the Aitvaras chat.";

/// Tools the lockdown lets through: Aitvaras's MCP tools (the gateway
/// applies its own policy) and web search. Never `run_outside_sandbox`,
/// `run_with_hosts` or `run_with_ports`, even if the gateway listed them (D31).
fn lockdown_allows(tool: &str) -> bool {
    let gateway = format!("mcp__{GATEWAY_SERVER}__");
    if matches!(
        tool.strip_prefix(&gateway),
        Some(RUN_OUTSIDE_TOOL | RUN_WITH_HOSTS_TOOL | RUN_WITH_PORTS_TOOL)
    ) {
        return false;
    }
    tool.starts_with(&gateway) || tool == "WebSearch"
}

/// `TodoWrite` input: `[{content, status, activeForm}]`.
fn todo_steps(todos: &Value) -> Option<Vec<PlanStep>> {
    todos
        .as_array()?
        .iter()
        .map(|todo| {
            let status = match todo["status"].as_str()? {
                "completed" => StepStatus::Completed,
                "in_progress" => StepStatus::InProgress,
                _ => StepStatus::Pending,
            };
            Some(PlanStep {
                text: todo["content"].as_str()?.to_owned(),
                status,
            })
        })
        .collect()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(String::from))
        .collect()
}

fn message_text(content: &Value) -> Option<String> {
    if let Some(text) = content.as_str() {
        return Some(text.to_owned());
    }
    let parts: Vec<&str> = content
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn questions(value: &Value) -> Option<Vec<Question>> {
    let questions: Vec<Question> = value
        .as_array()?
        .iter()
        .map(|question| {
            let prompt = question["question"].as_str()?.to_owned();
            Some(Question {
                // Claude keys answers by the question text.
                id: prompt.clone(),
                prompt,
                options: question["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|option| {
                        Some(QuestionOption {
                            label: option["label"].as_str()?.to_owned(),
                            description: option["description"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                        })
                    })
                    .collect(),
                multiple: question["multiSelect"] == true,
                free_text: true,
            })
        })
        .collect::<Option<_>>()?;
    (!questions.is_empty()).then_some(questions)
}

/// What a `task_…` frame is about: its call, or its own id without one.
fn task_of(frame: &Value) -> Option<&str> {
    frame["tool_use_id"].as_str().or(frame["task_id"].as_str())
}

/// Claude Code says so when a command goes on in the background: asked to,
/// at its timeout, or sent there by the user. The call then succeeded,
/// whatever the command does.
pub fn runs_on(output: &str) -> bool {
    [
        "running in background with ID: ",
        "backgrounded by user with ID: ",
        "moved to the background (ID: ",
    ]
    .iter()
    .any(|said| output.contains(said))
}

fn injected_reason(content: &Value) -> Option<WakeReason> {
    let text = message_text(content)?.to_lowercase();
    if text.contains("<task-notification>") {
        Some(WakeReason::BackgroundTask)
    } else if text.contains("scheduled-wakeup") || text.contains("scheduled_wakeup") {
        Some(WakeReason::Wakeup)
    } else if text.contains("<system-reminder>") {
        if text.contains("monitor") {
            Some(WakeReason::Monitor)
        } else if text.contains("cron") || text.contains("scheduled") {
            Some(WakeReason::Scheduled)
        } else if text.contains("wakeup") || text.contains("wake-up") {
            Some(WakeReason::Wakeup)
        } else {
            None
        }
    } else {
        None
    }
}

/// `<command-name>/x</command-name><command-message>…</command-message>
/// <command-args>…</command-args>` as the command the user typed (#43).
/// Only the complete envelope counts; other XML-looking text stays text.
pub fn command_envelope(text: &str) -> Option<String> {
    let mut fields: HashMap<&str, &str> = HashMap::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let tag = ["command-name", "command-message", "command-args"]
            .into_iter()
            .find(|tag| rest.starts_with(&format!("<{tag}>")))?;
        let body = &rest[tag.len() + 2..];
        let close = format!("</{tag}>");
        let end = body.find(&close)?;
        let value = &body[..end];
        if value.contains(['<', '>']) || fields.insert(tag, value).is_some() {
            return None;
        }
        rest = body[end + close.len()..].trim_start();
    }
    let name = fields.get("command-name")?.trim();
    if fields.len() != 3
        || !name.starts_with('/')
        || name.len() < 2
        || name.contains(char::is_whitespace)
    {
        return None;
    }
    let args = fields.get("command-args")?;
    if args.is_empty() {
        return Some(name.to_owned());
    }
    let args = args
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    Some(format!("{name} {args}"))
}

/// The text inside `<local-command-stdout>`/`<local-command-stderr>`, if the
/// whole text consists of those tags.
fn local_output_text(text: &str) -> Option<String> {
    let mut rest = text.trim_start();
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let tag = ["local-command-stdout", "local-command-stderr"]
            .into_iter()
            .find(|tag| rest.starts_with(&format!("<{tag}>")))?;
        let body = &rest[tag.len() + 2..];
        let close = format!("</{tag}>");
        let end = body.find(&close)?;
        parts.push(&body[..end]);
        rest = body[end + close.len()..].trim_start();
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn local_output(frame: &Value) -> Option<String> {
    let text = match frame["type"].as_str()? {
        "system" => frame["content"]
            .as_str()
            .map(String::from)
            .or_else(|| message_text(&frame["message"]["content"]))?,
        "user" | "assistant" => message_text(&frame["message"]["content"])?,
        _ => return None,
    };
    local_output_text(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_launch_uses_default_permissions() {
        let mut spec = LaunchSpec::new(
            "/tmp/project",
            crate::launch::Profile::default_home("default"),
        );
        spec.policy = PermissionPolicy::Ask;
        let args = arguments(&spec, &SessionStart::New);
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--permission-mode", "default"])
        );
    }

    /// A scaled image goes inline with a note naming the original; a PDF
    /// too large for one request and any other file go by path.
    #[tokio::test]
    async fn attachments_go_inline_or_by_path() {
        let dir = tempfile::tempdir().unwrap();
        let scaled = dir.path().join("shot.png");
        std::fs::write(&scaled, b"png").unwrap();
        let image = crate::input::Attachment {
            path: scaled,
            media_type: "image/png".into(),
            name: "Screenshot.png".into(),
            original: dir.path().join("Screenshot.png"),
            resized: true,
        };
        let blocks = attachment_blocks(&image).await.unwrap();
        assert_eq!(blocks.len(), 2);
        let note = blocks[0]["text"].as_str().unwrap();
        assert!(note.contains("Screenshot.png") && note.contains("full-size original"));
        assert_eq!(blocks[1]["type"], "image");
        assert_eq!(blocks[1]["source"]["data"], "cG5n");

        // A PDF Claude reads natively goes inline as a document, whole.
        let small = dir.path().join("page.pdf");
        std::fs::write(&small, b"%PDF-1.7 page").unwrap();
        let pdf = crate::input::Attachment {
            path: small.clone(),
            media_type: "application/pdf".into(),
            name: "page.pdf".into(),
            original: small,
            resized: false,
        };
        let blocks = attachment_blocks(&pdf).await.unwrap();
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        assert_eq!(blocks[1]["type"], "document");
        assert_eq!(blocks[1]["source"]["media_type"], "application/pdf");
        assert_eq!(blocks[1]["source"]["data"], "JVBERi0xLjcgcGFnZQ==");

        let big = dir.path().join("book.pdf");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(crate::input::MAX_INLINE_PDF + 1)
            .unwrap();
        let pdf = crate::input::Attachment {
            path: big.clone(),
            media_type: "application/pdf".into(),
            name: "book.pdf".into(),
            original: big.clone(),
            resized: false,
        };
        let blocks = attachment_blocks(&pdf).await.unwrap();
        assert_eq!(blocks.len(), 1, "too large to go inline: {blocks:?}");
        assert!(
            blocks[0]["text"]
                .as_str()
                .unwrap()
                .contains(&big.display().to_string())
        );
    }

    #[test]
    fn command_envelope_needs_the_complete_envelope() {
        let text = "<command-name>/usage</command-name>\n<command-message>usage</command-message>\n<command-args></command-args>";
        assert_eq!(command_envelope(text).as_deref(), Some("/usage"));
        let with_args = "<command-name>/review</command-name><command-message>review</command-message><command-args>a &amp; b</command-args>";
        assert_eq!(
            command_envelope(with_args).as_deref(),
            Some("/review a & b")
        );
        assert_eq!(
            command_envelope("<command-name>/usage</command-name>"),
            None
        );
        assert_eq!(
            command_envelope("Please explain <command-name>/x</command-name> tags"),
            None
        );
        assert_eq!(command_envelope(""), None);
    }

    #[test]
    fn local_output_only_for_whole_tags() {
        assert_eq!(
            local_output_text("<local-command-stdout>Total: 3</local-command-stdout>").as_deref(),
            Some("Total: 3")
        );
        assert_eq!(
            local_output_text("text <local-command-stdout>x</local-command-stdout>"),
            None
        );
        assert_eq!(
            local_output_text("<local-command-stdout>unterminated"),
            None
        );
    }
}

#[cfg(test)]
mod edit_checks {
    use super::*;
    #[derive(Debug)]
    struct Check(&'static str);

    #[async_trait]
    impl EditHook for Check {
        async fn warning(&self, path: &str) -> Option<String> {
            if self.0 == "stalled" {
                return std::future::pending().await;
            }
            (path == "file").then(|| self.0.to_owned())
        }
    }

    #[test]
    fn work_in_the_background_lasts_until_the_cli_says_it_ended() {
        let system = |subtype: &str, background: bool| {
            json!({ "type": "system", "subtype": subtype, "task_id": "t1",
                "tool_use_id": "c1", "is_backgrounded": background })
        };
        let result = |text: &str| {
            json!({ "type": "user", "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "c1", "content": text }] } })
        };
        let moved = "Command exceeded its 120s timeout and was moved to the background (ID: b1).";
        let runs = |frames: &[Value]| {
            let mut protocol = ClaudeProtocol::default();
            for frame in frames {
                protocol.on_frame(frame.clone(), &mut Out::default());
            }
            !protocol.tasks.is_empty()
        };
        let (started, ended) = (
            system("task_started", false),
            system("task_notification", false),
        );
        assert!(runs(&[started.clone(), result(moved)]));
        assert!(!runs(&[started.clone(), result(moved), ended.clone()]));
        assert!(runs(&[system("task_started", true), result("Started")]));
        // In the foreground, with and without word of its end.
        assert!(!runs(&[started.clone(), ended.clone(), result("ok")]));
        assert!(!runs(&[started, result("ok")]));
        // A CLI that doesn't tell when they start.
        assert!(runs(&[result(moved)]));
        assert!(!runs(&[result(moved), ended]));
    }

    /// The whole list comes as the answer to a question of its own, after a
    /// turn too. A refusal changes nothing and says nothing.
    #[tokio::test(start_paused = true)]
    async fn it_asks_for_every_limit() {
        let mut protocol = ClaudeProtocol::default();
        let answer = |question: &Value, subtype: &str| {
            json!({ "type": "control_response", "response": {
                "subtype": subtype, "request_id": question["request_id"], "error": "no",
                "response": { "rate_limits": { "limits": [
                    { "kind": "weekly_scoped", "percent": 88, "scope": "Opus" },
                ] } },
            } })
        };
        let question = protocol.ask_usage().unwrap();
        assert_eq!(question["request"]["subtype"], "get_usage");
        assert_eq!(question["request"]["skip_behaviors"], true);
        let mut out = Out::default();
        protocol.on_frame(answer(&question, "success"), &mut out);
        let [AgentEvent::RateLimit(limit)] = &out.events[..] else {
            panic!("{:?}", out.events)
        };
        assert_eq!(limit.limits.limits[0].title(), "Opus, week");
        assert!(limit.limits.complete && !limit.rejected);
        // It is about no turn, so nothing continues at its reset.
        assert_eq!((&limit.window, limit.resets_at), (&None, None));

        let ended = json!({ "type": "result", "is_error": false });
        let mut out = Out::default();
        protocol.turn = Some(Turn::default());
        protocol.on_frame(ended.clone(), &mut out);
        assert!(out.frames.is_empty(), "asked a moment ago");
        tokio::time::advance(Duration::from_secs(61)).await;
        protocol.turn = Some(Turn::default());
        protocol.on_frame(ended, &mut out);
        let question = out.frames.pop().unwrap();
        let mut out = Out::default();
        protocol.on_frame(answer(&question, "error"), &mut out);
        assert!(out.events.is_empty() && out.frames.is_empty());

        tokio::time::advance(Duration::from_secs(61)).await;
        protocol.refused = true;
        assert!(protocol.ask_usage().is_none());
    }

    #[tokio::test]
    async fn the_agent_is_reminded_of_a_step_list_that_fell_behind() {
        let mut protocol = ClaudeProtocol {
            offers_steps: true,
            turn: Some(Turn::default()),
            ..Default::default()
        };
        let mut out = Out::default();
        let mut calls = 0;
        let mut call = |protocol: &mut ClaudeProtocol, name: &str, input: Value| {
            calls += 1;
            let frame = json!({ "type": "assistant", "parent_tool_use_id": null, "message": {
                "id": format!("m{calls}"), "content": [
                    { "type": "tool_use", "id": format!("t{calls}"), "name": name, "input": input }
                ] } });
            // The CLI repeats a message while it grows.
            protocol.on_frame(frame.clone(), &mut out);
            protocol.on_frame(frame, &mut out);
        };
        let said = async |protocol: &ClaudeProtocol, subagent: Option<&str>| {
            let mut input = json!({ "hook_event_name": "PostToolUse", "tool_name": "Bash" });
            if let Some(id) = subagent {
                input["agent_id"] = json!(id);
            }
            let frame = json!({ "type": "control_request", "request_id": "r", "request": {
                "subtype": "hook_callback", "callback_id": STEPS_HOOK, "input": input } });
            let reply = protocol.advisory(&frame).unwrap().await;
            assert_eq!(reply["response"]["request_id"], "r");
            reply["response"]["response"]["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .map(str::to_owned)
        };
        let list = json!({ "steps": [{ "text": "Read", "status": "in_progress" }] });
        call(&mut protocol, "mcp__aitvaras__aitvaras_set_steps", list);
        for _ in 0..9 {
            call(&mut protocol, "Bash", json!({ "command": "ls" }));
            assert_eq!(said(&protocol, None).await, None);
        }
        call(&mut protocol, "Bash", json!({ "command": "ls" }));
        assert_eq!(said(&protocol, Some("sub")).await, None);
        assert_eq!(said(&protocol, None).await.unwrap(), steps::REMINDER);
        assert_eq!(said(&protocol, None).await, None, "once");
        protocol.offers_steps = false;
        let frame = json!({ "type": "control_request", "request_id": "r", "request": {
            "subtype": "hook_callback", "callback_id": STEPS_HOOK, "input": {} } });
        assert!(protocol.advisory(&frame).is_none());
    }

    #[tokio::test]
    async fn overlap_callbacks_are_launch_local_and_cannot_approve_or_block() {
        let mut frame = json!({"type":"control_request","request_id":"same","request":{
            "subtype":"hook_callback","callback_id":EDIT_HOOK,"input":{
                "hook_event_name":"PreToolUse","tool_name":"Write","tool_input":{"file_path":"file"}
            }
        }});
        let mut protocol = ClaudeProtocol::default();
        assert!(protocol.advisory(&frame).is_none());
        for label in ["first", "second", "stalled"] {
            let other = ClaudeProtocol {
                edit_hook: Some(Arc::new(Check(label))),
                ..Default::default()
            };
            let Some(reply) = other.advisory(&frame) else {
                panic!("missing hook")
            };
            let reply = reply.await;
            let response = if label == "stalled" {
                json!({})
            } else {
                json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":label}})
            };
            assert_eq!(
                reply,
                json!({"type":"control_response","response":{"request_id":"same","subtype":"success","response":response}})
            );
        }
        protocol.edit_hook = Some(Arc::new(Check("local")));
        protocol.lockdown = true;
        assert!(protocol.advisory(&frame).is_none());
        protocol.lockdown = false;
        frame["request"]["input"]["tool_name"] = json!("Bash");
        let Some(reply) = protocol.advisory(&frame) else {
            panic!("missing response")
        };
        assert_eq!(reply.await["response"]["response"], json!({}));
        frame["request"]["callback_id"] = json!("unknown");
        assert!(protocol.advisory(&frame).is_none());
        frame["request"]["callback_id"] = json!(EDIT_HOOK);
        frame["request"]["subtype"] = json!("can_use_tool");
        assert!(protocol.advisory(&frame).is_none());
    }

    #[test]
    fn only_news_of_the_work_is_a_sign_of_life() {
        let is_sign = |frame: Value| ClaudeProtocol::default().is_sign(&frame);
        for quiet in [
            json!({ "type": "control_response", "response": {} }),
            json!({ "type": "keep_alive" }),
            json!({ "type": "system", "subtype": "api_retry", "error_status": 529 }),
        ] {
            assert!(!is_sign(quiet.clone()), "{quiet}");
        }
        assert!(is_sign(json!({ "type": "stream_event" })));
        let is_answer = |frame: Value| ClaudeProtocol::default().is_answer(&frame);
        assert!(is_answer(json!({ "type": "stream_event" })));
        for own in [
            json!({ "type": "system", "subtype": "status", "status": "requesting" }),
            json!({ "type": "system", "subtype": "init" }),
            json!({ "type": "user", "message": {} }),
            json!({ "type": "assistant", "error": "unknown", "message": {} }),
        ] {
            assert!(!is_answer(own.clone()), "{own}");
        }
        // A subagent's step has no event.
        assert!(is_sign(
            json!({ "type": "assistant", "parent_tool_use_id": "t" })
        ));
    }
}
