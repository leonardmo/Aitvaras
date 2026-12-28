//! Strict MCP (#123): a launch keeps only the gateway plus what its profile
//! allows, and reports where every loaded server comes from. The shapes are
//! the ones the CLIs returned in the live check (agent-capabilities.md).

use std::sync::Arc;

use aitvaras_agents::claude::{self, ClaudeAdapter};
use aitvaras_agents::codex::{self, CodexAdapter};
use aitvaras_agents::launch::{Gateway, LaunchSpec, LaunchToken, Profile};
use aitvaras_agents::{
    Agent, AgentEvent, McpOrigin, McpReach, McpServerInfo, PermissionPolicy, SessionStart,
};
use aitvaras_testkit::Sink;
use serde_json::{Value, json};

const PROJECT: &str = "/tmp/project";

fn gateway() -> Gateway {
    Gateway {
        helper: "/opt/aitvaras/aitvaras-mcp".into(),
        args: vec!["--socket".into(), "/tmp/gateway.sock".into()],
        token: LaunchToken::new("launch-token-0123"),
    }
}

fn spec(policy: PermissionPolicy, reach: McpReach) -> LaunchSpec {
    let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
    spec.policy = policy;
    spec.profile.mcp = reach;
    spec.gateway = Some(gateway());
    spec
}

// Claude Code

fn claude_sink() -> Arc<Sink> {
    Arc::new(Sink::new(|frame| {
        if frame["type"] != "control_request" {
            return vec![];
        }
        let response = match frame["request"]["subtype"].as_str() {
            Some("mcp_status") => json!({ "mcpServers": [
                { "name": "aitvaras", "status": "connected", "scope": "dynamic", "source": "dynamic" },
                { "name": "notes", "status": "connected", "scope": "dynamic", "source": "plugin" },
                { "name": "claude.ai Drive", "status": "connected", "scope": "claudeai" },
                { "name": "ide", "status": "connected", "scope": "dynamic" },
                { "name": "tracker", "status": "connected", "scope": "user" },
                { "name": "old", "status": "disabled", "scope": "user" },
            ] }),
            _ => json!({ "commands": [] }),
        };
        vec![json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": frame["request_id"], "response": response }
        })]
    }))
}

/// A chat asks for its usage limits at the start; a one-shot run, such as a
/// review of one call, never does.
#[tokio::test]
async fn only_a_chat_asks_for_its_limits() {
    for (one_shot, asked) in [(false, 1), (true, 0)] {
        let sink = claude_sink();
        let mut spec = LaunchSpec::new(PROJECT, Profile::default_home("default"));
        spec.one_shot = one_shot;
        let agent = ClaudeAdapter::launched(sink.clone(), &spec, None);
        agent.start(SessionStart::New).await.expect("start");
        agent.shutdown().await;
        let questions = sink
            .sent()
            .iter()
            .filter(|frame| frame["request"]["subtype"] == "get_usage")
            .count();
        assert_eq!(questions, asked);
    }
}

async fn claude_toggled(reach: McpReach) -> Vec<String> {
    let sink = claude_sink();
    let spec = spec(PermissionPolicy::Auto, reach);
    let agent = ClaudeAdapter::launched(sink.clone(), &spec, None);
    agent.start(SessionStart::New).await.expect("start");
    agent.shutdown().await;
    let sent = sink.sent();
    let status = sent
        .iter()
        .position(|frame| frame["request"]["subtype"] == "mcp_status")
        .expect("mcp_status");
    let toggles: Vec<&Value> = sent
        .iter()
        .filter(|frame| frame["request"]["subtype"] == "mcp_toggle")
        .collect();
    // Everything is switched off before the first turn can start.
    assert!(sent.iter().all(|frame| frame["type"] != "user"));
    assert!(sent.iter().skip(status + 1).all(|frame| {
        ["mcp_toggle", "get_usage"]
            .iter()
            .any(|subtype| frame["request"]["subtype"] == *subtype)
    }));
    toggles
        .iter()
        .map(|frame| {
            assert_eq!(frame["request"]["enabled"], false);
            frame["request"]["serverName"]
                .as_str()
                .expect("server name")
                .to_owned()
        })
        .collect()
}

/// `--strict-mcp-config` leaves plugin servers running; the adapter
/// switches them off, and connectors unless the profile allows them.
#[tokio::test(start_paused = true)]
async fn claude_switches_off_what_strict_mode_misses() {
    assert_eq!(
        claude_toggled(McpReach::default()).await,
        ["notes", "claude.ai Drive", "tracker"]
    );
    let connectors = McpReach {
        account_connectors: true,
        ..McpReach::default()
    };
    assert_eq!(claude_toggled(connectors).await, ["notes", "tracker"]);
    let sensitive = McpReach {
        cli_servers: true,
        ..McpReach::default()
    };
    assert_eq!(claude_toggled(sensitive).await, ["claude.ai Drive"]);
    let no_ide = McpReach {
        builtins_off: ["ide".to_owned()].into(),
        ..McpReach::default()
    };
    assert_eq!(
        claude_toggled(no_ide).await,
        ["notes", "claude.ai Drive", "ide", "tracker"]
    );
    assert_eq!(
        claude_toggled(McpReach::gateway_only()).await,
        ["notes", "claude.ai Drive", "ide", "tracker"]
    );
}

#[test]
fn claude_origins() {
    use claude::origin;
    assert_eq!(
        origin("aitvaras", Some("dynamic"), Some("dynamic")),
        McpOrigin::Aitvaras
    );
    // A plugin can't pass itself off as the gateway or a built-in.
    assert_eq!(
        origin("aitvaras", Some("dynamic"), Some("plugin")),
        McpOrigin::Cli
    );
    assert_eq!(origin("aitvaras", Some("user"), None), McpOrigin::Cli);
    assert_eq!(
        origin("ide", Some("dynamic"), Some("plugin")),
        McpOrigin::Cli
    );
    assert_eq!(origin("ide", None, None), McpOrigin::BuiltIn);
    assert_eq!(
        origin("claude.ai Mail", None, None),
        McpOrigin::AccountConnector
    );
    assert_eq!(origin("x", Some("managed"), None), McpOrigin::Cli);
    assert_eq!(origin("x", Some("something-new"), None), McpOrigin::Cli);
}

// Codex

fn codex_sink(config: Value) -> Arc<Sink> {
    Arc::new(Sink::new(move |frame| {
        let (Some(id), Some(method)) = (frame.get("id"), frame["method"].as_str()) else {
            return vec![];
        };
        let result = match method {
            "account/read" => json!({ "account": { "type": "chatgpt" } }),
            "config/read" => json!({ "config": config }),
            "thread/start" => json!({ "thread": { "id": "t1", "cliVersion": "0" }, "model": "m" }),
            "mcpServerStatus/list" => json!({ "data": [
                { "name": "aitvaras", "runtimeStatus": "connected", "pluginId": null },
                { "name": "codex_apps", "runtimeStatus": "connected", "pluginId": null },
                { "name": "computer", "runtimeStatus": "connected", "pluginId": "computer-use@openai-bundled" },
                { "name": "tracker", "runtimeStatus": "disabled", "pluginId": null },
            ] }),
            _ => json!({}),
        };
        vec![json!({ "id": id, "result": result })]
    }))
}

fn home_config() -> Value {
    json!({
        "mcp_servers": { "tracker": { "command": "x" }, "aitvaras": { "command": "stale" } },
        "plugins": {
            "computer-use@openai-bundled": { "enabled": true },
            "deploy@some-marketplace": { "enabled": true },
            "gone@some-marketplace": { "enabled": false },
        },
    })
}

async fn codex_start(spec: LaunchSpec) -> (Value, Vec<McpServerInfo>) {
    let sink = codex_sink(home_config());
    let agent = CodexAdapter::new(sink.clone(), spec);
    agent.start(SessionStart::New).await.expect("start");
    let mut setup = None;
    while let Some(event) = agent.next_event().await {
        if let AgentEvent::Setup(report) = event {
            setup = Some(report);
            break;
        }
    }
    agent.shutdown().await;
    let params = sink
        .sent()
        .into_iter()
        .find(|frame| frame["method"] == "thread/start")
        .expect("thread/start")["params"]
        .clone();
    (params["config"].clone(), setup.expect("setup").mcp_servers)
}

/// The thread's `mcp_servers` table replaces the launch's, so it repeats the
/// gateway entry; without it a home with servers of its own would drop the
/// gateway (seen live).
#[tokio::test(start_paused = true)]
async fn codex_thread_keeps_the_gateway_and_drops_the_rest() {
    let (config, servers) = codex_start(spec(PermissionPolicy::Auto, McpReach::default())).await;
    assert_eq!(
        config,
        json!({
            "mcp_servers": {
                "tracker": { "enabled": false },
                "aitvaras": {
                    "enabled": true,
                    "command": "/opt/aitvaras/aitvaras-mcp",
                    "args": ["--socket", "/tmp/gateway.sock"],
                    "env_vars": ["AITVARAS_MCP_TOKEN", "AITVARAS_MCP_PROXY"],
                    "tool_timeout_sec": 2073600,
                    "startup_timeout_sec": 90,
                    "default_tools_approval_mode": "approve",
                },
            },
            "plugins": { "deploy@some-marketplace": { "enabled": false } },
        })
    );
    assert!(!config.to_string().contains("launch-token-0123"));
    let origins: Vec<(&str, McpOrigin)> = servers
        .iter()
        .map(|server| (server.name.as_str(), server.origin))
        .collect();
    assert_eq!(
        origins,
        [
            ("aitvaras", McpOrigin::Aitvaras),
            ("codex_apps", McpOrigin::AccountConnector),
            ("computer", McpOrigin::BuiltIn),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn only_the_chats_title_and_steps_skip_the_clis_approval() {
    let mut launch = spec(PermissionPolicy::Ask, McpReach::default());
    launch.allow_chat_title = true;
    let codex_flags = codex::arguments(&launch);
    assert!(codex_flags.iter().any(|flag| {
        flag == "mcp_servers.aitvaras.tools.aitvaras_set_title.approval_mode=\"approve\""
    }));
    let claude_flags = claude::arguments(&launch, &SessionStart::New);
    assert!(claude_flags.windows(2).any(|pair| {
        pair == [
            "--allowedTools",
            "mcp__aitvaras__aitvaras_set_title,mcp__aitvaras__aitvaras_set_steps",
        ]
    }));
    // The Aitvaras chat has no step list.
    let mut locked = launch.clone();
    locked.policy = PermissionPolicy::Lockdown;
    let flags = claude::arguments(&locked, &SessionStart::New);
    assert!(!flags.iter().any(|flag| flag.contains("aitvaras_set_steps")));
    let (config, _) = codex_start(launch).await;
    assert_eq!(
        config["mcp_servers"]["aitvaras"]["tools"],
        json!({ "aitvaras_set_title": { "approval_mode": "approve" } })
    );
}

#[tokio::test(start_paused = true)]
async fn codex_reach_switches() {
    // Sensitive: the home's own servers and plugins stay on.
    let sensitive = McpReach {
        cli_servers: true,
        ..McpReach::default()
    };
    let (config, _) = codex_start(spec(PermissionPolicy::Auto, sensitive)).await;
    assert_eq!(config, Value::Null);
    // A built-in switched off by name.
    let no_computer = McpReach {
        builtins_off: ["computer-use".to_owned()].into(),
        ..McpReach::default()
    };
    let (config, _) = codex_start(spec(PermissionPolicy::Auto, no_computer)).await;
    assert_eq!(
        config["plugins"],
        json!({
            "computer-use@openai-bundled": { "enabled": false },
            "deploy@some-marketplace": { "enabled": false },
        })
    );
    // Lockdown: only the gateway, whatever the profile says.
    let everything = McpReach {
        cli_servers: true,
        account_connectors: true,
        ..McpReach::default()
    };
    let (config, _) = codex_start(spec(PermissionPolicy::Lockdown, everything)).await;
    assert_eq!(
        config["mcp_servers"]["tracker"],
        json!({ "enabled": false })
    );
    assert_eq!(
        config["plugins"]["computer-use@openai-bundled"],
        json!({ "enabled": false })
    );
}

/// Only the gateway may use its name (#238): without one in the launch, a
/// server the user configured as `aitvaras` is one of the home's own.
#[tokio::test(start_paused = true)]
async fn codex_drops_a_home_server_with_the_gateways_name_without_a_gateway() {
    let mut without = spec(PermissionPolicy::Auto, McpReach::default());
    without.gateway = None;
    // A one-shot run gets no gateway entry, even if the launch has one.
    let mut one_shot = spec(PermissionPolicy::Auto, McpReach::default());
    one_shot.one_shot = true;
    let mut lockdown = spec(
        PermissionPolicy::Lockdown,
        McpReach {
            cli_servers: true,
            ..McpReach::default()
        },
    );
    lockdown.gateway = None;
    for launch in [without, one_shot, lockdown] {
        let (config, servers) = codex_start(launch).await;
        assert_eq!(
            config["mcp_servers"],
            json!({
                "tracker": { "enabled": false },
                "aitvaras": { "enabled": false },
            })
        );
        // If Codex reports it as running anyway, it isn't shown as ours.
        assert_eq!(servers[0].name, "aitvaras");
        assert_eq!(servers[0].origin, McpOrigin::Cli);
    }
}

/// A server the home itself calls `aitvaras` and has switched off doesn't
/// switch the gateway off: Codex merges the two (#390).
#[test]
fn codex_switches_the_gateway_on_whatever_the_home_says() {
    let args = codex::arguments(&spec(PermissionPolicy::Auto, McpReach::default()));
    assert!(
        args.iter()
            .any(|arg| arg == "mcp_servers.aitvaras.enabled=true"),
        "{args:?}"
    );
}

#[test]
fn codex_origins() {
    use codex::origin;
    assert_eq!(origin("aitvaras", None), McpOrigin::Aitvaras);
    assert_eq!(origin("codex_apps", None), McpOrigin::AccountConnector);
    assert_eq!(
        origin("aitvaras", Some("aitvaras@some-marketplace")),
        McpOrigin::Cli
    );
    assert_eq!(
        origin("x", Some("documents@openai-primary-runtime")),
        McpOrigin::BuiltIn
    );
    assert_eq!(origin("x", Some("no-marketplace")), McpOrigin::Cli);
    assert_eq!(origin("tracker", None), McpOrigin::Cli);
}
