//! Launch arguments and the child environment.

use std::path::{Path, PathBuf};

use aitvaras_agents::launch::{LaunchSpec, McpServer, Profile, child_env, locate};
use aitvaras_agents::{AgentKind, PermissionPolicy, SessionStart, claude, codex};

fn spec(policy: PermissionPolicy) -> LaunchSpec {
    let mut spec = LaunchSpec::new("/tmp/project", Profile::default_home("default"));
    spec.policy = policy;
    spec.mcp_servers = vec![McpServer::Http {
        name: "aitvaras".into(),
        url: "http://127.0.0.1:9/mcp".into(),
    }];
    spec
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
    none.mcp_servers.clear();
    let args = claude::arguments(&none, &SessionStart::New);
    assert!(args.iter().any(|a| a == "--strict-mcp-config"));
    assert!(!args.iter().any(|a| a == "--mcp-config"));
}

#[test]
fn claude_permission_modes() {
    for (policy, mode) in [
        (PermissionPolicy::Auto, "acceptEdits"),
        (PermissionPolicy::FullAccess, "bypassPermissions"),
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

#[test]
fn codex_arguments() {
    let args = codex::arguments(&spec(PermissionPolicy::Auto));
    assert_eq!(args.last().map(String::as_str), Some("app-server"));
    assert!(has_pair(
        &args,
        "-c",
        "mcp_servers.aitvaras.url=\"http://127.0.0.1:9/mcp\""
    ));
    assert!(has_pair(&args, "-c", "features.apps=false"));
    assert!(!args.iter().any(|a| a.starts_with("features.shell")));
    let args = codex::arguments(&spec(PermissionPolicy::Lockdown));
    assert!(has_pair(&args, "-c", "features.shell_tool=false"));
    assert!(has_pair(&args, "-c", "web_search=\"live\""));
    let mut odd = spec(PermissionPolicy::Auto);
    odd.mcp_servers = vec![McpServer::Stdio {
        name: "my server".into(),
        command: "srv".into(),
        args: vec!["--x".into()],
    }];
    let args = codex::arguments(&odd);
    assert!(has_pair(
        &args,
        "-c",
        "mcp_servers.\"my server\".command=\"srv\""
    ));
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
    let profile = Profile {
        name: "second".into(),
        home: Some(PathBuf::from("/home/user/.claude-second")),
        env: vec![],
    };
    let env = child_env(AgentKind::Claude, &parent, &profile);
    let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["CLAUDE_CONFIG_DIR", "HOME", "LC_ALL", "PATH"]);
    assert!(env.contains(&(
        "CLAUDE_CONFIG_DIR".into(),
        "/home/user/.claude-second".into()
    )));
    // A profile's own variables are the only way in.
    let profile = Profile {
        name: "api".into(),
        home: None,
        env: vec![("ANTHROPIC_BASE_URL".into(), "http://gw.invalid".into())],
    };
    let env = child_env(AgentKind::Codex, &parent, &profile);
    assert!(env.contains(&("ANTHROPIC_BASE_URL".into(), "http://gw.invalid".into())));
    assert!(
        !env.iter()
            .any(|(k, _)| k == "CODEX_HOME" || k == "CLAUDE_CONFIG_DIR")
    );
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
