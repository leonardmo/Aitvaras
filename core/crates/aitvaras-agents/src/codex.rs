//! Codex over `codex app-server` (JSON-RPC, one message per line).
//!
//! One app-server process hosts one thread here. Turns start with
//! `turn/start`; approvals and questions arrive as server requests that
//! Aitvaras answers; items stream as `item/*` notifications.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use aitvaras_model::{UsageLimit, UsageLimits};
use async_trait::async_trait;
use base64::Engine;
use serde_json::{Map, Value, json};

use crate::agent::{Agent, AgentKind, Answer, PermissionPolicy, SessionStart};
use crate::capability::{CapabilityTable, Feature, Support};
use crate::error::AgentError;
use crate::event::{
    AgentEvent, CommandInfo, CompactTrigger, FailureKind, InputId, McpServerInfo, PlanStep,
    Question, QuestionOption, RateLimit, RequestId, RequestKind, RetryCause, Role, SetupReport,
    StepStatus, ToolStatus, TurnOrigin, TurnOutcome, Usage, WakeReason,
};
use crate::input::{self, CatchUp, MentionContext, Segment, TurnInput};
use crate::launch::{
    GATEWAY_SERVER, GATEWAY_START_TIMEOUT, GATEWAY_TOOL_TIMEOUT, LaunchSpec, McpOrigin, PROXY_ENV,
    SET_CHAT_TITLE_TOOL, TOKEN_ENV,
};
use crate::link::{Link, Out, Protocol};
use crate::steps;
use crate::transport::Transport;

pub static CAPABILITIES: CapabilityTable = CapabilityTable::new("Codex", support);

fn support(feature: Feature) -> Support {
    match feature {
        Feature::Attachments => Support::Native("image input items"),
        Feature::NativeResume => Support::Native("thread/resume"),
        Feature::NativeFork => Support::Native("thread/fork with lastTurnId"),
        Feature::NativeCompaction => Support::Native("thread/compact/start"),
        Feature::PlanMode => Support::Generic,
        // `request_user_input` exists only in the Plan collaboration mode,
        // which app-server doesn't offer on its stable surface (verified
        // live with codex-cli 0.172). Requests that do arrive are handled.
        Feature::Questions => Support::Generic,
        Feature::Approvals => {
            Support::Native("command, file change, permission and MCP approval requests")
        }
        Feature::Usage => Support::Native(
            "thread/tokenUsage/updated last total and model context window; no context breakdown; account/rateLimits/updated",
        ),
        Feature::WakeUps => Support::Generic,
        Feature::LiveCommandOutput => Support::Native("item/commandExecution/outputDelta"),
        Feature::Effort => Support::Native("turn/start effort"),
        Feature::Mcp => Support::Native(
            "-c mcp_servers.aitvaras; the home's servers and plugins off per thread",
        ),
        Feature::Interrupt => Support::Native("turn/interrupt"),
        Feature::SlashCommands => Support::Native("/compact; skills from skills/list"),
        Feature::InTextMentions => {
            Support::Native("$skill and @file as skill and mention input items")
        }
        Feature::Steering => Support::Native("turn/steer"),
        Feature::EditOverlap => Support::Generic,
        Feature::ToolLockdown => Support::Native(
            "shell tools off, read-only sandbox, edits and permissions declined by the adapter",
        ),
    }
}

/// `-c` overrides for `codex app-server`. The gateway is added here; the
/// CLI home's own servers and plugins are switched off per thread (strict).
pub fn arguments(spec: &LaunchSpec) -> Vec<String> {
    let mut args = Vec::new();
    let mut set = |key: String, value: Value| {
        args.push("-c".to_owned());
        args.push(format!("{key}={value}"));
    };
    if let Some(entry) = gateway_entry(spec) {
        for (field, value) in entry {
            set(format!("mcp_servers.{GATEWAY_SERVER}.{field}"), value);
        }
        // This tool is granted only for the input bound to the gateway
        // launch. Every label write still runs through its policy engine.
        if spec.allow_chat_title {
            set(
                format!("mcp_servers.{GATEWAY_SERVER}.tools.{SET_CHAT_TITLE_TOOL}.approval_mode"),
                json!("approve"),
            );
        }
    }
    // Codex's apps (the `codex_apps` server) are ChatGPT connectors on the
    // account: off unless the profile switches account connectors on.
    set(
        "features.apps".into(),
        json!(spec.mcp_reach().account_connectors),
    );
    // A CLI Aitvaras runs never updates itself (D37). Only Codex's own
    // terminal app asks today; this keeps it off wherever it asks.
    set("check_for_update_on_startup".into(), json!(false));
    // One memory, Aitvaras's (D20). `AGENTS.md` still loads.
    set("features.memories".into(), json!(false));
    if !spec.unsandboxed {
        // No snapshot of the user's shell in the sandbox (#400), and a
        // login shell would put the system's folders first in `PATH`. The
        // launch has the shell's own already ([`crate::user_shell`]).
        set("allow_login_shell".into(), json!(false));
    }
    if !spec.one_shot {
        // Every model's default is none. The panel shows the summary
        // (chat.md, "Thinking").
        set("model_reasoning_summary".into(), json!("auto"));
    }
    if spec.one_shot || spec.policy == PermissionPolicy::Lockdown {
        set("features.shell_tool".into(), json!(false));
        set("features.unified_exec".into(), json!(false));
    }
    if !spec.web {
        set("web_search".into(), json!("disabled"));
    } else if spec.policy == PermissionPolicy::Lockdown {
        set("web_search".into(), json!("live"));
    }
    args.push("app-server".to_owned());
    args
}

/// The gateway's `mcp_servers` entry. Codex starts stdio servers with a
/// minimal environment, so `env_vars` passes the token (and the proxy the
/// helper reaches the gateway through) by name; the token never appears in
/// a config or on the command line.
fn gateway_entry(spec: &LaunchSpec) -> Option<Map<String, Value>> {
    // A one-shot run has no tools, the gateway's neither (as for Claude).
    let gateway = spec.gateway.as_ref().filter(|_| !spec.one_shot)?;
    let mut entry = Map::new();
    // Codex merges this with a server the home itself calls `aitvaras`: one
    // the user switched off would take the gateway with it (#390).
    entry.insert("enabled".into(), json!(true));
    entry.insert("command".into(), json!(gateway.helper.to_string_lossy()));
    entry.insert("args".into(), json!(gateway.args));
    entry.insert("env_vars".into(), json!([TOKEN_ENV, PROXY_ENV]));
    entry.insert(
        "tool_timeout_sec".into(),
        json!(GATEWAY_TOOL_TIMEOUT.as_secs()),
    );
    entry.insert(
        "startup_timeout_sec".into(),
        json!(GATEWAY_START_TIMEOUT.as_secs()),
    );
    if spec.gateway_decides() {
        entry.insert("default_tools_approval_mode".into(), json!("approve"));
    }
    Some(entry)
}

/// The thread config that makes a launch strict: the home's own servers
/// and plugins the profile doesn't allow are off for this thread.
///
/// The `mcp_servers` table here replaces the launch's whole table, so it
/// carries the gateway entry again; without it the thread would lose the
/// gateway whenever the home has servers of its own. A `plugins` table
/// merges, so it lists only the plugins switched off.
fn strict_overrides(spec: &LaunchSpec, config: &Value) -> Map<String, Value> {
    let reach = spec.mcp_reach();
    let gateway = gateway_entry(spec);
    let mut servers = Map::new();
    for name in config["mcp_servers"]
        .as_object()
        .into_iter()
        .flat_map(|servers| servers.keys())
    {
        // The gateway's name is only the gateway's in a launch that has one;
        // otherwise it is a server of the home's own (#238).
        let is_gateway = gateway.is_some() && name == GATEWAY_SERVER;
        if !is_gateway && !reach.allows(McpOrigin::Cli, name) {
            servers.insert(name.clone(), json!({ "enabled": false }));
        }
    }
    let mut plugins = Map::new();
    for (id, plugin) in config["plugins"].as_object().into_iter().flatten() {
        let origin = if is_built_in_plugin(id) {
            McpOrigin::BuiltIn
        } else {
            McpOrigin::Cli
        };
        if plugin["enabled"] != false && !reach.allows(origin, plugin_name(id)) {
            plugins.insert(id.clone(), json!({ "enabled": false }));
        }
    }
    let mut overrides = Map::new();
    if !servers.is_empty() {
        if let Some(mut entry) = gateway {
            if spec.allow_chat_title {
                entry.insert(
                    "tools".into(),
                    json!({ SET_CHAT_TITLE_TOOL: { "approval_mode": "approve" } }),
                );
            }
            servers.insert(GATEWAY_SERVER.to_owned(), Value::Object(entry));
        }
        overrides.insert("mcp_servers".into(), Value::Object(servers));
    }
    if !plugins.is_empty() {
        overrides.insert("plugins".into(), Value::Object(plugins));
    }
    overrides
}

/// Plugin marketplaces that ship with Codex. Their plugins (computer use,
/// browser, documents) are the agent's built-ins; plugins from any other
/// marketplace are the user's own setup.
const BUILT_IN_MARKETPLACES: &[&str] = &["openai-bundled", "openai-primary-runtime"];

/// Where a server or plugin Codex reports comes from. `plugin` is the
/// plugin ID (`name@marketplace`) when the server belongs to one.
pub fn origin(name: &str, plugin: Option<&str>) -> McpOrigin {
    match plugin {
        _ if name == GATEWAY_SERVER && plugin.is_none() => McpOrigin::Aitvaras,
        _ if name == "codex_apps" && plugin.is_none() => McpOrigin::AccountConnector,
        Some(id) if is_built_in_plugin(id) => McpOrigin::BuiltIn,
        _ => McpOrigin::Cli,
    }
}

fn is_built_in_plugin(id: &str) -> bool {
    id.rsplit_once('@')
        .is_some_and(|(_, marketplace)| BUILT_IN_MARKETPLACES.contains(&marketplace))
}

/// A plugin's name without its marketplace, as the reach settings name it.
fn plugin_name(id: &str) -> &str {
    id.rsplit_once('@').map_or(id, |(name, _)| name)
}

/// Every mode uses `untrusted`: Codex asks Aitvaras for every command
/// no rule allows, so the mode lives only in Aitvaras, whose policy and
/// reviewer decide (D14, D33, #251). Aitvaras's outer sandbox still
/// enforces the project boundary.
fn approval_policy(policy: PermissionPolicy, sandboxed: bool) -> &'static str {
    match policy {
        PermissionPolicy::Ask | PermissionPolicy::Auto | PermissionPolicy::FullAccess => {
            "untrusted"
        }
        PermissionPolicy::Plan if sandboxed => "untrusted",
        PermissionPolicy::Plan | PermissionPolicy::Lockdown => "on-request",
    }
}

/// Codex's own sandbox. Inside Aitvaras's sandbox it is off (no sandbox in
/// a sandbox: nested Seatbelt fails on macOS, D31); Aitvaras's sandbox
/// sets the boundary instead. Lockdown keeps Codex's read-only sandbox:
/// its shell is off, so nothing nests.
fn sandbox_policy(policy: PermissionPolicy, sandboxed: bool) -> Value {
    if sandboxed && policy != PermissionPolicy::Lockdown {
        return json!({ "type": "dangerFullAccess" });
    }
    match policy {
        PermissionPolicy::Auto => json!({ "type": "workspaceWrite" }),
        PermissionPolicy::FullAccess => json!({ "type": "dangerFullAccess" }),
        PermissionPolicy::Ask | PermissionPolicy::Plan | PermissionPolicy::Lockdown => {
            json!({ "type": "readOnly" })
        }
    }
}

fn sandbox_mode(policy: PermissionPolicy, sandboxed: bool) -> &'static str {
    if sandboxed && policy != PermissionPolicy::Lockdown {
        return "danger-full-access";
    }
    match policy {
        PermissionPolicy::Auto => "workspace-write",
        PermissionPolicy::FullAccess => "danger-full-access",
        PermissionPolicy::Ask | PermissionPolicy::Plan | PermissionPolicy::Lockdown => "read-only",
    }
}

/// The text a plan turn starts with; the generic plan mode (D12).
pub(crate) const PLAN_INSTRUCTION: &str = "Plan mode: don't change anything yet. Investigate as needed, then answer with a concise step-by-step plan for the task below.";
pub(crate) const IMPLEMENT_PLAN: &str = "Implement the approved plan.";

/// Codex behind a [`Transport`].
#[derive(Debug)]
pub struct CodexAdapter {
    link: Link<CodexProtocol>,
    spec: LaunchSpec,
    next_id: AtomicU64,
}

impl CodexAdapter {
    pub fn new(transport: Arc<dyn Transport>, spec: LaunchSpec) -> Self {
        let protocol = CodexProtocol {
            policy: spec.policy,
            process: uuid::Uuid::new_v4(),
            first_turn_context_pending: spec.first_turn_context.is_some(),
            ..CodexProtocol::default()
        };
        Self {
            link: Link::new(transport, protocol),
            spec,
            next_id: AtomicU64::new(1),
        }
    }

    /// Names this process `process`, for a recording that is the same every
    /// time.
    #[must_use]
    pub fn with_process(self, process: uuid::Uuid) -> Self {
        self.link.with(|protocol| protocol.process = process);
        self
    }

    /// The models Codex offers (#282): every page of `model/list`. A page
    /// that fails fails the read: half a list would retire the models on
    /// the rest.
    async fn list_models(&self) -> Result<Vec<crate::models::ModelInfo>, AgentError> {
        let mut models = Vec::new();
        let mut cursor: Option<String> = None;
        // A bound, so a CLI that keeps answering with a cursor can't hold
        // the start.
        for _ in 0..10 {
            let mut params = json!({});
            if let Some(cursor) = &cursor {
                params["cursor"] = json!(cursor);
            }
            let page = self.rpc("model/list", params).await?;
            models.extend(crate::models::from_codex_page(&page));
            match page["nextCursor"].as_str() {
                Some(next) if !next.is_empty() => cursor = Some(next.to_owned()),
                _ => return Ok(models),
            }
        }
        Ok(models)
    }

    /// What the thread actually loaded: every server that isn't off, with
    /// its origin (#123 reach view). A failed status read reports nothing
    /// rather than failing the start.
    async fn loaded_servers(&self, thread: &str) -> Vec<McpServerInfo> {
        let has_gateway = gateway_entry(&self.spec).is_some();
        let status = self
            .rpc("mcpServerStatus/list", json!({ "threadId": thread }))
            .await
            .unwrap_or(Value::Null);
        status["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|server| server["runtimeStatus"] != "disabled")
            .filter_map(|server| {
                let name = server["name"].as_str()?.to_owned();
                let origin = match origin(&name, server["pluginId"].as_str()) {
                    // A server of the home's own under the gateway's name.
                    McpOrigin::Aitvaras if !has_gateway => McpOrigin::Cli,
                    origin => origin,
                };
                Some(McpServerInfo {
                    origin,
                    status: server["runtimeStatus"]
                        .as_str()
                        .unwrap_or("unknown")
                        .to_owned(),
                    name,
                })
            })
            .collect()
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value, AgentError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = json!({ "id": id, "method": method, "params": params });
        match self
            .link
            .request(id.to_string(), &frame, Duration::from_secs(60))
            .await?
        {
            Ok(result) => Ok(result),
            Err(error) => Err(rpc_error(&error)),
        }
    }

    async fn content(
        &self,
        input: &TurnInput,
        text: &str,
        segments: &[Segment],
    ) -> Result<Vec<Value>, AgentError> {
        let mut items = Vec::new();
        let text = match &input.catch_up {
            Some(catch_up) => format!("{catch_up}\n\n{text}"),
            None => text.to_owned(),
        };
        // Codex reads skills and mentions from their own items, so the fact
        // line can go before any message.
        let text = match &input.facts {
            Some(facts) => format!("{facts}\n\n{text}"),
            None => text,
        };
        if !text.is_empty() {
            items.push(json!({ "type": "text", "text": text }));
        }
        for segment in segments {
            match segment {
                Segment::File { path, .. } => {
                    let name = PathBuf::from(path)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    items.push(json!({ "type": "mention", "name": name, "path": path }));
                }
                Segment::Skill {
                    name,
                    path: Some(path),
                }
                | Segment::Command {
                    name,
                    path: Some(path),
                    skill: true,
                } => {
                    items.push(json!({ "type": "skill", "name": name, "path": path }));
                }
                _ => {}
            }
        }
        // Images go inline; everything else, PDFs included, as a file
        // Codex reads itself.
        for attachment in &input.attachments {
            let image = attachment.media_type.starts_with("image/");
            items.push(json!({ "type": "text", "text": attachment.note(image) }));
            if image {
                let bytes = tokio::fs::read(&attachment.path)
                    .await
                    .map_err(|_| AgentError::InvalidState("an attachment can't be read"))?;
                let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                items.push(json!({ "type": "image", "url": format!("data:{};base64,{data}", attachment.media_type) }));
            }
        }
        Ok(items)
    }

    async fn start_turn(
        &self,
        thread: &str,
        input: Option<InputId>,
        items: Vec<Value>,
    ) -> Result<(), AgentError> {
        let policy = self.link.with(|p| p.policy);
        let mut params = json!({
            "threadId": thread,
            "input": items,
            "approvalPolicy": approval_policy(policy, self.spec.sandboxed()),
            "sandboxPolicy": sandbox_policy(policy, self.spec.sandboxed()),
        });
        if let Some(input) = input {
            params["clientUserMessageId"] = json!(input.0.to_string());
        }
        if let Some(effort) = &self.spec.effort {
            params["effort"] = json!(effort);
        }
        let result = self.rpc("turn/start", params).await?;
        if let Some(turn) = result["turn"]["id"].as_str() {
            let turn = turn.to_owned();
            self.link.with(|p| p.turn_started(&turn));
        }
        Ok(())
    }
}

fn rpc_error(error: &Value) -> AgentError {
    match usage_limit(error) {
        Some(_) => AgentError::InvalidState("the usage limit is reached"),
        None => AgentError::Protocol("request refused"),
    }
}

impl CodexAdapter {
    /// Sends an input: into the running turn only (`steer`), or as a turn.
    async fn deliver(&self, input: TurnInput, steer: bool) -> Result<CatchUp, AgentError> {
        let (thread, commands, running, first_turn_context_pending) = self.link.with(|p| {
            (
                p.thread.clone(),
                p.commands.clone(),
                p.turn.as_ref().and_then(|t| t.id.clone()),
                p.first_turn_context_pending,
            )
        });
        let thread = thread.ok_or(AgentError::InvalidState("the session hasn't started"))?;
        if steer && running.is_none() {
            return Err(AgentError::InvalidState("no turn is running"));
        }
        let context = MentionContext {
            commands: &commands,
            project: &self.spec.cwd,
        };
        let segments = input.segments(&context, &|path| path.is_file());
        if let Some(Segment::Command { name, .. }) = input::leading_command(&segments)
            && name == "compact"
        {
            if running.is_some() {
                return Err(AgentError::InvalidState("a turn is running"));
            }
            let started = self.link.with(|p| p.queue_compaction(input.id));
            if started {
                self.link.emit([AgentEvent::TurnStarted {
                    origin: TurnOrigin::User,
                }]);
            }
            if let Err(error) = self
                .rpc("thread/compact/start", json!({ "threadId": thread }))
                .await
            {
                self.link.with(|p| p.discard_input(input.id));
                return Err(error);
            }
            return Ok(if input.catch_up.is_some() {
                CatchUp::Deferred
            } else {
                CatchUp::None
            });
        }
        // Codex reads skills and mentions from their own input items; the
        // text keeps what the user typed, with mentions as full paths.
        let mut text = input::resolve_paths(&segments);
        let plan = self.link.with(|p| p.policy == PermissionPolicy::Plan);
        let mut added = input
            .facts
            .iter()
            .chain(&input.catch_up)
            .map(|s| s.len() + 2)
            .sum::<usize>();
        if plan && running.is_none() {
            text = format!("{PLAN_INSTRUCTION}\n\n{text}");
            added += PLAN_INSTRUCTION.len() + 2;
        }
        let first_turn_context = self
            .spec
            .first_turn_context
            .as_deref()
            .filter(|_| running.is_none() && first_turn_context_pending);
        if let Some(context) = first_turn_context {
            // Assemble this after resolving the user's input so saved text
            // cannot add mentions, skills or commands to the turn.
            text = format!("{context}\n\n{text}");
            added += context.len() + 2;
        }
        let items = self.content(&input, &text, &segments).await?;
        let catch_up = if input.catch_up.is_some() {
            CatchUp::Sent
        } else {
            CatchUp::None
        };
        let started = self.link.with(|p| {
            if running.is_some() {
                p.pending.push((input.id, added as u64));
                false
            } else {
                p.queue_input(input.id, added as u64)
            }
        });
        if started {
            self.link.emit([AgentEvent::TurnStarted {
                origin: TurnOrigin::User,
            }]);
        }
        let result = if let Some(turn) = running {
            self.rpc(
                "turn/steer",
                json!({ "threadId": thread, "expectedTurnId": turn, "input": items, "clientUserMessageId": input.id.0.to_string() }),
            )
            .await
            .map(|_| ())
        } else {
            self.start_turn(&thread, Some(input.id), items).await
        };
        self.link.with(|p| {
            if result.is_err() {
                p.discard_input(input.id);
            } else if first_turn_context.is_some() {
                p.first_turn_context_pending = false;
            }
        });
        result?;
        Ok(catch_up)
    }
}

#[async_trait]
impl Agent for CodexAdapter {
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }

    async fn models(&self) -> Result<Vec<crate::models::ModelInfo>, AgentError> {
        self.list_models().await
    }

    fn capabilities(&self) -> &'static CapabilityTable {
        &CAPABILITIES
    }

    async fn start(&self, start: SessionStart) -> Result<(), AgentError> {
        self.rpc(
            "initialize",
            json!({
                "clientInfo": { "name": "aitvaras", "title": "Aitvaras", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "experimentalApi": true }
            }),
        )
        .await?;
        self.link.send(&json!({ "method": "initialized" })).await?;
        let account = self
            .rpc("account/read", json!({ "refreshToken": false }))
            .await?;
        match account["account"]["type"].as_str() {
            Some("chatgpt") => {}
            Some(_) => return Err(AgentError::ApiKeyLogin),
            None => return Err(AgentError::SignedOut),
        }
        let cwd = self.spec.cwd.to_string_lossy().into_owned();
        let config = self.rpc("config/read", json!({ "cwd": cwd })).await?;
        let policy = self.link.with(|p| p.policy);
        let mut params = json!({ "cwd": cwd, "approvalPolicy": approval_policy(policy, self.spec.sandboxed()), "sandbox": sandbox_mode(policy, self.spec.sandboxed()) });
        let overrides = strict_overrides(&self.spec, &config["config"]);
        if !overrides.is_empty() {
            params["config"] = Value::Object(overrides);
        }
        if let Some(model) = &self.spec.model {
            params["model"] = json!(model);
        }
        if let Some(instructions) = &self.spec.instructions {
            params["developerInstructions"] = json!(instructions);
        }
        let (method, params) = match start {
            SessionStart::New => {
                if self.spec.one_shot {
                    params["ephemeral"] = json!(true);
                }
                ("thread/start", params)
            }
            SessionStart::Resume { session } => {
                params["threadId"] = json!(session);
                ("thread/resume", params)
            }
            SessionStart::Fork { session, at } => {
                params["threadId"] = json!(session);
                if let Some(at) = at {
                    params["lastTurnId"] = json!(at);
                }
                ("thread/fork", params)
            }
        };
        let result = self.rpc(method, params).await?;
        let thread = result["thread"]["id"]
            .as_str()
            .ok_or(AgentError::Protocol("no thread ID"))?
            .to_owned();
        let mcp_servers = self.loaded_servers(&thread).await;
        let skills = self
            .rpc("skills/list", json!({ "cwds": [cwd] }))
            .await
            .unwrap_or(Value::Null);
        let commands: Vec<CommandInfo> = std::iter::once(CommandInfo {
            name: "compact".into(),
            description: "Compact the conversation".into(),
            path: None,
            skill: false,
        })
        .chain(
            skills["data"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|entry| {
                    entry["skills"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|skill| skill["enabled"] != false)
                        .filter_map(|skill| {
                            Some(CommandInfo {
                                name: skill["name"].as_str()?.to_owned(),
                                description: skill["description"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_owned(),
                                path: skill["path"].as_str().map(String::from),
                                skill: true,
                            })
                        })
                }),
        )
        .collect();
        let setup = SetupReport {
            cli_version: result["thread"]["cliVersion"].as_str().map(String::from),
            model: result["model"].as_str().map(String::from),
            tools: Vec::new(),
            commands: commands.clone(),
            mcp_servers,
        };
        self.link.with(|p| {
            p.thread = Some(thread.clone());
            p.model = result["model"].as_str().map(String::from);
            p.commands = commands;
        });
        self.link.emit([
            AgentEvent::SessionStarted { session: thread },
            AgentEvent::Setup(setup),
        ]);
        if let Some(instructions) = &self.spec.instructions {
            self.link.emit([AgentEvent::ContextAdded {
                bytes: instructions.len() as u64,
            }]);
        }
        Ok(())
    }

    fn takes_facts(&self, input: &TurnInput) -> bool {
        self.link.with(|p| {
            input
                .command(&MentionContext {
                    commands: &p.commands,
                    project: &self.spec.cwd,
                })
                .as_deref()
                != Some("compact")
        })
    }

    async fn send(&self, input: TurnInput) -> Result<CatchUp, AgentError> {
        self.deliver(input, false).await
    }

    /// Codex has no way to take one back: it reads it at once, or right
    /// after the answer to an open card.
    async fn steer(&self, input: TurnInput) -> Result<(), AgentError> {
        self.deliver(input, true).await.map(|_| ())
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
        self.link.with(|p| !p.running.is_empty())
    }

    async fn answer(&self, request: &RequestId, answer: Answer) -> Result<(), AgentError> {
        let pending = self
            .link
            .with(|p| p.requests.get(&request.0).cloned())
            .ok_or(AgentError::UnknownRequest)?;
        if pending.kind == PendingKind::Plan {
            let thread = self
                .link
                .with(|p| p.thread.clone())
                .ok_or(AgentError::InvalidState("no thread"))?;
            match answer {
                Answer::ApprovePlan => {
                    self.link.with(|p| {
                        p.requests.remove(&request.0);
                        p.policy = PermissionPolicy::Auto;
                        if let Some(turn) = &mut p.turn {
                            turn.awaiting_plan_echo = true;
                        }
                    });
                    self.link.emit([AgentEvent::RequestResolved {
                        id: request.clone(),
                    }]);
                    let result = self
                        .start_turn(
                            &thread,
                            None,
                            vec![json!({ "type": "text", "text": IMPLEMENT_PLAN })],
                        )
                        .await;
                    if result.is_err() {
                        self.link.with(|p| {
                            if let Some(turn) = &mut p.turn {
                                turn.awaiting_plan_echo = false;
                            }
                        });
                    }
                    result?;
                }
                Answer::RejectPlan { .. } => {
                    let mut out = Out::default();
                    self.link.with(|p| {
                        p.requests.remove(&request.0);
                        p.finish_turn(TurnOutcome::Completed, &mut out);
                    });
                    self.link.emit(
                        std::iter::once(AgentEvent::RequestResolved {
                            id: request.clone(),
                        })
                        .chain(out.events),
                    );
                }
                _ => return Err(AgentError::InvalidAnswer("a plan takes approve or reject")),
            }
            return Ok(());
        }
        let mut reason_to_steer = None;
        let result = match (&pending.kind, answer) {
            (PendingKind::Command | PendingKind::FileChange, Answer::Allow { .. }) => {
                json!({ "decision": "accept" })
            }
            (PendingKind::Command | PendingKind::FileChange, Answer::Deny { reason }) => {
                reason_to_steer = Some(reason);
                json!({ "decision": "decline" })
            }
            (PendingKind::Mcp, Answer::Allow { .. }) => {
                json!({ "action": "accept", "content": null })
            }
            (PendingKind::Mcp, Answer::Deny { reason }) => {
                reason_to_steer = Some(reason);
                json!({ "action": "decline", "content": null })
            }
            (PendingKind::Permissions, Answer::Allow { .. }) => {
                json!({ "permissions": pending.params["permissions"].clone(), "scope": "turn" })
            }
            (PendingKind::Permissions, Answer::Deny { reason }) => {
                reason_to_steer = Some(reason);
                json!({ "permissions": {}, "scope": "turn" })
            }
            (PendingKind::Questions, Answer::Answers(answers)) => {
                let answers: Map<String, Value> = answers
                    .into_iter()
                    .map(|(id, chosen)| (id, json!({ "answers": chosen })))
                    .collect();
                json!({ "answers": answers })
            }
            _ => {
                return Err(AgentError::InvalidAnswer(
                    "answer type doesn't match the request",
                ));
            }
        };
        let (thread, turn) = self.link.with(|p| {
            p.requests.remove(&request.0);
            if let (Some(call), Some(reason)) = (&pending.call, &reason_to_steer) {
                p.denied.insert(call.clone(), reason.clone());
            }
            (
                p.thread.clone(),
                p.turn.as_ref().and_then(|turn| turn.id.clone()),
            )
        });
        self.link
            .send(&json!({ "id": pending.id, "result": result }))
            .await?;
        self.link.emit([AgentEvent::RequestResolved {
            id: request.clone(),
        }]);
        // Codex has no field for the reason of a denial. The model sees it as
        // a message in the running turn, so the denial is never silent.
        if let (Some(reason), Some(thread), Some(turn)) = (
            reason_to_steer.filter(|r| !r.trim().is_empty()),
            thread,
            turn,
        ) {
            let text = format!("The user denied that action: {reason}");
            let _ = self
                .rpc("turn/steer", json!({ "threadId": thread, "expectedTurnId": turn, "input": [{ "type": "text", "text": text }] }))
                .await;
        }
        Ok(())
    }

    async fn interrupt(&self) -> Result<(), AgentError> {
        let (thread, turn, plan) = self.link.with(|p| {
            if let Some(turn) = &mut p.turn {
                turn.interrupted = true;
            }
            let plan = p
                .requests
                .iter()
                .find(|(_, r)| r.kind == PendingKind::Plan)
                .map(|(id, _)| id.clone());
            (
                p.thread.clone(),
                p.turn.as_ref().and_then(|turn| turn.id.clone()),
                plan,
            )
        });
        if let Some(plan) = plan {
            // The plan turn already finished; stopping just drops the card.
            let mut out = Out::default();
            self.link.with(|p| {
                p.requests.remove(&plan);
                p.finish_turn(TurnOutcome::Interrupted, &mut out);
            });
            self.link.emit(
                std::iter::once(AgentEvent::RequestResolved {
                    id: RequestId(plan),
                })
                .chain(out.events),
            );
            return Ok(());
        }
        let (Some(thread), Some(turn)) = (thread, turn) else {
            return Err(AgentError::InvalidState("no turn is running"));
        };
        self.rpc(
            "turn/interrupt",
            json!({ "threadId": thread, "turnId": turn }),
        )
        .await
        .map(|_| ())
    }

    async fn compact(&self) -> Result<(), AgentError> {
        self.send(TurnInput::text(InputId(uuid::Uuid::new_v4()), "/compact"))
            .await
            .map(|_| ())
    }

    async fn set_policy(&self, policy: PermissionPolicy) -> Result<(), AgentError> {
        // Lockdown is launch-wide both ways: entering it needs the launch's
        // settings, and leaving it would stop the adapter declining.
        if policy == PermissionPolicy::Lockdown
            || self.link.with(|p| p.policy == PermissionPolicy::Lockdown)
        {
            return Err(AgentError::InvalidState("lockdown is set at launch"));
        }
        // Applied by the next turn/start.
        self.link.with(|p| p.policy = policy);
        Ok(())
    }

    async fn shutdown(&self) {
        self.link.close().await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingKind {
    Command,
    FileChange,
    Mcp,
    Permissions,
    Questions,
    Plan,
}

#[derive(Clone, Debug)]
struct PendingRequest {
    /// As Codex named it, to answer under.
    id: Value,
    kind: PendingKind,
    call: Option<String>,
    params: Value,
}

#[derive(Debug, Default)]
struct Turn {
    steps: steps::Watch,
    id: Option<String>,
    accepted: Vec<InputId>,
    after_tool: bool,
    /// It gave an answer since the last tool result, apart from changes to a
    /// memory. Codex marks what is only a progress note.
    said: bool,
    failure: Option<FailureKind>,
    usage_limit: Option<Option<u64>>,
    interrupted: bool,
    /// The last complete answer or plan item, for the plan card.
    last_text: Option<String>,
    saw_compaction_item: bool,
    /// Codex reports the compacted context's token use just before completing the item.
    context_compaction: Option<(String, Option<Usage>)>,
    awaiting_plan_echo: bool,
    legacy_compaction: bool,
}

#[derive(Debug, Default)]
struct CodexProtocol {
    /// What this process reported so far, to name the one a turn stops at.
    limits: UsageLimits,
    /// The model it runs, by what the CLI said at the start.
    model: Option<String>,
    thread: Option<String>,
    /// The thread the CLI named last, which may not be `thread` yet.
    named: Option<String>,
    first_turn_context_pending: bool,
    commands: Vec<CommandInfo>,
    policy: PermissionPolicy,
    turn: Option<Turn>,
    /// Input IDs and added context bytes, in send order for echoes without an ID.
    pending: Vec<(InputId, u64)>,
    compaction: Option<InputId>,
    requests: HashMap<String, PendingRequest>,
    /// In front of Codex's own request numbers, which start again with each
    /// process: an answer meant for an earlier one names nothing here.
    process: uuid::Uuid,
    denied: HashMap<String, String>,
    items: HashMap<String, Value>,
    completed_items: HashSet<String>,
    /// Commands that run, and the threads of subagents that work. They can
    /// outlive the turn, and end with the CLI.
    running: HashSet<String>,
    streamed_reasoning: HashSet<String>,
    /// The summary part that streamed last: each is a heading of its own.
    reasoning_part: Option<(String, u64)>,
    completed_turns: HashSet<String>,
}

/// The ids of the requests the protocol sends by itself.
const LIMITS_ID: &str = "aitvaras-limits";
const REMINDER_ID: &str = "aitvaras-steps";

const TOOL_ITEMS: &[&str] = &[
    "commandExecution",
    "fileChange",
    "mcpToolCall",
    "webSearch",
    "dynamicToolCall",
    "imageView",
    "collabAgentToolCall",
];

impl CodexProtocol {
    fn queue_input(&mut self, id: InputId, added_bytes: u64) -> bool {
        self.pending.push((id, added_bytes));
        if self.turn.is_none() {
            self.turn = Some(Turn::default());
            true
        } else {
            false
        }
    }

    fn queue_compaction(&mut self, id: InputId) -> bool {
        self.compaction = Some(id);
        self.queue_input(id, 0)
    }

    fn discard_input(&mut self, id: InputId) {
        self.pending.retain(|(pending, _)| *pending != id);
        if self.compaction == Some(id) {
            self.compaction = None;
        }
        if self.pending.is_empty()
            && self.requests.is_empty()
            && self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.id.is_none() && turn.accepted.is_empty())
        {
            self.turn = None;
        }
    }

    fn turn_started(&mut self, id: &str) {
        if self.completed_turns.contains(id) {
            return;
        }
        if let Some(turn) = &mut self.turn {
            turn.id.get_or_insert_with(|| id.to_owned());
        }
    }

    fn accept(&mut self, id: InputId, out: &mut Out) {
        if let Some(index) = self.pending.iter().position(|(pending, _)| *pending == id) {
            let (_, bytes) = self.pending.remove(index);
            if let Some(turn) = &mut self.turn {
                turn.accepted.push(id);
            }
            out.events.push(AgentEvent::InputAccepted { input: id });
            if bytes > 0 {
                out.events.push(AgentEvent::ContextAdded { bytes });
            }
        }
    }

    fn finish_turn(&mut self, outcome: TurnOutcome, out: &mut Out) {
        let Some(turn) = self.turn.take() else { return };
        if let Some(id) = &turn.id {
            self.completed_turns.insert(id.clone());
        }
        let mut inputs = turn.accepted;
        if let Some(compaction) = self.compaction.take()
            && !inputs.contains(&compaction)
        {
            inputs.push(compaction);
        }
        let without_answer = outcome == TurnOutcome::Completed && turn.after_tool;
        self.pending.clear();
        // Never approved, so never run, and its end isn't told.
        for call in self.requests.drain().filter_map(|(_, asks)| asks.call) {
            self.running.remove(&call);
        }
        self.items.clear();
        out.events.push(AgentEvent::TurnEnded {
            inputs,
            outcome,
            without_answer,
            fork_point: turn.id,
        });
    }

    fn request_key(&self, id: &Value) -> String {
        match id {
            Value::String(id) => format!("{}:{id}", self.process),
            other => format!("{}:{other}", self.process),
        }
    }

    fn server_request(&mut self, id: &Value, method: &str, params: &Value, out: &mut Out) {
        let key = self.request_key(id);
        let refuse = |out: &mut Out| {
            out.frames.push(
                json!({ "id": id, "error": { "code": -32601, "message": "Unsupported request" } }),
            )
        };
        if self.turn.is_none() || self.requests.contains_key(&key) {
            refuse(out);
            return;
        }
        let call = params["itemId"].as_str().map(String::from);
        // Lockdown (the Aitvaras chat): no shell, no edits, no extra
        // permissions. Declined here, before a card.
        if self.policy == PermissionPolicy::Lockdown
            && matches!(
                method,
                "item/commandExecution/requestApproval"
                    | "item/fileChange/requestApproval"
                    | "item/permissions/requestApproval"
            )
        {
            if let Some(call) = &call {
                self.denied
                    .insert(call.clone(), "Not available in the Aitvaras chat.".into());
            }
            let result = if method == "item/permissions/requestApproval" {
                json!({ "permissions": {}, "scope": "turn" })
            } else {
                json!({ "decision": "decline" })
            };
            out.frames.push(json!({ "id": id, "result": result }));
            return;
        }
        let (kind, event) = match method {
            "item/commandExecution/requestApproval" => {
                let input = json!({ "command": params["command"], "cwd": params["cwd"], "reason": params["reason"] });
                (
                    PendingKind::Command,
                    RequestKind::Approval {
                        tool: "shell".into(),
                        input,
                    },
                )
            }
            "item/fileChange/requestApproval" => {
                let changes = call
                    .as_ref()
                    .and_then(|call| self.items.get(call))
                    .map(|item| item["changes"].clone())
                    .unwrap_or(Value::Null);
                let input = json!({ "changes": changes, "reason": params["reason"] });
                (
                    PendingKind::FileChange,
                    RequestKind::Approval {
                        tool: "edit".into(),
                        input,
                    },
                )
            }
            "item/permissions/requestApproval" => (
                PendingKind::Permissions,
                RequestKind::Approval {
                    tool: "permissions".into(),
                    input: params.clone(),
                },
            ),
            "mcpServer/elicitation/request" => match mcp_tool(params) {
                // Lockdown never runs a command outside the sandbox or with
                // other hosts (D31),
                // even if the gateway listed the tool: declined, no card.
                Some((tool, _))
                    if self.policy == PermissionPolicy::Lockdown && widens_sandbox(&tool) =>
                {
                    if let Some(call) = &call {
                        self.denied
                            .insert(call.clone(), "Not available in the Aitvaras chat.".into());
                    }
                    out.frames.push(json!({
                        "id": id,
                        "result": { "action": "decline", "content": null }
                    }));
                    return;
                }
                Some((tool, input)) => (PendingKind::Mcp, RequestKind::Approval { tool, input }),
                None => return refuse(out),
            },
            "item/tool/requestUserInput" => match questions(&params["questions"]) {
                Some(questions) => (PendingKind::Questions, RequestKind::Questions { questions }),
                None => return refuse(out),
            },
            _ => return refuse(out),
        };
        self.requests.insert(
            key.clone(),
            PendingRequest {
                id: id.clone(),
                kind,
                call: call.clone(),
                params: params.clone(),
            },
        );
        out.events.push(AgentEvent::Request {
            id: RequestId(key),
            call,
            kind: event,
        });
    }

    /// Counts an action. Once the plan fell behind, the agent reads a note
    /// with its next request; it starts no turn and shows nowhere.
    fn remind_of_steps(&mut self, out: &mut Out) {
        let (Some(turn), Some(thread)) = (&mut self.turn, &self.thread) else {
            return;
        };
        turn.steps.acted();
        if turn.steps.take() {
            out.frames.push(json!({
                "id": REMINDER_ID, "method": "thread/inject_items",
                "params": { "threadId": thread, "items": [{
                    "type": "message", "role": "developer",
                    "content": [{ "type": "input_text", "text": steps::REMINDER }],
                }] },
            }));
        }
    }

    fn item_started(&mut self, item: &Value, out: &mut Out) {
        let Some(id) = item["id"].as_str() else {
            return;
        };
        let kind = item["type"].as_str().unwrap_or_default();
        if kind == "contextCompaction"
            && let Some(turn) = &mut self.turn
        {
            turn.saw_compaction_item = true;
            if !self.completed_items.contains(id)
                && turn
                    .context_compaction
                    .as_ref()
                    .is_none_or(|(active, _)| active != id)
            {
                turn.context_compaction = Some((id.into(), None));
                out.events.push(AgentEvent::Compacting { running: true });
            }
        }
        if TOOL_ITEMS.contains(&kind) {
            self.items.insert(id.to_owned(), item.clone());
            if kind == "commandExecution" && !self.completed_items.contains(id) {
                self.running.insert(id.to_owned());
            }
            self.remind_of_steps(out);
            let (name, input) = tool_view(item);
            out.events.push(AgentEvent::ToolStarted {
                call: id.to_owned(),
                name,
                input,
            });
        }
    }

    fn item_completed(&mut self, item: &Value, out: &mut Out) {
        let Some(id) = item["id"].as_str() else {
            return;
        };
        self.running.remove(id);
        if !self.completed_items.insert(id.to_owned()) {
            return;
        }
        let kind = item["type"].as_str().unwrap_or_default();
        match kind {
            "agentMessage" => {
                let text = item["text"].as_str().unwrap_or_default().to_owned();
                let commentary = item["phase"] == "commentary";
                if let Some(turn) = &mut self.turn
                    && !text.trim().is_empty()
                {
                    turn.after_tool = false;
                    turn.said = !commentary;
                    if !commentary {
                        turn.last_text = Some(text.clone());
                    }
                }
                out.events.push(AgentEvent::Message {
                    item: id.to_owned(),
                    role: Role::Assistant,
                    text,
                    input: None,
                    commentary,
                });
            }
            "plan" => {
                let text = item["text"].as_str().unwrap_or_default().to_owned();
                if let Some(turn) = &mut self.turn {
                    turn.after_tool = false;
                    turn.said = true;
                    turn.last_text = Some(text.clone());
                }
                out.events.push(AgentEvent::Message {
                    item: id.to_owned(),
                    role: Role::Assistant,
                    text,
                    input: None,
                    commentary: false,
                });
            }
            "userMessage" => {
                let text = item["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                // The follow-through prompt has no client input ID. Its echo
                // can come after a compaction that precedes the new input.
                if item["clientId"].is_null()
                    && text == IMPLEMENT_PLAN
                    && self
                        .turn
                        .as_mut()
                        .is_some_and(|turn| std::mem::take(&mut turn.awaiting_plan_echo))
                {
                    out.events.push(AgentEvent::ContextAdded {
                        bytes: text.len() as u64,
                    });
                    return;
                }
                let bound = item["clientId"]
                    .as_str()
                    .and_then(|client| uuid::Uuid::parse_str(client).ok())
                    .map(InputId)
                    .filter(|input| self.pending.iter().any(|(pending, _)| pending == input));
                let input = bound.or_else(|| self.pending.first().map(|(id, _)| *id));
                if let Some(input) = input {
                    self.accept(input, out);
                    out.events.push(AgentEvent::Message {
                        item: id.to_owned(),
                        role: Role::User,
                        text,
                        input: Some(input),
                        commentary: false,
                    });
                }
            }
            "reasoning" => {
                if !self.streamed_reasoning.contains(id) {
                    let summary = item["summary"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|part| part.as_str().or_else(|| part["text"].as_str()))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !summary.is_empty() {
                        out.events.push(AgentEvent::ThinkingDelta {
                            item: Some(id.to_owned()),
                            text: summary,
                        });
                    }
                }
            }
            "contextCompaction" => {
                if let Some(turn) = &mut self.turn {
                    turn.saw_compaction_item = true;
                    let usage = turn
                        .context_compaction
                        .take_if(|(active, _)| active == id)
                        .and_then(|(_, usage)| usage);
                    if !std::mem::take(&mut turn.legacy_compaction) {
                        self.compacted(out);
                    }
                    if let Some(usage) = usage {
                        out.events.push(AgentEvent::Usage(usage));
                    }
                }
            }
            _ if TOOL_ITEMS.contains(&kind) => {
                if !self.items.contains_key(id) {
                    let (name, input) = tool_view(item);
                    out.events.push(AgentEvent::ToolStarted {
                        call: id.to_owned(),
                        name,
                        input,
                    });
                }
                self.items.remove(id);
                let failed = item["result"]["isError"] == true
                    || matches!(item["status"].as_str(), Some("failed"))
                    || item["exitCode"].as_i64().is_some_and(|code| code != 0);
                let status = match (self.denied.remove(id), item["status"].as_str()) {
                    (Some(reason), _) => ToolStatus::Denied { reason },
                    (None, Some("declined")) => ToolStatus::Denied {
                        reason: "Declined".into(),
                    },
                    _ if failed => ToolStatus::Failed,
                    _ => ToolStatus::Succeeded,
                };
                if let Some(turn) = &mut self.turn {
                    let (name, input) = tool_view(item);
                    turn.said &= steps::keeps_answer(&name, &input);
                    turn.after_tool = !turn.said;
                }
                let output = item
                    .pointer("/result/content")
                    .or_else(|| item.get("aggregatedOutput"))
                    .filter(|value| !value.is_null())
                    .cloned()
                    .unwrap_or_else(|| item.clone());
                out.events.push(AgentEvent::ToolFinished {
                    call: id.to_owned(),
                    status,
                    output,
                });
            }
            _ => {}
        }
    }

    /// The answer to `account/rateLimits/read`: every limit by its id, or
    /// from an older CLI only the account's. An error says nothing new.
    fn rate_limits_read(&mut self, result: &Value, out: &mut Out) {
        match result["rateLimitsByLimitId"].as_object() {
            Some(all) if !all.is_empty() => {
                for snapshot in all.values() {
                    self.rate_limits_said(snapshot, out);
                }
            }
            _ => self.rate_limits_said(&result["rateLimits"], out),
        }
    }

    fn rate_limits_said(&mut self, snapshot: &Value, out: &mut Out) {
        for limit in rate_limits(snapshot) {
            let known = std::mem::take(&mut self.limits);
            self.limits = known.updated(limit.limits.clone(), 0);
            out.events.push(AgentEvent::RateLimit(limit));
        }
    }

    fn compacted(&self, out: &mut Out) {
        let trigger = if self.compaction.is_some() {
            CompactTrigger::Manual
        } else {
            CompactTrigger::Auto
        };
        out.events.push(AgentEvent::Compacted {
            trigger,
            tokens_before: None,
        });
    }

    fn turn_completed(&mut self, params: &Value, out: &mut Out) {
        let turn = &params["turn"];
        for item in turn["items"].as_array().into_iter().flatten() {
            self.item_completed(item, out);
        }
        let Some(current) = &self.turn else { return };
        let outcome = match turn["status"].as_str() {
            Some("completed") => TurnOutcome::Completed,
            Some("interrupted") => TurnOutcome::Interrupted,
            _ => {
                let error = &turn["error"];
                let now = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |since| since.as_secs());
                let limit = |resets_at: Option<u64>| {
                    let reached = self.limits.reached(resets_at, self.model.as_deref(), now);
                    TurnOutcome::UsageLimit {
                        resets_at: resets_at.or(reached.and_then(|limit| limit.resets_at)),
                        limit: reached.map(UsageLimit::stop_name),
                    }
                };
                // The error seldom says which limit it was, and the figures
                // are from before the last request. The answer comes as
                // newer ones.
                if let (Some(None), _) | (None, Some(None)) =
                    (usage_limit(error), current.usage_limit)
                {
                    out.frames.push(json!({
                        "id": LIMITS_ID, "method": "account/rateLimits/read", "params": null
                    }));
                }
                match (usage_limit(error), current.usage_limit, current.failure) {
                    (Some(resets_at), ..) => limit(resets_at),
                    (None, Some(resets_at), _) => limit(resets_at),
                    (None, None, Some(failure)) => TurnOutcome::Failed(failure),
                    (None, None, None) => TurnOutcome::Failed(failure_kind(error)),
                }
            }
        };
        let outcome = if current.interrupted && outcome != TurnOutcome::Completed {
            TurnOutcome::Interrupted
        } else {
            outcome
        };
        // Generic plan mode: a completed plan turn ends in a plan card, and
        // the turn stays open until the user answers it.
        if self.policy == PermissionPolicy::Plan
            && outcome == TurnOutcome::Completed
            && let Some(text) = current.last_text.clone()
        {
            let id = format!("plan:{}", current.id.clone().unwrap_or_default());
            if let Some(turn) = &mut self.turn {
                if let Some(native) = turn.id.take() {
                    self.completed_turns.insert(native);
                }
                turn.last_text = None;
                turn.saw_compaction_item = false;
                turn.legacy_compaction = false;
                turn.context_compaction = None;
            }
            self.pending.clear();
            self.items.clear();
            self.requests.insert(
                id.clone(),
                PendingRequest {
                    id: Value::Null,
                    kind: PendingKind::Plan,
                    call: None,
                    params: Value::Null,
                },
            );
            out.events.push(AgentEvent::Request {
                id: RequestId(id),
                call: None,
                kind: RequestKind::Plan { text },
            });
            return;
        }
        self.finish_turn(outcome, out);
    }
}

impl Protocol for CodexProtocol {
    fn is_sign(&self, frame: &Value) -> bool {
        frame["method"].is_string()
            && !(frame["method"] == "error" && frame["params"]["willRetry"] == true)
    }

    fn is_answer(&self, frame: &Value) -> bool {
        let item = frame["params"]["item"]["type"].as_str();
        match frame["method"].as_str().unwrap_or_default() {
            // The model decided on every item but the user's message.
            "item/started" => item != Some("userMessage"),
            // A command's end is the CLI's own news.
            "item/completed" => matches!(item, Some("agentMessage" | "reasoning" | "plan")),
            // Not the token usage: a resumed thread repeats its last one.
            "account/rateLimits/updated" => true,
            method => {
                method.starts_with("item/agentMessage/") || method.starts_with("item/reasoning/")
            }
        }
    }

    fn on_frame(&mut self, frame: Value, out: &mut Out) {
        let method = frame["method"].as_str().map(String::from);
        let params = &frame["params"];
        match (frame.get("id"), method) {
            (Some(id), None) if id == LIMITS_ID => {
                self.rate_limits_read(&frame["result"], out);
            }
            // A CLI that can't take it goes on without.
            (Some(id), None) if id == REMINDER_ID => {}
            (Some(id), None) => {
                if let Some(thread) = frame["result"]["thread"]["id"].as_str() {
                    self.named = Some(thread.to_owned());
                }
                let key = match id {
                    Value::String(id) => id.clone(),
                    other => other.to_string(),
                };
                let result = match frame.get("error") {
                    Some(error) => Err(error.clone()),
                    None => Ok(frame["result"].clone()),
                };
                out.responses.push((key, result));
            }
            (Some(id), Some(method)) => {
                if params["threadId"]
                    .as_str()
                    .is_some_and(|thread| Some(thread) != self.thread.as_deref())
                {
                    out.frames.push(json!({ "id": id, "error": { "code": -32602, "message": "Unknown thread" } }));
                    return;
                }
                self.server_request(id, &method, params, out);
            }
            (None, Some(method)) => self.notification(&method, params, out),
            (None, None) => {}
        }
    }

    fn on_closed(&mut self, out: &mut Out) {
        let failure = self.turn.is_some().then(|| {
            let failure = self
                .turn
                .as_ref()
                .and_then(|turn| turn.failure)
                .unwrap_or(FailureKind::Crashed);
            self.finish_turn(TurnOutcome::Failed(failure), out);
            failure
        });
        out.events.push(AgentEvent::Exited { failure });
    }
}

impl CodexProtocol {
    fn is_current_turn(&self, id: &str) -> bool {
        !self.completed_turns.contains(id)
            && self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.id.as_deref().is_none_or(|current| current == id))
    }

    /// News from a subagent's thread: only whether it works.
    fn subagent(&mut self, method: &str, params: &Value) {
        let item = &params["item"];
        let command = (item["type"] == "commandExecution")
            .then(|| item["id"].as_str())
            .flatten();
        let (id, runs) = match method {
            "turn/started" => (params["threadId"].as_str(), true),
            "turn/completed" => (params["threadId"].as_str(), false),
            "item/started" => (command, true),
            "item/completed" => (command, false),
            _ => return,
        };
        let Some(id) = id else { return };
        if runs {
            self.running.insert(id.to_owned());
        } else {
            self.running.remove(id);
        }
    }

    fn notification(&mut self, method: &str, params: &Value, out: &mut Out) {
        if params["threadId"]
            .as_str()
            .is_some_and(|thread| Some(thread) != self.thread.as_deref())
        {
            // Its own can start a turn before the start is done.
            if self.named.as_deref() != params["threadId"].as_str() {
                self.subagent(method, params);
            }
            return;
        }
        if (params["item"]["type"] == "contextCompaction" || method == "thread/compacted")
            && params["turnId"]
                .as_str()
                .is_some_and(|id| !self.is_current_turn(id))
        {
            return;
        }
        let item_id = params["itemId"].as_str().map(String::from);
        match method {
            "turn/started" => {
                let Some(id) = params["turn"]["id"].as_str() else {
                    return;
                };
                if self.completed_turns.contains(id) {
                    return;
                }
                if self.turn.is_none() {
                    // Nothing was sent: the CLI started this turn itself.
                    self.turn = Some(Turn::default());
                    out.events.push(AgentEvent::TurnStarted {
                        origin: TurnOrigin::Autonomous(WakeReason::Unknown),
                    });
                }
                self.turn_started(id);
                if let Some(compaction) = self.compaction {
                    self.accept(compaction, out);
                }
            }
            "item/started" => self.item_started(&params["item"], out),
            "item/completed" => self.item_completed(&params["item"], out),
            "item/agentMessage/delta" => {
                if let Some(delta) = params["delta"].as_str() {
                    out.events.push(AgentEvent::TextDelta {
                        item: item_id,
                        text: delta.to_owned(),
                    });
                }
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                if let Some(id) = &item_id {
                    self.streamed_reasoning.insert(id.clone());
                }
                if let Some(delta) = params["delta"].as_str() {
                    let part = item_id
                        .clone()
                        .map(|id| (id, params["summaryIndex"].as_u64().unwrap_or_default()));
                    let next = self.reasoning_part.is_some() && self.reasoning_part != part;
                    self.reasoning_part = part;
                    out.events.push(AgentEvent::ThinkingDelta {
                        item: item_id,
                        text: format!("{}{delta}", if next { "\n" } else { "" }),
                    });
                }
            }
            "item/commandExecution/outputDelta" => {
                if let (Some(call), Some(delta)) = (item_id, params["delta"].as_str()) {
                    out.events.push(AgentEvent::ToolOutput {
                        call,
                        text: delta.to_owned(),
                    });
                }
            }
            "turn/plan/updated" => {
                let steps: Vec<PlanStep> = params["plan"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|step| {
                        let status = match step["status"].as_str()? {
                            "completed" => StepStatus::Completed,
                            "inProgress" | "in_progress" => StepStatus::InProgress,
                            _ => StepStatus::Pending,
                        };
                        Some(PlanStep {
                            text: step["step"].as_str()?.to_owned(),
                            status,
                        })
                    })
                    .collect();
                if let Some(turn) = &mut self.turn {
                    turn.steps.listed(&steps);
                }
                out.events.push(AgentEvent::PlanUpdated { steps });
            }
            "thread/tokenUsage/updated" => {
                let Some(reported_turn) = params["turnId"].as_str() else {
                    return;
                };
                if !self.is_current_turn(reported_turn) {
                    return;
                }
                let usage = &params["tokenUsage"];
                let last = &usage["last"];
                let sample = Usage {
                    input_tokens: last["inputTokens"].as_u64(),
                    output_tokens: last["outputTokens"].as_u64(),
                    cache_read_tokens: last["cachedInputTokens"].as_u64(),
                    cache_write_tokens: None,
                    context_tokens: last["totalTokens"].as_u64(),
                    context_window: usage["modelContextWindow"].as_u64(),
                    cost_usd: None,
                    tokens_per_second: None,
                };
                if let Some((_, after_compaction)) = self
                    .turn
                    .as_mut()
                    .and_then(|t| t.context_compaction.as_mut())
                {
                    *after_compaction = Some(sample);
                } else {
                    out.events.push(AgentEvent::Usage(sample));
                }
            }
            "account/rateLimits/updated" => {
                self.rate_limits_said(&params["rateLimits"], out);
            }
            "error" => {
                if params["willRetry"] == true {
                    if self.turn.is_some() {
                        out.events.push(AgentEvent::Retrying {
                            cause: retry_cause(&params["error"]),
                        });
                    }
                } else if let Some(turn) = &mut self.turn {
                    match usage_limit(&params["error"]) {
                        Some(resets_at) => turn.usage_limit = Some(resets_at),
                        None => turn.failure = Some(failure_kind(&params["error"])),
                    }
                }
            }
            "turn/completed" => self.turn_completed(params, out),
            "thread/compacted" => {
                // A legacy notification marks the boundary immediately, so
                // usage arriving after it belongs to the compacted context.
                if let Some(turn) = &mut self.turn
                    && !turn.saw_compaction_item
                    && !turn.legacy_compaction
                {
                    turn.legacy_compaction = true;
                    self.compacted(out);
                }
            }
            "serverRequest/resolved" => {
                let key = self.request_key(&params["requestId"]);
                if self.requests.remove(&key).is_some() {
                    out.events
                        .push(AgentEvent::RequestResolved { id: RequestId(key) });
                }
            }
            _ => {}
        }
    }
}

/// Name and input of a tool item, as the activity panel shows it.
fn tool_view(item: &Value) -> (String, Value) {
    match item["type"].as_str().unwrap_or_default() {
        "commandExecution" => (
            "shell".into(),
            json!({ "command": item["command"], "cwd": item["cwd"] }),
        ),
        "fileChange" => ("edit".into(), json!({ "changes": item["changes"] })),
        "mcpToolCall" => (
            format!(
                "mcp__{}__{}",
                item["server"].as_str().unwrap_or_default(),
                item["tool"].as_str().unwrap_or_default()
            ),
            item["arguments"].clone(),
        ),
        "webSearch" => ("web_search".into(), json!({ "query": item["query"] })),
        other => (other.to_owned(), item.clone()),
    }
}

/// Whether `tool` (as `mcp__<server>__<tool>`) is the gateway's
/// `run_outside_sandbox`, `run_with_hosts` or `run_with_ports`.
pub(crate) fn widens_sandbox(tool: &str) -> bool {
    use crate::launch::{
        GATEWAY_SERVER, RUN_OUTSIDE_TOOL, RUN_WITH_HOSTS_TOOL, RUN_WITH_PORTS_TOOL,
    };
    matches!(
        tool.strip_prefix(&format!("mcp__{GATEWAY_SERVER}__")),
        Some(RUN_OUTSIDE_TOOL | RUN_WITH_HOSTS_TOOL | RUN_WITH_PORTS_TOOL)
    )
}

/// An MCP tool approval (`mcp_tool_call` elicitation). Other elicitations
/// (forms an upstream server asks for) are refused for now.
fn mcp_tool(params: &Value) -> Option<(String, Value)> {
    let meta = &params["_meta"];
    if meta["codex_approval_kind"] != "mcp_tool_call" {
        return None;
    }
    let server = params["serverName"].as_str()?;
    let tool = meta["tool_name"].as_str()?;
    Some((
        format!("mcp__{server}__{tool}"),
        meta["tool_params"].clone(),
    ))
}

fn questions(value: &Value) -> Option<Vec<Question>> {
    let questions: Vec<Question> = value
        .as_array()?
        .iter()
        .map(|question| {
            Some(Question {
                id: question["id"].as_str()?.to_owned(),
                prompt: question["question"]
                    .as_str()
                    .or_else(|| question["header"].as_str())?
                    .to_owned(),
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
                multiple: false,
                free_text: question["isOther"] == true || question["options"].is_null(),
            })
        })
        .collect::<Option<_>>()?;
    (!questions.is_empty()).then_some(questions)
}

/// `Some(resets_at)` when the error is a usage limit. Only a typed usage
/// error counts; HTTP 429 alone doesn't.
fn usage_limit(error: &Value) -> Option<Option<u64>> {
    let data = if error["data"].is_object() {
        &error["data"]
    } else {
        error
    };
    let info = &data["codexErrorInfo"];
    let typed = info == "usageLimitExceeded"
        || info.get("usageLimitExceeded").is_some()
        || data["type"] == "usage_limit_reached"
        || data["code"] == "usage_limit_reached";
    typed.then(|| {
        data["resetsAt"]
            .as_u64()
            .or_else(|| info["usageLimitExceeded"]["resetsAt"].as_u64())
    })
}

/// A lost connection names no HTTP status.
fn retry_cause(error: &Value) -> RetryCause {
    let info = &error["codexErrorInfo"];
    let lost = [
        "httpConnectionFailed",
        "responseStreamConnectionFailed",
        "responseStreamDisconnected",
    ]
    .iter()
    .any(|kind| {
        info == *kind
            || info
                .get(kind)
                .is_some_and(|i| i["httpStatusCode"].is_null())
    });
    if lost {
        RetryCause::Network
    } else {
        RetryCause::Provider
    }
}

fn failure_kind(error: &Value) -> FailureKind {
    let info = &error["codexErrorInfo"];
    if info == "unauthorized" {
        FailureKind::SignedOut
    } else if retry_cause(error) == RetryCause::Network {
        FailureKind::Offline
    } else {
        FailureKind::Provider
    }
}

/// One event per window. `limitId` says whose they are: the account's, or
/// those of a single model.
fn rate_limits(snapshot: &Value) -> impl Iterator<Item = RateLimit> + '_ {
    let model = snapshot["limitId"]
        .as_str()
        .filter(|id| *id != "codex")
        .map(|id| snapshot["limitName"].as_str().unwrap_or(id));
    ["primary", "secondary"]
        .into_iter()
        .filter(|name| snapshot[*name].is_object())
        .map(move |name| {
            let window = &snapshot[name];
            let resets_at = window["resetsAt"].as_u64();
            let length = window["windowDurationMins"]
                .as_u64()
                .filter(|minutes| *minutes > 0)
                .map(|minutes| minutes.saturating_mul(60));
            // By length, not by place: an account with only a weekly limit
            // has it first.
            let used = window["usedPercent"]
                .as_f64()
                .and_then(|percent| match (model, length) {
                    (Some(model), _) => UsageLimit::of_model(model, percent, resets_at, length),
                    (None, Some(length)) => UsageLimit::window(length, percent, resets_at),
                    (None, None) => {
                        let name = snapshot["limitName"].as_str().unwrap_or(match name {
                            "primary" => "First limit",
                            _ => "Second limit",
                        });
                        UsageLimit::named(name, percent, resets_at)
                    }
                });
            RateLimit {
                window: Some(name.to_owned()),
                rejected: false,
                resets_at,
                limits: used.into_iter().collect(),
            }
        })
}

#[cfg(test)]
mod tests {
    use aitvaras_model::WEEK;

    use super::*;

    fn limits(rate_limits_frame: Value) -> UsageLimits {
        rate_limits(&rate_limits_frame).fold(UsageLimits::default(), |all, limit| {
            all.updated(limit.limits, 0)
        })
    }

    #[test]
    fn usage_windows_go_by_their_length() {
        let weekly_first = json!({
            "limitId": "codex",
            "primary": { "usedPercent": 63, "windowDurationMins": 10_080, "resetsAt": 5 },
            "secondary": null,
        });
        assert_eq!(
            limits(weekly_first),
            UsageLimit::window(WEEK, 63.0, Some(5))
                .into_iter()
                .collect()
        );
        let odd = json!({
            "primary": { "usedPercent": 5, "windowDurationMins": 4320, "resetsAt": 5 },
            "secondary": { "usedPercent": 6 },
        });
        let titles: Vec<_> = limits(odd).limits.iter().map(UsageLimit::title).collect();
        assert_eq!(titles, ["3 days", "Second limit"]);
        let garbage = json!({
            "limitId": 7,
            "primary": { "usedPercent": "much", "windowDurationMins": 300 },
            "secondary": "none",
        });
        assert!(limits(garbage).is_empty());
    }

    #[test]
    fn a_single_models_limits_are_its_own() {
        let mut model = json!({
            "limitId": "codex_other",
            "limitName": "Spark",
            "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": 5 },
        });
        assert_eq!(limits(model.clone()).limits[0].title(), "Spark, 5 hours");
        model["limitName"] = Value::Null;
        assert_eq!(
            limits(model).limits[0].model.as_deref(),
            Some("codex_other")
        );
    }

    /// The error itself seldom says which limit it was.
    #[test]
    fn a_stop_names_the_limit_that_is_used_up() {
        let stopped = |weekly: u8| {
            let mut protocol = CodexProtocol::default();
            let mut out = Out::default();
            protocol.turn = Some(Turn::default());
            protocol.on_frame(
                json!({ "method": "account/rateLimits/updated", "params": { "rateLimits": {
                    "limitId": "codex",
                    "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": 4_000_000_050_u64 },
                    "secondary": { "usedPercent": weekly, "windowDurationMins": 10_080, "resetsAt": 4_000_000_090_u64 },
                } } }),
                &mut out,
            );
            protocol.on_frame(
                json!({ "method": "turn/completed", "params": { "turn": {
                    "status": "failed", "error": { "codexErrorInfo": "usageLimitExceeded" },
                } } }),
                &mut out,
            );
            out.events.into_iter().find_map(|event| match event {
                AgentEvent::TurnEnded { outcome, .. } => Some(outcome),
                _ => None,
            })
        };
        assert_eq!(
            stopped(40),
            Some(TurnOutcome::UsageLimit {
                resets_at: Some(4_000_000_050),
                limit: Some("5-hour limit".into())
            })
        );
        assert_eq!(
            stopped(100),
            Some(TurnOutcome::UsageLimit {
                resets_at: None,
                limit: None
            }),
            "either could be it"
        );
    }

    /// #683, with Codex's own word for a progress note.
    #[test]
    fn an_answer_before_a_saved_memory_is_the_answer() {
        for (phase, tool, without) in [
            (json!("final_answer"), "aitvaras_memory_save", false),
            (Value::Null, "aitvaras_memory_update", false),
            (json!("commentary"), "aitvaras_memory_save", true),
            (Value::Null, "aitvaras_memory_find", true),
        ] {
            let mut protocol = CodexProtocol {
                turn: Some(Turn::default()),
                ..CodexProtocol::default()
            };
            let mut out = Out::default();
            let says =
                json!({ "id": "a", "type": "agentMessage", "text": "Done.", "phase": phase });
            protocol.item_completed(&says, &mut out);
            let call = json!({ "id": "b", "type": "mcpToolCall", "server": "aitvaras",
                "tool": tool, "arguments": {}, "status": "completed" });
            protocol.item_completed(&call, &mut out);
            assert_eq!(protocol.turn.unwrap().after_tool, without, "{tool} {phase}");
        }
    }

    #[test]
    fn a_plan_that_fell_behind_is_reminded_of_without_a_turn() {
        let mut protocol = CodexProtocol {
            thread: Some("t".into()),
            turn: Some(Turn::default()),
            ..Default::default()
        };
        let mut calls = 0;
        let mut act = |protocol: &mut CodexProtocol, actions: u32| {
            let mut out = Out::default();
            for _ in 0..actions {
                calls += 1;
                protocol.on_frame(
                    json!({ "method": "item/started", "params": { "threadId": "t", "item": {
                        "type": "commandExecution", "id": format!("c{calls}"), "command": "ls",
                    } } }),
                    &mut out,
                );
            }
            out.frames
        };
        assert!(act(&mut protocol, 30).is_empty(), "it has no plan");
        let plan = json!({ "method": "turn/plan/updated", "params": { "threadId": "t", "plan": [
            { "step": "Read", "status": "inProgress" },
        ] } });
        protocol.on_frame(plan, &mut Out::default());
        assert!(act(&mut protocol, 9).is_empty());
        let sent = act(&mut protocol, 1);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["method"], "thread/inject_items");
        assert_eq!(sent[0]["params"]["threadId"], "t");
        for answer in [
            json!({ "result": {} }),
            json!({ "error": { "code": -32601 } }),
        ] {
            let mut answer = answer;
            answer["id"] = sent[0]["id"].clone();
            let mut out = Out::default();
            protocol.on_frame(answer, &mut out);
            assert!(out.events.is_empty() && out.responses.is_empty());
        }
    }

    #[test]
    fn a_stop_that_names_no_reset_asks_for_new_figures() {
        let asks = |error: Value| {
            let mut protocol = CodexProtocol {
                turn: Some(Turn::default()),
                ..Default::default()
            };
            let mut out = Out::default();
            protocol.on_frame(
                json!({ "method": "turn/completed", "params": { "turn": {
                    "status": "failed", "error": error,
                } } }),
                &mut out,
            );
            (protocol, out)
        };
        let (_, named) = asks(json!({
            "codexErrorInfo": "usageLimitExceeded", "data": null, "resetsAt": 5,
        }));
        assert!(named.frames.is_empty());
        let (_, other) = asks(json!({ "codexErrorInfo": "serverOverloaded" }));
        assert!(other.frames.is_empty());
        let (mut protocol, out) = asks(json!({ "codexErrorInfo": "usageLimitExceeded" }));
        assert_eq!(out.frames.len(), 1);
        assert_eq!(out.frames[0]["method"], "account/rateLimits/read");
        let mut heard = |answer: Value| {
            let mut frame = answer;
            frame["id"] = out.frames[0]["id"].clone();
            let mut out = Out::default();
            protocol.on_frame(frame, &mut out);
            assert!(out.responses.is_empty());
            let titles: Vec<String> = out
                .events
                .into_iter()
                .filter_map(|event| match event {
                    AgentEvent::RateLimit(limit) => Some(limit.limits.limits[0].title()),
                    _ => None,
                })
                .collect();
            titles
        };
        let window = |minutes: u64| json!({ "usedPercent": 100, "windowDurationMins": minutes, "resetsAt": 5 });
        let account =
            json!({ "limitId": "codex", "primary": window(300), "secondary": window(10_080) });
        let spark = json!({ "limitId": "other", "limitName": "Spark", "primary": window(300) });
        assert_eq!(
            heard(json!({ "result": {
                "rateLimits": account, "rateLimitsByLimitId": { "codex": account, "other": spark },
            } })),
            ["5 hours", "Week", "Spark, 5 hours"]
        );
        let old = json!({ "result": { "rateLimits": account } });
        assert_eq!(heard(old), ["5 hours", "Week"]);
        for garbage in [
            json!({ "error": { "code": -32601, "message": "unknown" } }),
            json!({ "result": { "rateLimits": "soon", "rateLimitsByLimitId": [1] } }),
        ] {
            assert!(heard(garbage).is_empty());
        }
    }

    #[test]
    fn only_news_of_the_work_is_a_sign_of_life() {
        let is_sign = |frame: Value| CodexProtocol::default().is_sign(&frame);
        assert!(!is_sign(json!({ "id": 3, "result": {} })));
        let error = |retry: bool| json!({ "method": "error", "params": { "willRetry": retry } });
        assert!(!is_sign(error(true)));
        assert!(is_sign(error(false)));
        assert!(is_sign(json!({ "method": "item/started", "params": {} })));
        let is_answer = |method: &str, item: &str| {
            let params = json!({ "item": { "type": item } });
            CodexProtocol::default().is_answer(&json!({ "method": method, "params": params }))
        };
        assert!(is_answer("item/started", "reasoning"));
        assert!(is_answer("item/started", "commandExecution"));
        assert!(is_answer("item/agentMessage/delta", ""));
        assert!(!is_answer("item/started", "userMessage"));
        assert!(!is_answer("item/completed", "commandExecution"));
        assert!(!is_answer("turn/started", ""));
        // The CLI repeats it from its history when a thread is resumed.
        assert!(!is_answer("thread/tokenUsage/updated", ""));
        assert!(!is_answer("error", ""));
    }
}
