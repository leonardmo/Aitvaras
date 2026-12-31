//! Launch arguments and the child environment.

use std::path::{Path, PathBuf};

use aitvaras_agents::launch::{
    Gateway, LaunchSpec, LaunchToken, McpReach, Profile, TOKEN_ENV, child_env, locate,
};
use aitvaras_agents::{AgentKind, PermissionPolicy, SessionStart, claude, codex};
use serde_json::{Value, json};

const TOKEN: &str = "launch-token-0123";

fn spec(policy: PermissionPolicy) -> LaunchSpec {
    let mut spec = LaunchSpec::new("/tmp/project", Profile::default_home("default"));
    spec.policy = policy;
    spec.gateway = Some(Gateway {
        helper: "/opt/aitvaras/aitvaras-mcp".into(),
        args: vec!["--socket".into(), "/tmp/gateway.sock".into()],
        token: LaunchToken::new(TOKEN),
    });
    spec
}

fn with_reach(policy: PermissionPolicy, reach: McpReach) -> LaunchSpec {
    let mut spec = spec(policy);
    spec.profile.mcp = reach;
    spec
}

fn value_after(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
}

fn has_pair(args: &[String], flag: &str, value: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == flag && pair[1] == value)
}

/// #91: no preset drops project instructions, skills, commands or MCP. Only
/// lockdown and one-shot runs change the setting sources.
#[test]
fn claude_presets_keep_project_setup() {
    for policy in [
        PermissionPolicy::Auto,
        PermissionPolicy::FullAccess,
        PermissionPolicy::Plan,
    ] {
        let args = claude::arguments(&spec(policy), &SessionStart::New);
        assert!(
            !args
                .iter()
                .any(|a| a == "--setting-sources" || a == "--restricted" || a == "--tools"),
            "{policy:?}: {args:?}"
        );
        assert!(
            !args.iter().any(|a| a == "--disable-slash-commands"),
            "{policy:?}"
        );
        assert!(args.iter().any(|a| a == "--mcp-config"), "{policy:?}");
    }
}

#[test]
fn claude_is_strict_about_mcp_servers() {
    for policy in [
        PermissionPolicy::Auto,
        PermissionPolicy::FullAccess,
        PermissionPolicy::Plan,
        PermissionPolicy::Lockdown,
    ] {
        assert!(
            claude::arguments(&spec(policy), &SessionStart::New)
                .iter()
                .any(|a| a == "--strict-mcp-config")
        );
    }
    let mut none = spec(PermissionPolicy::Auto);
    none.gateway = None;
    let args = claude::arguments(&none, &SessionStart::New);
    assert!(args.iter().any(|a| a == "--strict-mcp-config"));
    assert!(!args.iter().any(|a| a == "--mcp-config"));
}

/// Each launch's MCP config has exactly the gateway entry, and no secret.
#[test]
fn claude_mcp_config_is_only_the_gateway() {
    let args = claude::arguments(&spec(PermissionPolicy::Auto), &SessionStart::New);
    let config: Value = serde_json::from_str(&value_after(&args, "--mcp-config").unwrap()).unwrap();
    assert_eq!(
        config,
        json!({ "mcpServers": { "aitvaras": {
            "type": "stdio",
            "command": "/opt/aitvaras/aitvaras-mcp",
            "args": ["--socket", "/tmp/gateway.sock"],
            // 24 days, for silent calls too: a card may wait that long. It
            // has to fit a 32-bit timer.
            "timeout": 2_073_600_000_u32,
        } } })
    );
}

/// The Sensitive setting loads the CLI's own servers; lockdown and
/// one-shot runs stay strict whatever the profile says.
#[test]
fn claude_sensitive_profile_drops_strict_except_in_lockdown() {
    let sensitive = McpReach {
        cli_servers: true,
        ..McpReach::default()
    };
    let args = claude::arguments(
        &with_reach(PermissionPolicy::Auto, sensitive.clone()),
        &SessionStart::New,
    );
    assert!(!args.iter().any(|a| a == "--strict-mcp-config"));
    let args = claude::arguments(
        &with_reach(PermissionPolicy::Lockdown, sensitive.clone()),
        &SessionStart::New,
    );
    assert!(args.iter().any(|a| a == "--strict-mcp-config"));
    let mut one_shot = with_reach(PermissionPolicy::Auto, sensitive);
    one_shot.one_shot = true;
    let args = claude::arguments(&one_shot, &SessionStart::New);
    assert!(args.iter().any(|a| a == "--strict-mcp-config"));
}

/// The token reaches the helper through the environment only.
#[test]
fn the_token_is_never_on_a_command_line() {
    for policy in [PermissionPolicy::Auto, PermissionPolicy::Lockdown] {
        let spec = spec(policy);
        let claude_args = claude::arguments(&spec, &SessionStart::New);
        let codex_args = codex::arguments(&spec);
        for arg in claude_args.iter().chain(&codex_args) {
            assert!(!arg.contains(TOKEN), "{arg}");
        }
    }
    assert_eq!(
        format!("{:?}", spec(PermissionPolicy::Auto).gateway.unwrap().token),
        "LaunchToken(…)"
    );
}

#[test]
fn claude_permission_modes() {
    for (policy, mode) in [
        // Never acceptEdits or bypassPermissions: the mode lives only in
        // Aitvaras and can change during a turn (D14).
        (PermissionPolicy::Ask, "default"),
        (PermissionPolicy::Auto, "default"),
        (PermissionPolicy::FullAccess, "default"),
        (PermissionPolicy::Plan, "plan"),
        (PermissionPolicy::Lockdown, "default"),
    ] {
        assert!(has_pair(
            &claude::arguments(&spec(policy), &SessionStart::New),
            "--permission-mode",
            mode
        ));
    }
}

#[test]
fn claude_lockdown_and_one_shot() {
    let args = claude::arguments(&spec(PermissionPolicy::Lockdown), &SessionStart::New);
    assert!(has_pair(&args, "--tools", "WebSearch"));
    assert!(args.iter().any(|a| a == "--restricted"));
    let mut one_shot = spec(PermissionPolicy::Auto);
    one_shot.one_shot = true;
    let args = claude::arguments(&one_shot, &SessionStart::New);
    assert!(has_pair(&args, "--tools", ""));
    assert!(!args.iter().any(|a| a == "--mcp-config"));
}

#[test]
fn claude_resume_fork_and_hook_points() {
    let mut spec = spec(PermissionPolicy::Auto);
    spec.instructions = Some("The chat renders Markdown.".into());
    spec.model = Some("haiku".into());
    spec.effort = Some("low".into());
    let args = claude::arguments(
        &spec,
        &SessionStart::Resume {
            session: "s1".into(),
        },
    );
    assert!(has_pair(&args, "--resume", "s1"));
    assert!(has_pair(
        &args,
        "--append-system-prompt",
        "The chat renders Markdown."
    ));
    assert!(has_pair(&args, "--model", "haiku") && has_pair(&args, "--effort", "low"));
    let args = claude::arguments(
        &spec,
        &SessionStart::Fork {
            session: "s1".into(),
            at: Some("m3".into()),
        },
    );
    assert!(has_pair(&args, "--resume", "s1") && args.iter().any(|a| a == "--fork-session"));
    assert!(has_pair(&args, "--resume-session-at", "m3"));
}

/// "Web access" off takes both CLIs' own web tools away in every mode. On,
/// Claude Code's page tool still goes where Aitvaras's replaces it (D36).
#[test]
fn web_access_decides_on_the_clis_own_web_tools() {
    let denied = |spec: &LaunchSpec| {
        let args = claude::arguments(spec, &SessionStart::New);
        let settings: Value =
            serde_json::from_str(&value_after(&args, "--settings").unwrap()).unwrap();
        let denied = settings["permissions"]["deny"].as_array().cloned();
        let names = denied.unwrap_or_default();
        names
            .iter()
            .filter_map(|name| name.as_str())
            .filter(|name| name.starts_with("Web"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    for policy in [
        PermissionPolicy::Ask,
        PermissionPolicy::Auto,
        PermissionPolicy::FullAccess,
        PermissionPolicy::Lockdown,
    ] {
        let mut spec = spec(policy);
        let replaced = policy != PermissionPolicy::Lockdown;
        assert_eq!(
            denied(&spec),
            ["WebFetch"][..usize::from(replaced)],
            "{policy:?}"
        );
        assert!(!has_pair(
            &codex::arguments(&spec),
            "-c",
            "web_search=\"disabled\""
        ));
        spec.web = false;
        assert_eq!(denied(&spec), ["WebSearch", "WebFetch"], "{policy:?}");
        let args = claude::arguments(&spec, &SessionStart::New);
        assert_ne!(value_after(&args, "--tools").as_deref(), Some("WebSearch"));
        let args = codex::arguments(&spec);
        assert!(
            has_pair(&args, "-c", "web_search=\"disabled\""),
            "{policy:?}"
        );
        assert!(!has_pair(&args, "-c", "web_search=\"live\""), "{policy:?}");
    }
    // Without the gateway there is nothing in its place.
    let mut alone = spec(PermissionPolicy::Auto);
    alone.gateway = None;
    assert!(denied(&alone).is_empty());
}

#[test]
fn codex_arguments() {
    let args = codex::arguments(&spec(PermissionPolicy::Auto));
    assert_eq!(args.last().map(String::as_str), Some("app-server"));
    for expected in [
        "mcp_servers.aitvaras.command=\"/opt/aitvaras/aitvaras-mcp\"",
        "mcp_servers.aitvaras.args=[\"--socket\",\"/tmp/gateway.sock\"]",
        "mcp_servers.aitvaras.env_vars=[\"AITVARAS_MCP_TOKEN\",\"AITVARAS_MCP_PROXY\"]",
        "mcp_servers.aitvaras.tool_timeout_sec=2073600",
    ] {
        assert!(has_pair(&args, "-c", expected), "{expected}: {args:?}");
    }
    // Commands keep the launch's own `PATH` in the sandbox only (#400).
    assert!(has_pair(&args, "-c", "allow_login_shell=false"));
    let mut full = spec(PermissionPolicy::FullAccess);
    full.unsandboxed = true;
    let outside = codex::arguments(&full);
    assert!(!outside.iter().any(|a| a.starts_with("allow_login_shell")));
    // Codex's apps are account connectors: off by default.
    assert!(has_pair(&args, "-c", "features.apps=false"));
    assert!(!args.iter().any(|a| a.starts_with("features.shell")));
    let args = codex::arguments(&spec(PermissionPolicy::Lockdown));
    assert!(has_pair(&args, "-c", "features.shell_tool=false"));
    assert!(has_pair(&args, "-c", "web_search=\"live\""));
    let connectors = McpReach {
        account_connectors: true,
        ..McpReach::default()
    };
    let args = codex::arguments(&with_reach(PermissionPolicy::Auto, connectors.clone()));
    assert!(has_pair(&args, "-c", "features.apps=true"));
    let args = codex::arguments(&with_reach(PermissionPolicy::Lockdown, connectors));
    assert!(has_pair(&args, "-c", "features.apps=false"));
    let mut none = spec(PermissionPolicy::Auto);
    none.gateway = None;
    assert!(
        !codex::arguments(&none)
            .iter()
            .any(|a| a.starts_with("mcp_servers"))
    );
}

#[test]
fn child_environment_drops_keys_and_overrides() {
    let parent: Vec<(String, String)> = [
        ("PATH", "/usr/bin"),
        ("HOME", "/home/user"),
        ("LC_ALL", "C"),
        ("ANTHROPIC_API_KEY", "secret"),
        ("OPENAI_API_KEY", "secret"),
        ("ANTHROPIC_BASE_URL", "http://proxy.invalid"),
        ("CLAUDE_CONFIG_DIR", "/elsewhere"),
        ("SOMETHING_ELSE", "x"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .into();
    let mut launch = spec(PermissionPolicy::Auto);
    launch.profile = Profile {
        name: "second".into(),
        home: Some(PathBuf::from("/home/user/.claude-second")),
        env: vec![],
        mcp: McpReach::default(),
    };
    let env = child_env(AgentKind::Claude, &parent, &launch);
    let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        [
            "AITVARAS_MCP_PROXY",
            "AITVARAS_MCP_TOKEN",
            "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
            "CLAUDE_CONFIG_DIR",
            "DISABLE_AUTOUPDATER",
            "DISABLE_UPDATES",
            "ENABLE_CLAUDEAI_MCP_SERVERS",
            "HOME",
            "LC_ALL",
            "MCP_TIMEOUT",
            "MCP_TOOL_TIMEOUT",
            "PATH"
        ]
    );
    assert!(env.contains(&(TOKEN_ENV.into(), TOKEN.into())));
    assert!(env.contains(&("ENABLE_CLAUDEAI_MCP_SERVERS".into(), "false".into())));
    assert!(env.contains(&("MCP_TOOL_TIMEOUT".into(), "2073600000".into())));
    assert!(env.contains(&(
        "CLAUDE_CONFIG_DIR".into(),
        "/home/user/.claude-second".into()
    )));
    // A profile's own variables are the only way in.
    launch.profile = Profile {
        name: "api".into(),
        home: None,
        env: vec![
            ("ANTHROPIC_BASE_URL".into(), "http://gw.invalid".into()),
            (TOKEN_ENV.into(), "forged".into()),
        ],
        mcp: McpReach::default(),
    };
    let env = child_env(AgentKind::Codex, &parent, &launch);
    assert!(env.contains(&("ANTHROPIC_BASE_URL".into(), "http://gw.invalid".into())));
    assert!(!env.iter().any(|(k, _)| k == "CLAUDE_CONFIG_DIR"));
    // Without a home of its own, Codex gets Aitvaras's folder, never the
    // user's `~/.codex` (D13).
    assert!(
        env.iter()
            .filter(|(k, _)| k == "CODEX_HOME")
            .all(|(_, v)| v.ends_with(".aitvaras/codex"))
    );
    // A profile variable can't replace the launch's token.
    let tokens: Vec<&str> = env
        .iter()
        .filter(|(k, _)| k == TOKEN_ENV)
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(tokens, [TOKEN]);
    // Claude-only settings stay out of Codex.
    assert!(!env.iter().any(|(k, _)| k == "ENABLE_CLAUDEAI_MCP_SERVERS"));
    // Account connectors switched on: Claude gets no override.
    launch.profile.mcp.account_connectors = true;
    let env = child_env(AgentKind::Claude, &parent, &launch);
    assert!(!env.iter().any(|(k, _)| k == "ENABLE_CLAUDEAI_MCP_SERVERS"));
    // Without a gateway there is no token.
    launch.gateway = None;
    let env = child_env(AgentKind::Claude, &parent, &launch);
    assert!(!env.iter().any(|(k, _)| k == TOKEN_ENV));
}

#[test]
fn locate_prefers_path_then_bundles() {
    let only = |wanted: &'static str| move |path: &Path| path == Path::new(wanted);
    assert_eq!(
        locate(
            AgentKind::Codex,
            Some("/x/bin:/y/bin"),
            None,
            &only("/y/bin/codex")
        ),
        Some(PathBuf::from("/y/bin/codex"))
    );
    let bundled =
        "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex";
    assert_eq!(
        locate(AgentKind::Codex, None, None, &only(bundled)),
        Some(PathBuf::from(bundled))
    );
    assert_eq!(locate(AgentKind::Claude, None, None, &only(bundled)), None);
    assert_eq!(
        locate(
            AgentKind::Claude,
            Some("relative/bin"),
            Some(Path::new("/home/user")),
            &only("/home/user/.local/bin/claude")
        ),
        Some(PathBuf::from("/home/user/.local/bin/claude"))
    );
}

/// In Lockdown a deny rule keeps `run_outside_sandbox` out even if the
/// user's or the project's settings allow Aitvaras's tools (#180): deny
/// wins over allow, so the adapter's own check isn't the only one.
#[test]
fn claude_lockdown_denies_leaving_the_sandbox_in_its_settings() {
    let settings = |policy| {
        let args = claude::arguments(&spec(policy), &SessionStart::New);
        serde_json::from_str::<Value>(&value_after(&args, "--settings").unwrap()).unwrap()
    };
    let lockdown = settings(PermissionPolicy::Lockdown);
    assert_eq!(lockdown["sandbox"]["enabled"], json!(false));
    assert_eq!(
        lockdown["permissions"]["deny"],
        json!([
            "mcp__aitvaras__run_outside_sandbox",
            "mcp__aitvaras__run_with_hosts",
            "mcp__aitvaras__run_with_ports"
        ])
    );
    assert!(lockdown["permissions"]["allow"].is_null());
    for policy in [
        PermissionPolicy::Ask,
        PermissionPolicy::Auto,
        PermissionPolicy::Plan,
        PermissionPolicy::FullAccess,
    ] {
        let denied = settings(policy)["permissions"]["deny"].to_string();
        assert!(!denied.contains("run_outside"), "{policy:?}: {denied}");
    }
}

/// Ask and Plan make Claude Code ask Aitvaras about every command and
/// edit, whatever allow rules the user or the project saved, and its own
/// classifier never judges a call during Plan (D14, #251). Auto keeps
/// its edits until the reviewer (D33) decides there.
#[test]
fn claude_asks_aitvaras_in_every_mode_of_a_chat() {
    let settings = |policy| {
        let args = claude::arguments(&spec(policy), &SessionStart::New);
        serde_json::from_str::<Value>(&value_after(&args, "--settings").unwrap()).unwrap()
    };
    for policy in [
        PermissionPolicy::Ask,
        PermissionPolicy::Auto,
        PermissionPolicy::FullAccess,
        PermissionPolicy::Plan,
    ] {
        let s = settings(policy);
        assert_eq!(
            s["permissions"]["ask"],
            // Written out: a tool dropped from the list must fail here.
            json!([
                "Bash",
                "Monitor",
                "Edit",
                "Write",
                "NotebookEdit",
                "WebFetch",
                "WebSearch"
            ]),
            "{policy:?}"
        );
        assert_eq!(s["useAutoModeDuringPlan"], json!(false));
    }
    // The gateway's own allow rule sits next to the ask rules.
    assert_eq!(
        settings(PermissionPolicy::Ask)["permissions"]["allow"],
        json!(["mcp__aitvaras"])
    );
    assert!(settings(PermissionPolicy::Lockdown)["permissions"]["ask"].is_null());
}

/// In a chat's modes the gateway's policy decides on the gateway's tools,
/// so the CLI doesn't ask for the same call again. Everywhere else the
/// CLI's own rules stay: Lockdown, Plan, one-shot runs, and a profile that
/// also loads the CLI's own servers.
#[test]
fn the_gateway_decides_on_its_tools_only_in_chat_modes() {
    let asks_nothing = |spec: &LaunchSpec| {
        let args = claude::arguments(spec, &SessionStart::New);
        let settings: Value =
            serde_json::from_str(&value_after(&args, "--settings").unwrap()).unwrap();
        let claude = settings["permissions"]["allow"] == json!(["mcp__aitvaras"]);
        let codex = codex::arguments(spec)
            .iter()
            .any(|arg| arg.contains("default_tools_approval_mode"));
        assert_eq!(claude, codex, "{spec:?}");
        claude
    };
    for policy in [
        PermissionPolicy::Ask,
        PermissionPolicy::Auto,
        PermissionPolicy::FullAccess,
    ] {
        assert!(asks_nothing(&spec(policy)), "{policy:?}");
        let mut none = spec(policy);
        none.gateway = None;
        assert!(!asks_nothing(&none), "{policy:?}");
        let mut one_shot = spec(policy);
        one_shot.one_shot = true;
        assert!(!asks_nothing(&one_shot), "{policy:?}");
        let cli_servers = McpReach {
            cli_servers: true,
            ..McpReach::default()
        };
        assert!(
            !asks_nothing(&with_reach(policy, cli_servers)),
            "{policy:?}"
        );
    }
    for policy in [PermissionPolicy::Plan, PermissionPolicy::Lockdown] {
        assert!(!asks_nothing(&spec(policy)), "{policy:?}");
    }
}

/// Claude Code runs and signs in with Aitvaras's own folder, never the
/// user's `~/.claude` (#178); a profile with its own home keeps it.
#[test]
fn claude_gets_aitvaras_own_config_folder() {
    let parent = vec![
        ("HOME".to_owned(), "/home/user".to_owned()),
        (
            "CLAUDE_CONFIG_DIR".to_owned(),
            "/home/user/.claude".to_owned(),
        ),
    ];
    let config = |env: &[(String, String)]| {
        env.iter()
            .filter(|(key, _)| key == "CLAUDE_CONFIG_DIR")
            .map(|(_, value)| value.clone())
            .collect::<Vec<_>>()
    };
    let spec = spec(PermissionPolicy::Auto);
    assert_eq!(
        config(&child_env(AgentKind::Claude, &parent, &spec)),
        ["/home/user/.aitvaras/claude"]
    );
    assert!(config(&child_env(AgentKind::Codex, &parent, &spec)).is_empty());
    let mut own = spec.clone();
    own.profile.home = Some(PathBuf::from("/data/work-claude"));
    assert_eq!(
        config(&child_env(AgentKind::Claude, &parent, &own)),
        ["/data/work-claude"]
    );
    // A sign-in goes to the same folder the launches use.
    assert_eq!(
        config(&aitvaras_agents::login::login_env(&parent)),
        ["/home/user/.aitvaras/claude"]
    );
}

/// A chat started before Claude Code had Aitvaras's own folder resumes
/// from its session in the user's `~/.claude`: the session file is copied
/// over once, never moved, and nothing else is.
#[test]
fn an_older_claude_session_is_adopted_once() {
    use aitvaras_agents::launch::{adopt_claude_session, claude_home};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let session = "0b5e8a1c-1111-4222-8333-944455556666";
    let old = home.join(".claude/projects/-tmp-project");
    std::fs::create_dir_all(old.join(session).join("subagents")).unwrap();
    std::fs::write(old.join(format!("{session}.jsonl")), "turns").unwrap();
    std::fs::write(old.join(session).join("subagents/a.jsonl"), "sub").unwrap();
    std::fs::write(old.join("other.jsonl"), "not this one").unwrap();

    assert!(adopt_claude_session(home, session).unwrap());
    let new = claude_home(home).join("projects/-tmp-project");
    assert_eq!(
        std::fs::read_to_string(new.join(format!("{session}.jsonl"))).unwrap(),
        "turns"
    );
    assert_eq!(
        std::fs::read_to_string(new.join(session).join("subagents/a.jsonl")).unwrap(),
        "sub"
    );
    assert!(!new.join("other.jsonl").exists());
    // Copied, not moved; a second launch finds it in place and copies nothing.
    assert!(old.join(format!("{session}.jsonl")).exists());
    std::fs::write(new.join(format!("{session}.jsonl")), "newer turns").unwrap();
    assert!(!adopt_claude_session(home, session).unwrap());
    assert_eq!(
        std::fs::read_to_string(new.join(format!("{session}.jsonl"))).unwrap(),
        "newer turns"
    );
    // Unknown sessions and ids that aren't plain names change nothing.
    assert!(!adopt_claude_session(home, "0b5e8a1c-0000-4000-8000-000000000000").unwrap());
    for bogus in ["", "..", "../x", "a/b", "-tmp-project/other"] {
        assert!(!adopt_claude_session(home, bogus).unwrap(), "{bogus}");
    }
}

/// The copy runs outside the sandbox but writes where agents can: it
/// never follows a link an agent planted there, never overwrites, and a
/// second copy of the same session (two launches at once) changes
/// nothing.
#[test]
fn adopting_a_session_never_follows_or_overwrites() {
    use aitvaras_agents::launch::{adopt_claude_session, claude_home};
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let session = "0b5e8a1c-1111-4222-8333-944455556666";
    let old = home.join(".claude/projects/-p");
    std::fs::create_dir_all(old.join(session)).unwrap();
    std::fs::write(old.join(format!("{session}.jsonl")), "turns").unwrap();
    std::fs::write(old.join(session).join("a.jsonl"), "sub").unwrap();
    let victim = home.join("victim");
    std::fs::write(&victim, "precious").unwrap();
    let new = claude_home(home).join("projects/-p");
    std::fs::create_dir_all(&new).unwrap();

    // A link where the transcript goes: it counts as taken and the copy
    // leaves it alone (the CLI that opens it is sandboxed).
    symlink(&victim, new.join(format!("{session}.jsonl"))).unwrap();
    let _ = adopt_claude_session(home, session);
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious");
    std::fs::remove_file(new.join(format!("{session}.jsonl"))).unwrap();

    // A link in place of the session's folder.
    std::fs::remove_dir_all(new.join(session)).ok();
    let elsewhere = home.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, new.join(session)).unwrap();
    let _ = adopt_claude_session(home, session);
    assert!(!elsewhere.join("a.jsonl").exists());
    std::fs::remove_file(new.join(session)).unwrap();
    let _ = std::fs::remove_file(new.join(format!("{session}.jsonl")));

    // A link in place of the project folder or of `projects`.
    std::fs::remove_dir_all(&new).unwrap();
    symlink(&elsewhere, &new).unwrap();
    let _ = adopt_claude_session(home, session);
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
    std::fs::remove_file(&new).unwrap();
    std::fs::remove_dir(claude_home(home).join("projects")).unwrap();
    symlink(&elsewhere, claude_home(home).join("projects")).unwrap();
    let _ = adopt_claude_session(home, session);
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
    std::fs::remove_file(claude_home(home).join("projects")).unwrap();

    // Copied once; a second copy (another launch) leaves the first one's
    // appended turns alone.
    assert!(adopt_claude_session(home, session).unwrap());
    std::fs::write(new.join(format!("{session}.jsonl")), "turns and more").unwrap();
    std::fs::write(new.join(session).join("a.jsonl"), "sub and more").unwrap();
    std::fs::remove_file(new.join(format!("{session}.jsonl"))).unwrap();
    std::fs::write(new.join("moved.jsonl"), "").unwrap();
    let _ = adopt_claude_session(home, session);
    assert_eq!(
        std::fs::read_to_string(new.join(session).join("a.jsonl")).unwrap(),
        "sub and more"
    );
}

/// Two launches resuming the same old chat at once: both start, and the
/// transcript each finds is the whole session, never a half-written copy.
#[test]
fn two_launches_adopting_one_session_both_get_all_of_it() {
    use aitvaras_agents::launch::{adopt_claude_session, claude_home};
    let session = "0b5e8a1c-1111-4222-8333-944455556666";
    let turns = "a turn\n".repeat(3_000_000);
    for _ in 0..20 {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let old = home.join(".claude/projects/-p");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(format!("{session}.jsonl")), &turns).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let runs: Vec<_> = (0..2u64)
            .map(|n| {
                let (home, barrier) = (home.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    // The second starts while the first is copying.
                    std::thread::sleep(std::time::Duration::from_micros(300 * n));
                    adopt_claude_session(&home, session)
                })
            })
            .collect();
        for run in runs {
            run.join().unwrap().unwrap();
        }
        let new = claude_home(&home).join("projects/-p");
        assert_eq!(
            std::fs::read_to_string(new.join(format!("{session}.jsonl")))
                .unwrap()
                .len(),
            turns.len()
        );
        let leftovers: Vec<_> = std::fs::read_dir(&new)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .filter(|name| name.to_string_lossy().contains("adopting"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}

/// One memory, Aitvaras's (D20).
#[test]
fn codexs_own_memory_is_off() {
    let args = codex::arguments(&spec(PermissionPolicy::Auto));
    assert!(args.iter().any(|arg| arg == "features.memories=false"));
}

/// A Codex that Aitvaras runs never looks for its own updates (D37).
#[test]
fn codexs_own_update_check_is_off() {
    for policy in [
        PermissionPolicy::Auto,
        PermissionPolicy::FullAccess,
        PermissionPolicy::Lockdown,
    ] {
        let args = codex::arguments(&spec(policy));
        let off = |arg: &&String| *arg == "check_for_update_on_startup=false";
        assert_eq!(args.iter().filter(off).count(), 1, "{args:?}");
    }
}

/// Codex runs and signs in with Aitvaras's own folder, never the user's
/// `~/.codex`, whose saved command rules would skip Aitvaras (D13, #251);
/// a profile with its own home keeps it.
#[test]
fn codex_gets_aitvaras_own_home() {
    let parent = vec![
        ("HOME".to_owned(), "/home/user".to_owned()),
        ("CODEX_HOME".to_owned(), "/home/user/.codex".to_owned()),
    ];
    let home = |env: &[(String, String)]| {
        env.iter()
            .filter(|(key, _)| key == "CODEX_HOME")
            .map(|(_, value)| value.clone())
            .collect::<Vec<_>>()
    };
    let spec = spec(PermissionPolicy::Auto);
    assert_eq!(
        home(&child_env(AgentKind::Codex, &parent, &spec)),
        ["/home/user/.aitvaras/codex"]
    );
    assert!(home(&child_env(AgentKind::Claude, &parent, &spec)).is_empty());
    let mut own = spec.clone();
    own.profile.home = Some(PathBuf::from("/data/work-codex"));
    assert_eq!(
        home(&child_env(AgentKind::Codex, &parent, &own)),
        ["/data/work-codex"]
    );
    assert_eq!(
        home(&aitvaras_agents::login::login_env(&parent)),
        ["/home/user/.aitvaras/codex"]
    );
}

/// A Codex chat from before resumes from its rollout in the user's
/// `~/.codex`: that one file is copied to the same place, once, never
/// moved and never through a link.
#[test]
fn an_older_codex_session_is_adopted_once() {
    use aitvaras_agents::launch::{adopt_codex_session, codex_home};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let thread = "0199a1b2-0000-7000-8000-000000000001";
    let day = "sessions/2026/12/01";
    let file = format!("rollout-2026-12-01T10-00-00-{thread}.jsonl");
    let old = home.join(".codex").join(day);
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(&file), "turns").unwrap();
    std::fs::write(old.join("rollout-2026-12-01T09-00-00-other.jsonl"), "x").unwrap();

    assert!(adopt_codex_session(home, thread).unwrap());
    let new = codex_home(home).join(day);
    assert_eq!(std::fs::read_to_string(new.join(&file)).unwrap(), "turns");
    assert!(old.join(&file).exists(), "the user's copy stays");
    let names: Vec<_> = std::fs::read_dir(&new).unwrap().flatten().collect();
    assert_eq!(names.len(), 1, "only that session, no staged leftovers");
    // Once only: a later turn in the new folder isn't overwritten.
    std::fs::write(new.join(&file), "more turns").unwrap();
    assert!(!adopt_codex_session(home, thread).unwrap());
    assert_eq!(
        std::fs::read_to_string(new.join(&file)).unwrap(),
        "more turns"
    );
    // Unknown or bogus ids copy nothing.
    assert!(!adopt_codex_session(home, "0199a1b2-0000-7000-8000-00000000ffff").unwrap());
    for bogus in ["", "../x", "a/b", "x y"] {
        assert!(!adopt_codex_session(home, bogus).unwrap(), "{bogus}");
    }
}

/// Signing in to Codex, or asking its status, works before any Codex chat
/// has run: the login creates Aitvaras's Codex home, since Codex refuses
/// a `CODEX_HOME` that doesn't exist.
#[test]
fn a_codex_login_creates_its_home() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_string_lossy().into_owned();
    let env = aitvaras_agents::login::login_env(&[("HOME".to_owned(), home)]);
    let codex = env.iter().find(|(k, _)| k == "CODEX_HOME").unwrap();
    assert!(std::path::Path::new(&codex.1).is_dir());
}

/// Claude Code doesn't update itself when Aitvaras runs it to sign in, to
/// say its status or to sign out (D37), whatever the environment says.
#[test]
fn a_login_runs_without_the_clis_own_updates() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_string_lossy().into_owned();
    let parent = [
        ("HOME".to_owned(), home.clone()),
        ("DISABLE_UPDATES".to_owned(), "0".to_owned()),
    ];
    let account = dir.path().join("account");
    let for_account =
        aitvaras_agents::login::account_env(&parent, AgentKind::Claude, &account).unwrap();
    for env in [aitvaras_agents::login::login_env(&parent), for_account] {
        for key in aitvaras_agents::launch::NO_UPDATES {
            let values: Vec<&str> = env
                .iter()
                .filter(|(k, _)| k == key)
                .map(|(_, value)| value.as_str())
                .collect();
            assert_eq!(values, ["1"], "{key}");
        }
    }
}

/// A rollout with a second name (a planted hard link to a file the agent
/// can't read) is never copied, and a planted tree of folders doesn't
/// stall the search.
#[test]
fn an_older_codex_session_is_never_copied_from_a_hard_link_or_a_huge_tree() {
    use aitvaras_agents::launch::{adopt_codex_session, codex_home};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let thread = "0199a1b2-0000-7000-8000-000000000003";
    let file = format!("rollout-2026-12-01T10-00-00-{thread}.jsonl");
    let old = home.join(".codex/sessions/2026/12/01");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(home.join("secret"), "secret").unwrap();
    std::fs::hard_link(home.join("secret"), old.join(&file)).unwrap();
    assert!(!adopt_codex_session(home, thread).unwrap());
    assert!(
        !codex_home(home)
            .join("sessions/2026/12/01")
            .join(&file)
            .exists()
    );

    std::fs::remove_file(old.join(&file)).unwrap();
    std::fs::write(old.join(&file), "turns").unwrap();
    let planted = codex_home(home).join("sessions");
    for year in 0..20 {
        for month in 0..20 {
            std::fs::create_dir_all(planted.join(format!("{year:04}/{month:02}"))).unwrap();
        }
    }
    // Entries that aren't dates, and a day folder full of other files.
    for i in 0..2000 {
        std::fs::write(planted.join(format!("junk-{i}")), "").unwrap();
    }
    let day = planted.join("0000/00/01");
    std::fs::create_dir_all(&day).unwrap();
    for i in 0..2000 {
        std::fs::write(day.join(format!("rollout-{i}.jsonl")), "").unwrap();
    }
    let started = std::time::Instant::now();
    assert!(adopt_codex_session(home, thread).unwrap());
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

/// A planted link on either side fails the copy instead of following it.
#[test]
fn an_older_codex_session_is_never_copied_through_a_link() {
    use aitvaras_agents::launch::{adopt_codex_session, codex_home};
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let thread = "0199a1b2-0000-7000-8000-000000000002";
    let file = format!("rollout-2026-12-01T10-00-00-{thread}.jsonl");
    // The user's rollout is a link to a secret: not followed.
    let old = home.join(".codex/sessions/2026/12/01");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(home.join("secret"), "secret").unwrap();
    symlink(home.join("secret"), old.join(&file)).unwrap();
    assert!(!adopt_codex_session(home, thread).unwrap());
    // A day folder in Aitvaras's home that is a link: the copy fails.
    std::fs::remove_file(old.join(&file)).unwrap();
    std::fs::write(old.join(&file), "turns").unwrap();
    let elsewhere = home.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(codex_home(home).join("sessions/2026/12")).unwrap();
    symlink(&elsewhere, codex_home(home).join("sessions/2026/12/01")).unwrap();
    assert!(adopt_codex_session(home, thread).is_err());
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
}

#[test]
fn codex_one_shot_has_no_gateway_and_no_shell() {
    let mut one_shot = spec(PermissionPolicy::Auto);
    one_shot.one_shot = true;
    let args = codex::arguments(&one_shot);
    assert!(
        !args.iter().any(|arg| arg.contains("mcp_servers.")),
        "a one-shot run gets no tools, the gateway's neither: {args:?}"
    );
    assert!(args.iter().any(|arg| arg == "features.shell_tool=false"));
    // The same spec without one_shot keeps its gateway.
    one_shot.one_shot = false;
    assert!(
        codex::arguments(&one_shot)
            .iter()
            .any(|arg| arg.contains("mcp_servers.aitvaras."))
    );
}

/// Both CLIs leave the thinking out unless they are asked for it. A
/// background job has nobody to show it to.
#[test]
fn a_chat_asks_for_thinking_summaries() {
    let mut chat = spec(PermissionPolicy::Auto);
    for asked in [true, false] {
        chat.one_shot = !asked;
        let args = claude::arguments(&chat, &SessionStart::New);
        let settings: Value =
            serde_json::from_str(&value_after(&args, "--settings").unwrap()).unwrap();
        assert_eq!(settings["showThinkingSummaries"] == true, asked);
        let summary = "model_reasoning_summary=\"auto\"".to_owned();
        assert_eq!(codex::arguments(&chat).contains(&summary), asked);
    }
}
