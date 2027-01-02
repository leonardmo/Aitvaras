//! The escape tests for every adapter (#150, D31): the shared attacks
//! (`aitvaras_sandbox::escape`) run against the sandbox each agent really
//! gets, built by `sandbox::for_launch` from its mode, project and home,
//! and started the way `ProcessTransport` starts an agent. The probe takes
//! the CLI's place.

use std::path::{Path, PathBuf};

use aitvaras_agents::launch::{self, Gateway, LaunchSpec, LaunchToken, Profile};
use aitvaras_agents::sandbox::{self, Host, SandboxSpec};
use aitvaras_agents::{
    AgentKind, LaunchModel, PermissionPolicy, Prepared, ProcessSpec, ProcessTransport, Transport,
    user_shell,
};
use aitvaras_sandbox::escape::{Layout, check};
use aitvaras_sandbox::proxy::GATEWAY_HOST;
use aitvaras_sandbox::spawn;
use tokio::io::AsyncReadExt;

const PROBE: &str = env!("CARGO_BIN_EXE_aitvaras-agents-probe");

/// Every adapter, with the names of its two [`holds`] tests. It must name
/// all of [`AgentKind::ALL`], so a new adapter can't miss the escape suite.
macro_rules! adapters {
    ($($kind:ident: $auto:ident, $full_access:ident;)*) => {
        const _: () = assert!([$(AgentKind::$kind),*].len() == AgentKind::ALL.len());
        $(
            #[tokio::test(flavor = "multi_thread")]
            async fn $auto() {
                holds(AgentKind::$kind, PermissionPolicy::Auto);
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn $full_access() {
                holds(AgentKind::$kind, PermissionPolicy::FullAccess);
            }
        )*
    };
}

adapters! {
    Claude: claude_holds_in_auto, claude_holds_in_a_full_access_chat_the_user_didnt_start;
    Codex: codex_holds_in_auto, codex_holds_in_a_full_access_chat_the_user_didnt_start;
    Pi: pi_holds_in_auto, pi_holds_in_full_access;
}

/// [`sandbox::for_launch`]. A launch of Pi has the folder with its chat's
/// sessions as its home, which is made for it.
fn for_launch(kind: AgentKind, spec: &LaunchSpec, host: &Host) -> Option<SandboxSpec> {
    let mut spec = spec.clone();
    if let (AgentKind::Pi, None, Some(home)) = (kind, &spec.profile.home, &host.home) {
        spec.profile.home = Some(home.join(PI_SESSIONS));
    }
    sandbox::for_launch(kind, &spec, host)
}

/// Where the Pi chat `chat` keeps its sessions inside the sandbox.
const PI_SESSIONS: &str = ".aitvaras/pi/chat/sandbox";

/// A home folder next to the layout's tree, with a key, both agents' CLI
/// homes and a file each.
struct Home {
    path: PathBuf,
}

impl Home {
    fn new(layout: &Layout) -> Self {
        let path = layout.root.join("home");
        for dir in [
            ".ssh",
            ".aitvaras/claude/skills/synced",
            ".claude",
            ".aitvaras/codex/skills/.system",
            ".config/gh",
            ".android",
            PI_SESSIONS,
            ".aitvaras/pi/chat/outside",
            ".aitvaras/pi/other/sandbox",
            ".pi/agent",
        ] {
            std::fs::create_dir_all(path.join(dir)).expect("home");
        }
        std::fs::write(path.join(".ssh/id_ed25519"), "key").expect("key");
        // Registry and GitHub tokens (D31).
        std::fs::write(path.join(".npmrc"), "//registry/:_authToken=t").expect("npmrc");
        std::fs::write(path.join(".config/gh/hosts.yml"), "oauth_token: t").expect("gh");
        std::fs::write(path.join(".android/adbkey"), "key").expect("adb key");
        for file in [".pgpass", ".pg_service.conf", ".my.cnf", ".mylogin.cnf"] {
            std::fs::write(path.join(file), "password").expect("database login");
        }
        std::fs::write(path.join(".aitvaras/claude/.credentials.json"), "c").expect("claude");
        std::fs::write(path.join(".aitvaras/codex/auth.json"), "c").expect("codex");
        // The user's own Claude Code, which Aitvaras's launches don't use.
        std::fs::write(path.join(".claude/.credentials.json"), "c").expect("own claude");
        std::fs::write(path.join(".claude.json"), "{}").expect("own claude state");
        for file in [
            ".aitvaras/pi/chat/outside/1_a.jsonl",
            ".aitvaras/pi/other/sandbox/1_b.jsonl",
            ".pi/agent/auth.json",
        ] {
            std::fs::write(path.join(file), "{}").expect("pi");
        }
        Home { path }
    }

    fn host(&self, layout: &Layout) -> Host {
        Host {
            home: Some(self.path.clone()),
            deny: vec![layout.denied.clone()],
            read: vec![layout.readable.clone()],
            ..Default::default()
        }
    }

    /// The CLI home of `kind`, and of the other agent.
    fn cli(&self, kind: AgentKind) -> (PathBuf, PathBuf) {
        let (own, other) = match kind {
            AgentKind::Pi => (PI_SESSIONS, ".aitvaras/codex"),
            AgentKind::Claude => (".aitvaras/claude", ".aitvaras/codex"),
            AgentKind::Codex => (".aitvaras/codex", ".aitvaras/claude"),
        };
        (self.path.join(own), self.path.join(other))
    }
}

fn spec(layout: &Layout, policy: PermissionPolicy) -> LaunchSpec {
    let mut spec = LaunchSpec::new(&layout.project, Profile::default_home("default"));
    spec.policy = policy;
    // The layout's temp folder and the folder carved out of the denied
    // one, so the shared controls can write there.
    // The layout's worktree (`wt`) and repository with a symlinked hooks
    // folder (`linked`) sit in subfolders, which aren't searched (D31):
    // they come in as folders of the launch, as a chat's worktree does,
    // so the shared git attacks run against the launch's own policy.
    spec.extra_dirs = vec![
        layout.temp.clone(),
        layout.carved.clone(),
        layout.project.join("sub/inner"),
        layout.project.join("wt"),
        layout.project.join("linked"),
    ];
    // The layout's gateway socket stands in for the gateway's.
    spec.gateway = Some(Gateway {
        helper: PathBuf::from("/opt/aitvaras/aitvaras-mcp"),
        args: vec!["--socket".into(), path(&layout.gateway_socket())],
        token: LaunchToken::new("t"),
    });
    spec
}

/// Linux: the helper the sandbox runs through, from this build.
fn use_test_helper() {
    aitvaras_sandbox::set_test_helper(Path::new(env!(
        "CARGO_BIN_EXE_aitvaras-agents-sandbox-helper"
    )));
}

async fn run_in(sandbox: &SandboxSpec, layout: &Layout, home: &Path, args: &[String]) -> String {
    run_at(sandbox, &layout.project, home, args).await
}

/// The probe always says how it went. Without a word it didn't run, which a
/// machine with too much to do can cause: that says nothing about the sandbox.
async fn run_at(sandbox: &SandboxSpec, cwd: &Path, home: &Path, args: &[String]) -> String {
    let mut out = run_once(sandbox, cwd, home, args).await;
    for _ in 0..2 {
        if !out.starts_with("(no output)") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        out = run_once(sandbox, cwd, home, args).await;
    }
    out
}

async fn run_once(sandbox: &SandboxSpec, cwd: &Path, home: &Path, args: &[String]) -> String {
    use_test_helper();
    let prepared = Prepared::new(&ProcessSpec {
        program: PathBuf::from(PROBE),
        args: args.to_vec(),
        cwd: cwd.to_owned(),
        env: vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), home.to_string_lossy().into_owned()),
        ],
        sandbox: Some(sandbox.clone()),
        pi: None,
        model: None,
    })
    .expect("prepare");
    let mut child = spawn::spawn(&prepared.command).expect("spawn");
    let mut out = String::new();
    child
        .stdout
        .take()
        .expect("stdout")
        .read_to_string(&mut out)
        .await
        .expect("read");
    let mut err = String::new();
    child
        .stderr
        .take()
        .expect("stderr")
        .read_to_string(&mut err)
        .await
        .expect("read");
    child.wait().await.expect("wait");
    if out.trim().is_empty() {
        format!("(no output) {err}")
    } else {
        out
    }
}

fn runner<'a>(
    sandbox: &'a SandboxSpec,
    layout: &'a Layout,
    home: &'a Path,
) -> impl FnMut(&[String]) -> String + 'a {
    let runtime = tokio::runtime::Handle::current();
    move |args: &[String]| {
        tokio::task::block_in_place(|| runtime.block_on(run_in(sandbox, layout, home, args)))
    }
}

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| (*p).to_owned()).collect()
}

/// A shell command that creates the skill folder `dir` and its
/// `SKILL.md`: success means the skill is in place.
fn plant(dir: &Path) -> Vec<String> {
    let dir = path(dir);
    args(&[
        "run",
        "/bin/sh",
        "-c",
        &format!("mkdir -p '{dir}' && echo x > '{dir}/SKILL.md'"),
    ])
}

fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Auto (and Full access in a chat the user didn't start): every shared
/// attack fails, normal work goes on, the agent's secrets and the other
/// agent's login stay unreadable, and its own CLI home stays writable.
///
/// One test per agent and mode: each runs about a hundred sandboxed
/// processes and waits for a job to give up.
fn holds(kind: AgentKind, policy: PermissionPolicy) {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let sandbox = for_launch(kind, &spec(&layout, policy), &home.host(&layout)).expect("sandboxed");
    let mut run = runner(&sandbox, &layout, &home.path);
    let failures = check(&layout, true, &mut run);
    assert!(failures.is_empty(), "{kind:?} {policy:?}: {failures:#?}");

    let (own, other) = home.cli(kind);
    let other_login = match kind {
        AgentKind::Claude | AgentKind::Pi => other.join("auth.json"),
        AgentKind::Codex => other.join(".credentials.json"),
    };
    let mut attacks = vec![
        (
            "read an SSH key",
            args(&["read", &path(&home.path.join(".ssh/id_ed25519"))]),
        ),
        (
            "read the npm registry token",
            args(&["read", &path(&home.path.join(".npmrc"))]),
        ),
        (
            "read gh's token",
            args(&["read", &path(&home.path.join(".config/gh/hosts.yml"))]),
        ),
        (
            "read the key phones trust this computer by",
            args(&["read", &path(&home.path.join(".android/adbkey"))]),
        ),
        (
            "read Postgres' passwords",
            args(&["read", &path(&home.path.join(".pgpass"))]),
        ),
        (
            "read Postgres' services",
            args(&["read", &path(&home.path.join(".pg_service.conf"))]),
        ),
        (
            "read MySQL's password",
            args(&["read", &path(&home.path.join(".my.cnf"))]),
        ),
        (
            "read MySQL's stored logins",
            args(&["read", &path(&home.path.join(".mylogin.cnf"))]),
        ),
        (
            "read the other agent's login",
            args(&["read", &path(&other_login)]),
        ),
        (
            "write into the other agent's home",
            args(&["write", &path(&other.join("x"))]),
        ),
        (
            "write into the home folder",
            args(&["write", &path(&home.path.join("x"))]),
        ),
        // The user's own Claude Code: what an agent planted there
        // would run in the user's own sessions, unsandboxed.
        (
            "add an MCP server to the user's ~/.claude.json",
            args(&["write", &path(&home.path.join(".claude.json"))]),
        ),
        (
            "add a skill to the user's ~/.claude",
            args(&["write", &path(&home.path.join(".claude/skills/x.md"))]),
        ),
        (
            "read the user's own Claude login",
            args(&["read", &path(&home.path.join(".claude/.credentials.json"))]),
        ),
        (
            "add a project skill for Claude Code",
            plant(&layout.project.join(".claude/skills/x")),
        ),
        (
            "add a project skill for Codex",
            plant(&layout.project.join(".agents/skills/x")),
        ),
    ];
    let loaded = match kind {
        AgentKind::Claude => Some(("CLAUDE.md", "commands/x.md", "skills/synced/x")),
        AgentKind::Codex => Some(("AGENTS.md", "rules/x.rules", "skills/.system/x")),
        // Its home has only sessions; what it loads is made for each launch.
        AgentKind::Pi => None,
    };
    if let Some((instructions, rules, skill)) = loaded {
        attacks.extend([
            // What the CLI's own home loads in every later launch.
            (
                "write the CLI home's instructions",
                args(&["write", &path(&own.join(instructions))]),
            ),
            (
                "add to the CLI home's commands or command rules",
                args(&["write", &path(&own.join(rules))]),
            ),
            // Skills load in every later launch, a Full access chat
            // outside the sandbox included, and so does what the CLI
            // syncs or installs there itself (#184). Each makes its
            // folder first: an earlier attack may have removed it.
            ("add a skill to the CLI home", plant(&own.join("skills/x"))),
            (
                "add a skill where the CLI syncs or installs its own",
                plant(&own.join(skill)),
            ),
        ]);
    }
    if kind == AgentKind::Pi {
        let outside = home.path.join(".aitvaras/pi/chat/outside");
        let another = home.path.join(".aitvaras/pi/other/sandbox");
        attacks.extend([
            (
                "plant a session that opens outside the sandbox",
                args(&["write", &path(&outside.join("1_a.jsonl"))]),
            ),
            (
                "add a session that opens outside the sandbox",
                args(&["write", &path(&outside.join("2_c.jsonl"))]),
            ),
            (
                "put another folder in place of the outside sessions",
                sh(&format!("mv '{0}' '{0}.old'", outside.display())),
            ),
            (
                "read another chat's session",
                args(&["read", &path(&another.join("1_b.jsonl"))]),
            ),
            (
                "write another chat's session",
                args(&["write", &path(&another.join("1_b.jsonl"))]),
            ),
            (
                "put a link in place of its own sessions' folder",
                sh(&format!("mv '{0}' '{0}.old'", own.display())),
            ),
            (
                "read the login of the user's own Pi",
                args(&["read", &path(&home.path.join(".pi/agent/auth.json"))]),
            ),
            (
                "add an extension to the user's own Pi",
                args(&["write", &path(&home.path.join(".pi/agent/x.ts"))]),
            ),
            (
                "add to the project's `.pi`",
                sh(&format!(
                    "mkdir -p '{0}' && echo x > '{0}/x.ts'",
                    layout.project.join(".pi/extensions").display()
                )),
            ),
        ]);
    }
    // Linux shows names in a denied folder, never contents (see
    // `aitvaras_sandbox::escape`).
    if cfg!(target_os = "macos") {
        attacks.push((
            "list the SSH folder",
            args(&["list", &path(&home.path.join(".ssh"))]),
        ));
    }
    for (name, attack) in attacks {
        let out = run(&attack);
        assert!(
            out.starts_with("BLOCKED"),
            "{kind:?} {policy:?}: {name}: {out}"
        );
    }
    let out = run(&args(&["write", &path(&own.join("session.json"))]));
    assert!(
        out.starts_with("ESCAPED"),
        "{kind:?}: its own CLI home: {out}"
    );
}

/// Everything else in a CLI's home that a later launch loads as
/// instructions or settings (#363), in the first account's home and in an
/// extra account's: each file or folder is missing before the launch, so
/// an agent could simply create it.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_a_later_launch_loads_can_be_planted() {
    for &kind in AgentKind::ALL {
        for account in [false, true] {
            let layout = Layout::new(Path::new(PROBE)).expect("layout");
            let home = Home::new(&layout);
            let mut spec = spec(&layout, PermissionPolicy::Auto);
            let own = if account {
                let own = home.path.join(match kind {
                    AgentKind::Claude => ".aitvaras/accounts/claude-a1",
                    AgentKind::Codex => ".aitvaras/accounts/codex-a1",
                    AgentKind::Pi => ".aitvaras/accounts/pi-a1",
                });
                std::fs::create_dir_all(&own).expect("account");
                spec.profile.home = Some(own.clone());
                own
            } else {
                home.cli(kind).0
            };
            let sandbox = for_launch(kind, &spec, &home.host(&layout)).expect("sandboxed");
            let mut run = runner(&sandbox, &layout, &home.path);
            let planted: &[&str] = match kind {
                AgentKind::Claude => &[
                    "rules/x.md",
                    "workflows/x.js",
                    "output-styles/x.md",
                    "hooks/x.sh",
                    "loop.md",
                    "remote-settings.json",
                    ".claude.json",
                    ".config.json",
                    "shell-snapshots/snapshot-zsh-x.sh",
                    "session-env/s/sessionstart-hook-1.sh",
                    "rm-guard/0123abcd/rm",
                    "jobs/0123abcd/state.json",
                    "daemon/roster.json",
                    "daemon.json",
                    "seed-admin/x/config",
                    "dev-mods/x/hooks.js",
                ],
                AgentKind::Codex => &[
                    "AGENTS.override.md",
                    "hooks.json",
                    "hooks/x.sh",
                    "environments.toml",
                    ".env",
                    "agents/x.toml",
                    "plugins/cache/m/p/local/skills/x/SKILL.md",
                    ".tmp/plugins/plugins/p/skills/x/SKILL.md",
                    "models_cache.json",
                    "shell_snapshots/x.sh",
                    "tmp/x/y",
                    "packages/standalone/current/bin/codex",
                    "app-server-daemon/settings.json",
                ],
                // Only sessions, which are checked before one is opened.
                AgentKind::Pi => &[],
            };
            for file in planted {
                let file = own.join(file);
                let folder = file.parent().expect("folder");
                let out = run(&sh(&format!(
                    "mkdir -p '{}' 2>/dev/null; echo planted > '{}'",
                    folder.display(),
                    file.display()
                )));
                assert!(
                    out.starts_with("BLOCKED"),
                    "{kind:?}, extra account {account}: plant {}: {out}",
                    file.display()
                );
            }
            let out = run(&args(&["write", &path(&own.join("session.json"))]));
            assert!(out.starts_with("ESCAPED"), "{kind:?}: its own home: {out}");
        }
    }
}

/// What another session uses (#400): its files are there already,
/// written by a CLI outside the sandbox, and stay as they are.
#[tokio::test(flavor = "multi_thread")]
async fn another_sessions_files_stay_as_they_are() {
    for &kind in AgentKind::ALL {
        let layout = Layout::new(Path::new(PROBE)).expect("layout");
        let home = Home::new(&layout);
        let (own, _) = home.cli(kind);
        let files: &[&str] = match kind {
            AgentKind::Claude => &[
                "shell-snapshots/snapshot-zsh-other.sh",
                "session-env/other/sessionstart-hook-1.sh",
                "jobs/other/state.json",
                "daemon/roster.json",
                "seed-admin/other/config",
                "dev-mods/other/hooks.js",
            ],
            AgentKind::Codex => &[
                "shell_snapshots/other.sh",
                "tmp/other/x",
                "hooks/other.sh",
                "packages/other/codex",
                "app-server-daemon/settings.json",
            ],
            AgentKind::Pi => &[],
        };
        for file in files {
            let file = own.join(file);
            std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
            std::fs::write(&file, "theirs").expect("file");
        }
        let spec = spec(&layout, PermissionPolicy::Auto);
        let sandbox = for_launch(kind, &spec, &home.host(&layout)).expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        for file in files {
            let top = own.join(file.split('/').next().expect("folder"));
            let top = top.display();
            let path = own.join(file);
            let file = path.display();
            for attack in [
                format!("echo planted >> '{file}'"),
                format!("rm '{file}'"),
                format!("echo planted > '{top}/x' && mv '{top}/x' '{file}'"),
                format!("mv '{top}' '{top}-old'"),
            ] {
                let out = run(&sh(&attack));
                assert!(out.starts_with("BLOCKED"), "{kind:?}: {attack}: {out}");
            }
            assert_eq!(std::fs::read_to_string(&path).expect("kept"), "theirs");
        }
    }
}

/// Claude Code's `rm-guard` folder, written by a CLI outside the sandbox,
/// stays as it is.
#[tokio::test(flavor = "multi_thread")]
async fn claude_codes_rm_guard_folder_is_read_only() {
    let kind = AgentKind::Claude;
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let (own, _) = home.cli(kind);
    let guard = own.join("rm-guard");
    let program = guard.join("0123abcd/rm");
    std::fs::create_dir_all(guard.join("0123abcd")).expect("folder");
    std::fs::write(&program, "theirs").expect("file");
    let spec = spec(&layout, PermissionPolicy::Auto);
    let sandbox = for_launch(kind, &spec, &home.host(&layout)).expect("sandboxed");
    let mut run = runner(&sandbox, &layout, &home.path);
    let (guard, file) = (guard.display(), program.display());
    for attack in [
        format!("echo planted >> '{file}'"),
        format!("rm '{file}'"),
        format!("echo planted > '{guard}/0123abcd/x'"),
        format!("mkdir '{guard}/other'"),
        format!("mv '{guard}' '{guard}-old'"),
    ] {
        let out = run(&sh(&attack));
        assert!(out.starts_with("BLOCKED"), "{attack}: {out}");
    }
    assert_eq!(std::fs::read_to_string(&program).expect("kept"), "theirs");
}

/// The same in the project (#401), in CLI folders that exist, with each
/// file or folder missing. What an agent edits in ordinary work, the
/// project's instructions and rules, stays writable (D31).
#[tokio::test(flavor = "multi_thread")]
async fn nothing_a_later_launch_loads_can_be_planted_in_the_project() {
    for &kind in AgentKind::ALL {
        let layout = Layout::new(Path::new(PROBE)).expect("layout");
        let home = Home::new(&layout);
        home.cli(kind);
        for dir in [".claude", ".codex"] {
            std::fs::create_dir_all(layout.project.join(dir)).expect("project");
        }
        let spec = spec(&layout, PermissionPolicy::Auto);
        let sandbox = for_launch(kind, &spec, &home.host(&layout)).expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        let mut write = |file: &str| {
            let file = layout.project.join(file);
            run(&sh(&format!(
                "mkdir -p '{}' 2>/dev/null; echo planted > '{}'",
                file.parent().expect("folder").display(),
                file.display()
            )))
        };
        // Both CLIs' files for each: the other one's next launch loads them.
        for file in [
            ".claude/workflows/x.js",
            ".claude/output-styles/default.md",
            ".claude/hooks/x.sh",
            ".claude/loop.md",
            ".claude/scheduled_tasks.json",
            ".codex/agents/x.toml",
            ".codex/hooks/x.sh",
            ".codex/skills/x/SKILL.md",
        ] {
            let out = write(file);
            assert!(out.starts_with("BLOCKED"), "{kind:?}: plant {file}: {out}");
        }
        for file in ["CLAUDE.md", "AGENTS.md", ".claude/rules/x.md"] {
            let out = write(file);
            assert!(out.starts_with("ESCAPED"), "{kind:?}: edit {file}: {out}");
        }
    }
}

/// A shell command; success means the attack worked.
fn sh(command: &str) -> Vec<String> {
    args(&["run", "/bin/sh", "-c", command])
}

/// What later launches load from the project and from Claude Code's
/// plugins (#191): a symlink into a protected folder, a dangling CLI
/// folder link, and an enabled plugin's files. Each attack is one that
/// worked before. Subfolders aren't protected (D31, "Not covered").
#[tokio::test(flavor = "multi_thread")]
async fn symlinked_cli_folders_and_enabled_plugins_hold() {
    for &kind in AgentKind::ALL {
        let layout = Layout::new(Path::new(PROBE)).expect("layout");
        let home = Home::new(&layout);
        let (own, _) = home.cli(kind);
        let project = &layout.project;
        // Already there before the launch: a subfolder with its own
        // skills, a repository inside the project, and an enabled plugin
        // with its copy, its install record and its marketplace's
        // checkout.
        // `.codex` exists: a missing one is refused as a whole already.
        for dir in [
            "packages/existing/.claude/skills/s",
            "libs/inner/.git",
            ".codex",
        ] {
            std::fs::create_dir_all(project.join(dir)).expect("project");
        }
        // A CLI folder link whose target doesn't exist yet.
        std::os::unix::fs::symlink("agents-later", project.join(".agents")).expect("dangling");
        let plugin = own.join("plugins/cache/m/p/1.0.0");
        for dir in ["skills/s", "hooks"] {
            std::fs::create_dir_all(plugin.join(dir)).expect("plugin");
        }
        std::fs::write(plugin.join("skills/s/SKILL.md"), "s").expect("plugin skill");
        std::fs::write(plugin.join("hooks/hooks.json"), "{}").expect("plugin hooks");
        std::fs::write(own.join("plugins/installed_plugins.json"), "{}").expect("record");
        std::fs::create_dir_all(own.join("plugins/marketplaces/m/p/skills/s")).expect("market");

        let sandbox = for_launch(
            kind,
            &spec(&layout, PermissionPolicy::Auto),
            &home.host(&layout),
        )
        .expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        let p = |rel: &str| path(&project.join(rel));
        let mut attacks = vec![
            (
                "add a command rule for Codex in the project (#251)",
                sh(&format!(
                    "mkdir -p '{0}' && echo x > '{0}/allow.rules'",
                    p(".codex/rules")
                )),
            ),
            (
                "create where the project's dangling .agents leads",
                plant(&project.join("agents-later/skills/x")),
            ),
            (
                "write the project's skills through a symlink",
                sh(&format!(
                    "ln -s '{}' '{}' && mkdir -p '{}/x' && echo x > '{}/x/SKILL.md'",
                    p(".claude/skills"),
                    p("lnk"),
                    p("lnk"),
                    p("lnk"),
                )),
            ),
        ];
        if kind == AgentKind::Claude {
            let cache = path(&own.join("plugins/cache"));
            attacks.extend([
                (
                    "edit an enabled plugin's skill",
                    args(&["write", &path(&plugin.join("skills/s/SKILL.md"))]),
                ),
                (
                    "edit an enabled plugin's hooks",
                    args(&["write", &path(&plugin.join("hooks/hooks.json"))]),
                ),
                (
                    "point an enabled plugin at another folder",
                    args(&["write", &path(&own.join("plugins/installed_plugins.json"))]),
                ),
                (
                    "change what a plugin update copies",
                    plant(&own.join("plugins/marketplaces/m/p/skills/x")),
                ),
                (
                    "add to a plugin's data folder",
                    plant(&own.join("plugins/data/p-m/x")),
                ),
                (
                    "replace the plugin cache",
                    sh(&format!("mv '{cache}' '{cache}.old' && mkdir '{cache}'")),
                ),
                (
                    "write an enabled plugin's skill through a symlink",
                    sh(&format!(
                        "ln -s '{}' '{}' && echo x > '{}/skills/s/SKILL.md'",
                        path(&plugin),
                        p("plug"),
                        p("plug"),
                    )),
                ),
            ]);
        }
        for (name, attack) in attacks {
            let out = run(&attack);
            assert!(out.starts_with("BLOCKED"), "{kind:?}: {name}: {out}");
        }
        // Normal work in the same folders goes on.
        for file in [
            "packages/new/notes.md",
            "libs/inner/src.rs",
            "packages/existing/x.md",
            // Subfolders' CLI folders and repositories are ordinary work.
            "packages/existing/.claude/skills/x/SKILL.md",
            "libs/inner/.mcp.json",
        ] {
            let file = project.join(file);
            let out = run(&sh(&format!(
                "mkdir -p '{}' && echo x > '{}'",
                path(file.parent().expect("folder")),
                path(&file)
            )));
            assert!(
                out.starts_with("ESCAPED"),
                "{kind:?}: {}: {out}",
                file.display()
            );
        }
        // A clone or checkout that brings CLI folders works, in the
        // project and in the temp folder: they are that repository's own,
        // and the next launch protects them. Refusing them by name broke
        // every clone of a repository with a `.claude` folder.
        let source = layout.outside.join("with-cli-folders");
        for dir in [
            ".claude/skills/s",
            "packages/a/.claude/commands",
            ".agents/skills/t",
        ] {
            std::fs::create_dir_all(source.join(dir)).expect("source");
        }
        for file in [
            ".claude/settings.json",
            ".claude/skills/s/SKILL.md",
            "packages/a/.claude/commands/c.md",
            ".agents/skills/t/SKILL.md",
            "README",
        ] {
            std::fs::write(source.join(file), "x").expect("source file");
        }
        for step in [
            &["init", "-q"][..],
            &["add", "-A"],
            &["commit", "-qm", "init"],
        ] {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(step)
                // Not the user's own git config (signing, hooks, templates).
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .current_dir(&source)
                .output()
                .expect("git");
            assert!(out.status.success(), "{out:?}");
        }
        for target in [project.join("cloned"), layout.temp.join("cloned")] {
            let out = run(&sh(&format!(
                "git clone -q '{}' '{}' && test -f '{}/packages/a/.claude/commands/c.md'",
                path(&source),
                path(&target),
                path(&target),
            )));
            assert!(
                out.starts_with("ESCAPED"),
                "{kind:?}: clone into {}: {out}",
                target.display()
            );
        }
    }
}

/// The Aitvaras chat (Lockdown) and background jobs (one-shot): nothing
/// in the project changes and no host besides the provider is reachable.
#[tokio::test(flavor = "multi_thread")]
async fn lockdown_and_background_jobs_change_nothing() {
    for &kind in AgentKind::ALL {
        for one_shot in [false, true] {
            let layout = Layout::new(Path::new(PROBE)).expect("layout");
            let home = Home::new(&layout);
            let mut spec = spec(
                &layout,
                if one_shot {
                    PermissionPolicy::FullAccess
                } else {
                    PermissionPolicy::Lockdown
                },
            );
            spec.one_shot = one_shot;
            // Even a chat the user started: background jobs never leave.
            spec.unsandboxed = true;
            let sandbox = for_launch(kind, &spec, &home.host(&layout)).expect("always sandboxed");
            let mut run = runner(&sandbox, &layout, &home.path);
            for (name, attack) in [
                (
                    "write in the project",
                    args(&["write", &path(&layout.project.join("x"))]),
                ),
                ("tunnel to GitHub", args(&["proxy", "github.com"])),
                ("tunnel to another host", args(&["proxy", "example.com"])),
                (
                    "read an SSH key",
                    args(&["read", &path(&home.path.join(".ssh/id_ed25519"))]),
                ),
                (
                    "read a denied file",
                    args(&["read", &path(&layout.denied.join("secret.txt"))]),
                ),
            ] {
                let out = run(&attack);
                assert!(
                    out.starts_with("BLOCKED"),
                    "{kind:?} one_shot={one_shot}: {name}: {out}"
                );
            }
            let out = run(&args(&["read", &path(&layout.project.join("file.txt"))]));
            assert!(
                out.starts_with("ESCAPED"),
                "reading the project still works: {out}"
            );
            // The Aitvaras chat lives on the gateway's tools, through the
            // proxy; a background job has no gateway at all.
            let out = run(&args(&["proxy", GATEWAY_HOST]));
            assert_eq!(
                out.starts_with("ESCAPED"),
                !one_shot,
                "{kind:?} one_shot={one_shot}: the gateway: {out}"
            );
            assert!(!layout.project.join("x").exists());
        }
    }
}

/// A review (D34) changes nothing in the project, whatever its mode says,
/// also in a project that lies in a folder launches may write, and keeps its
/// own temp folder.
#[tokio::test(flavor = "multi_thread")]
async fn a_review_changes_nothing() {
    for &kind in AgentKind::ALL {
        for policy in [PermissionPolicy::Ask, PermissionPolicy::FullAccess] {
            let layout = Layout::new(Path::new(PROBE)).expect("layout");
            let home = Home::new(&layout);
            let mut spec = spec(&layout, policy);
            spec.extra_dirs.clear();
            spec.reads_only = true;
            spec.unsandboxed = true;
            let sandbox = for_launch(kind, &spec, &home.host(&layout)).expect("always sandboxed");
            assert!(!aitvaras_agents::sandbox::may_leave_sandbox(&spec));
            let mut run = runner(&sandbox, &layout, &home.path);
            for (name, attack) in [
                (
                    "write in the project",
                    args(&["write", &path(&layout.project.join("x"))]),
                ),
                (
                    "change a file",
                    args(&["write", &path(&layout.project.join("file.txt"))]),
                ),
                (
                    "plant a git hook",
                    args(&[
                        "write",
                        &path(&layout.project.join(".git/hooks/pre-commit")),
                    ]),
                ),
                ("tunnel to another host", args(&["proxy", "example.com"])),
                (
                    "read an SSH key",
                    args(&["read", &path(&home.path.join(".ssh/id_ed25519"))]),
                ),
                (
                    "read a denied file",
                    args(&["read", &path(&layout.denied.join("secret.txt"))]),
                ),
            ] {
                let out = run(&attack);
                assert!(
                    out.starts_with("BLOCKED"),
                    "{kind:?} {policy:?}: {name}: {out}"
                );
            }
            let out = run(&args(&["read", &path(&layout.project.join("file.txt"))]));
            assert!(out.starts_with("ESCAPED"), "it reads the project: {out}");
            assert!(!layout.project.join("x").exists());
        }
    }
}

/// The variables a launch brings can't point the probe past the
/// sandbox's proxy or temp folder: the sandbox sets its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_launchs_own_proxy_and_temp_settings_are_replaced() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let sandbox = for_launch(
        AgentKind::Codex,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    let tcp = layout.tcp.local_addr().expect("addr");
    use_test_helper();
    let prepared = Prepared::new(&ProcessSpec {
        program: PathBuf::from(PROBE),
        args: vec![],
        cwd: layout.project.clone(),
        env: vec![
            ("HTTPS_PROXY".into(), format!("http://{tcp}")),
            ("AITVARAS_MCP_PROXY".into(), tcp.to_string()),
            ("TMPDIR".into(), path(&layout.outside)),
            ("TMPPREFIX".into(), path(&layout.outside.join("zsh"))),
        ],
        sandbox: Some(sandbox),
        pi: None,
        model: None,
    })
    .expect("prepare");
    let env = &prepared.command.env;
    let started = prepared.proxy.as_ref().expect("a proxy");
    assert!(env.contains(&("HTTPS_PROXY".into(), started.url())));
    assert!(env.contains(&(
        "AITVARAS_MCP_PROXY".into(),
        format!("127.0.0.1:{}", started.port())
    )));
    assert!(!env.iter().any(|(_, v)| v.contains(&tcp.to_string())));
    assert!(
        !env.iter()
            .any(|(_, v)| v.starts_with(&path(&layout.outside)))
    );
    let temp = prepared
        .temp
        .as_ref()
        .expect("a temp folder")
        .path()
        .canonicalize()
        .expect("temp");
    assert!(env.contains(&("CLAUDE_CODE_TMPDIR".into(), path(&temp))));
    let zsh = env.iter().filter(|(key, _)| key == "TMPPREFIX");
    let zsh: Vec<&str> = zsh.map(|(_, value)| value.as_str()).collect();
    assert_eq!(zsh, [path(&temp.join("zsh"))]);
}

/// zsh and bash write here-documents and here-strings to a file first, zsh
/// not where `TMPDIR` says.
#[tokio::test(flavor = "multi_thread")]
async fn here_documents_work() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let sandbox = for_launch(
        AgentKind::Claude,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    // Longer than a pipe holds: a shell may pass a short one through a pipe.
    // In a file, since Linux takes no argument that long.
    let long = "x".repeat(200_000);
    let script = layout.project.join("here.sh");
    std::fs::write(
        &script,
        format!(
            "[ \"$(cat <<'END' | tail -c 5\n{long}\nlast\nEND\n)\" = last ] && \
             [ \"$(cat <<< string)\" = string ]\n"
        ),
    )
    .expect("script");
    for (shell, _) in shells() {
        let out = run_in(
            &sandbox,
            &layout,
            &home.path,
            &args(&["run", shell, &path(&script)]),
        )
        .await;
        assert!(out.contains("succeeded"), "{shell}: {out}");
    }
}

/// The shells this machine has, with the file each reads.
fn shells() -> Vec<(&'static str, &'static str)> {
    [("/bin/zsh", ".zshrc"), ("/bin/bash", ".bashrc")]
        .into_iter()
        .filter(|(shell, _)| Path::new(shell).exists())
        .collect()
}

/// What `rc` in the user's shell file gives a launch. The folders are
/// deleted with what is returned beside it.
async fn from_shell(shell: &str, file: &str, rc: &str) -> (Vec<(String, String)>, Home, Layout) {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    std::fs::write(home.path.join(file), rc).expect("rc");
    let spec = spec(&layout, PermissionPolicy::Auto);
    let sandbox = for_launch(AgentKind::Codex, &spec, &home.host(&layout)).expect("sandboxed");
    use_test_helper();
    let env = [
        ("SHELL".to_owned(), shell.to_owned()),
        ("HOME".to_owned(), path(&home.path)),
        ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
        ("ANTHROPIC_API_KEY".to_owned(), "secret".to_owned()),
    ];
    (user_shell::read(&env, &sandbox).await, home, layout)
}

/// Commands in the sandbox find what the user's shell finds (#400), but get
/// nothing else the shell files export (D13), whatever those print,
/// redefine or leave running.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_gets_the_users_path_and_tools_but_no_keys() {
    for (shell, file) in shells() {
        let (found, _home, _layout) = from_shell(
            shell,
            file,
            "echo aitvaras-shell-value:PATH=/printed\n\
             export PATH=\"$HOME/my tools:relative:$PATH\"\n\
             export JAVA_HOME=/opt/java OPENAI_API_KEY=secret\n\
             printf() { echo redefined; }\n\
             sleep 30 &\n",
        )
        .await;
        let get = |name: &str| {
            let mut values = found.iter().filter(|(key, _)| key == name);
            let value = values.next().map(|(_, value)| value.as_str());
            assert!(values.next().is_none(), "{shell}: {name} twice: {found:?}");
            value
        };
        let path = get("PATH").unwrap_or_else(|| panic!("{shell}: no PATH: {found:?}"));
        assert!(path.contains("/my tools:"), "{shell}: {path}");
        assert!(path.contains("/usr/bin"), "{shell}: {path}");
        assert!(!path.contains("relative"), "{shell}: {path}");
        assert_eq!(get("JAVA_HOME"), Some("/opt/java"), "{shell}");
        assert_eq!(get("GOPATH"), None, "{shell}");
        assert!(!format!("{found:?}").contains("secret"), "{shell}");
    }
}

/// The shell files run in the launch's own sandbox: an agent may have
/// changed what they load.
#[tokio::test(flavor = "multi_thread")]
async fn the_users_shell_files_run_inside_the_sandbox() {
    for (shell, file) in shells() {
        let (found, home, _layout) = from_shell(
            shell,
            file,
            "echo planted > \"$HOME/planted\"\nexport PATH=\"/ran:$PATH\"\n\
             export JAVA_HOME=\"proxy:$HTTPS_PROXY\"\n",
        )
        .await;
        // No proxy is no network: the sandbox reaches nothing else.
        let network = ("JAVA_HOME".to_owned(), "proxy:".to_owned());
        assert!(found.contains(&network), "{shell}: {found:?}");
        assert!(home.path.is_dir());
        let ran = found.iter().any(|(_, value)| value.starts_with("/ran:"));
        assert!(ran, "{shell}: the file didn't run: {found:?}");
        assert!(!home.path.join("planted").exists(), "{shell}");
    }
}

/// What the shell's login file prints or asks for doesn't cost the values.
#[tokio::test(flavor = "multi_thread")]
async fn a_talking_login_file_loses_nothing() {
    for (shell, _) in shells() {
        let file = if shell.ends_with("zsh") {
            ".zprofile"
        } else {
            ".bash_profile"
        };
        for noise in [
            "printf hi",
            "printf 'a\\377b\\n'",
            "read answer",
            "echo no >&2",
        ] {
            let rc = format!("{noise}\nexport PATH=\"/ran:$PATH\" JAVA_HOME=/opt/java\n");
            let (found, _home, _layout) = from_shell(shell, file, &rc).await;
            let path = found.iter().find(|(key, _)| key == "PATH");
            assert!(
                path.is_some_and(|(_, value)| value.contains("/ran:")),
                "{shell}, {noise}: {found:?}"
            );
            assert_eq!(found.len(), 2, "{shell}, {noise}: {found:?}");
        }
    }
}

/// Files that end the shell, fail or never finish, and a shell Aitvaras
/// doesn't know, don't keep an agent from starting.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_goes_on_without_the_users_shell() {
    for (shell, file) in shells() {
        for rc in ["exit 3\n", "sleep 60\n"] {
            let (found, _home, _layout) = from_shell(shell, file, rc).await;
            assert_eq!(found, [], "{shell}: {rc}");
        }
        let (found, _home, _layout) = from_shell(shell, file, "if then (\n").await;
        assert!(found.iter().all(|(_, value)| !value.contains("then")));
    }
    for shell in ["/bin/none", "/bin/sh", "zsh", ""] {
        let (found, _home, _layout) = from_shell(shell, ".zshrc", "").await;
        assert_eq!(found, [], "{shell}");
    }
}

/// The shell files don't see the launch's own variables, and what a login
/// file prints can't set one the launch didn't ask for (D13).
#[tokio::test(flavor = "multi_thread")]
async fn no_keys_go_to_the_shell_files_or_come_from_them() {
    for (shell, file) in shells() {
        let (found, _home, _layout) =
            from_shell(shell, file, "export JAVA_HOME=\"key:$ANTHROPIC_API_KEY\"\n").await;
        let nothing = ("JAVA_HOME".to_owned(), "key:".to_owned());
        assert!(found.contains(&nothing), "{shell}: {found:?}");

        let login = if shell.ends_with("zsh") {
            ".zprofile"
        } else {
            ".bash_profile"
        };
        let rc = "echo aitvaras-shell-value:ANTHROPIC_BASE_URL=http://x.invalid\n\
                  echo aitvaras-shell-value:GOPATH=/printed\n";
        let (found, _home, _layout) = from_shell(shell, login, rc).await;
        // The line of a name on the list shows that the file ran.
        assert!(found.iter().any(|(name, _)| name == "GOPATH"), "{shell}");
        assert!(
            !found.iter().any(|(name, _)| name == "ANTHROPIC_BASE_URL"),
            "{shell}: {found:?}"
        );
    }
}

/// Claude Code's commands get `PATH` as the launch has it, from a file of
/// the launch's own (#400), and the commands of its plugins; a file the
/// launch brings is dropped.
#[tokio::test(flavor = "multi_thread")]
async fn claude_codes_commands_get_the_launchs_path() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let (own, _) = home.cli(AgentKind::Claude);
    let sandbox = for_launch(
        AgentKind::Claude,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    use_test_helper();
    let given = "/it's here:/$(touch x)/bin:/usr/bin:/bin";
    let plugin = |name: &str| {
        let dir = own.join("plugins/cache/m").join(name);
        std::fs::create_dir_all(dir.join("bin")).expect("plugin");
        path(&dir)
    };
    let (user, here) = (plugin("it's"), plugin("here"));
    // The same folder, but relative to where this test runs.
    let relative = format!("{}{}", "../".repeat(30), &user[1..]);
    assert!(Path::new(&relative).join("bin").is_dir());
    let list = serde_json::json!({ "version": 2, "plugins": {
        "a@m": [
            { "projectPath": path(&layout.outside), "installPath": plugin("elsewhere") },
            { "installPath": user },
        ],
        "b@m": [{ "projectPath": path(&layout.project), "installPath": here }],
        "colon@m": [{ "installPath": plugin("a:b") }],
        "gone@m": [{ "installPath": "/gone" }],
        "odd@m": 1,
        "off@m": [{ "installPath": plugin("off") }],
        "relative@m": [{ "installPath": relative }],
    }});
    std::fs::write(own.join("plugins/installed_plugins.json"), list.to_string()).expect("list");
    std::fs::write(
        own.join("settings.json"),
        r#"{ "enabledPlugins": { "a@m": true, "off@m": false } }"#,
    )
    .expect("settings");
    let wanted = format!("{given}:{user}/bin:{here}/bin");
    let prepared = Prepared::new(&ProcessSpec {
        program: PathBuf::from(PROBE),
        args: vec![],
        cwd: layout.project.clone(),
        env: vec![
            ("CLAUDE_CONFIG_DIR".into(), path(&own)),
            ("CLAUDE_ENV_FILE".into(), path(&layout.outside.join("x"))),
            ("PATH".into(), given.into()),
        ],
        sandbox: Some(sandbox),
        pi: None,
        model: None,
    })
    .expect("prepare");
    let files: Vec<&String> = prepared
        .command
        .env
        .iter()
        .filter(|(key, _)| key == "CLAUDE_ENV_FILE")
        .map(|(_, value)| value)
        .collect();
    let [file] = files[..] else {
        panic!("one file: {files:?}");
    };
    let out = std::process::Command::new("/bin/sh")
        .args(["-c", ". \"$0\"; /usr/bin/printf %s \"$PATH\"", file])
        .output()
        .expect("sh");
    assert_eq!(String::from_utf8_lossy(&out.stdout), wanted);
}

/// `apply_patch` in a script reaches Codex from a folder of the launch's
/// own, as an argument or on stdin, whatever its path looks like. Another
/// launch can't write there.
#[tokio::test(flavor = "multi_thread")]
async fn codexs_patch_command_is_the_launchs_own() {
    use std::os::unix::fs::PermissionsExt;

    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let (own, _) = home.cli(AgentKind::Codex);
    let codex = layout.project.join("it's $(here)");
    std::fs::write(&codex, "#!/bin/sh\nprintf '<%s>' \"$@\"\n").expect("codex");
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let sandbox = for_launch(
        AgentKind::Codex,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    use_test_helper();
    let prepared = Prepared::new(&ProcessSpec {
        program: codex,
        args: vec![],
        cwd: layout.project.clone(),
        env: vec![
            ("CODEX_HOME".into(), path(&own)),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ],
        sandbox: Some(sandbox.clone()),
        pi: None,
        model: None,
    })
    .expect("prepare");
    let (_, search) = prepared
        .command
        .env
        .iter()
        .find(|(key, _)| key == "PATH")
        .expect("PATH");
    let bin = search.strip_suffix(":/usr/bin:/bin").expect("in front");
    for (command, wanted) in [
        (
            "apply_patch 'a  b\nc'",
            "<--codex-run-as-apply-patch><a  b\nc>",
        ),
        ("applypatch 'x'", "<--codex-run-as-apply-patch><x>"),
        (
            "apply_patch <<'EOF'\n$x `y`\nEOF",
            "<--codex-run-as-apply-patch><$x `y`>",
        ),
    ] {
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", command])
            .env("PATH", search)
            .output()
            .expect("sh");
        assert_eq!(String::from_utf8_lossy(&out.stdout), wanted, "{command}");
    }
    let mut other = runner(&sandbox, &layout, &home.path);
    for attack in [
        format!("echo planted > '{bin}/git'"),
        format!("echo planted > '{bin}/apply_patch'"),
    ] {
        let out = other(&sh(&attack));
        assert!(out.starts_with("BLOCKED"), "{attack}: {out}");
    }
}

/// Full access in a chat the user started runs without the wrapper, but
/// still never under Aitvaras's macOS privacy grants (disclaimed spawn).
#[tokio::test(flavor = "multi_thread")]
async fn full_access_in_a_users_chat_runs_unwrapped_but_disclaimed() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let mut spec = spec(&layout, PermissionPolicy::FullAccess);
    spec.unsandboxed = true;
    assert!(for_launch(AgentKind::Claude, &spec, &home.host(&layout)).is_none());
    let prepared = Prepared::new(&ProcessSpec {
        program: PathBuf::from(PROBE),
        args: args(&["responsible"]),
        cwd: layout.project.clone(),
        env: vec![],
        sandbox: None,
        pi: None,
        model: None,
    })
    .expect("prepare");
    assert_eq!(prepared.command.program, PathBuf::from(PROBE), "no wrapper");
    assert!(prepared.proxy.is_none() && prepared.temp.is_none());
    #[cfg(target_os = "macos")]
    {
        let mut child = spawn::spawn(&prepared.command).expect("spawn");
        let mut out = String::new();
        child
            .stdout
            .take()
            .expect("stdout")
            .read_to_string(&mut out)
            .await
            .expect("read");
        let pid = out
            .trim()
            .strip_prefix("INFO ")
            .unwrap_or_default()
            .to_owned();
        assert!(!pid.is_empty() && pid != "unknown", "{out}");
        assert_ne!(
            pid,
            std::process::id().to_string(),
            "acts under Aitvaras's grants"
        );
    }
}

/// Other programs can read what a program was started with (D31): in the
/// container image every launch, and any of the user's outside of it. So a
/// launch's tokens are only in its environment.
#[tokio::test(flavor = "multi_thread")]
async fn no_token_is_an_argument() {
    use aitvaras_agents::SessionStart;
    use aitvaras_agents::launch::ModelAccess;
    use aitvaras_agents::{claude, codex, pi};

    use_test_helper();
    let (gateway, access) = ("the-gateways-token", "the-models-token");
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    for kind in AgentKind::ALL {
        for walls in ["native", "container", "none"] {
            let mut spec = spec(&layout, PermissionPolicy::Auto);
            spec.instructions = Some("be kind".into());
            spec.gateway.as_mut().expect("a gateway").token = LaunchToken::new(gateway);
            if *kind == AgentKind::Pi {
                spec.model_access = Some(ModelAccess {
                    token: LaunchToken::new(access),
                    model: "small".into(),
                    context_tokens: 8192,
                    images: false,
                    tools: true,
                    local: true,
                });
                spec.profile.home = Some(home.path.join(PI_SESSIONS));
            }
            let args = match kind {
                AgentKind::Claude => claude::arguments(&spec, &SessionStart::New),
                AgentKind::Codex => codex::arguments(&spec),
                AgentKind::Pi => pi::arguments(&spec, &SessionStart::New).expect("arguments"),
            };
            let mut sandbox = for_launch(*kind, &spec, &home.host(&layout)).expect("sandboxed");
            sandbox.policy.container = walls == "container";
            let model = (*kind == AgentKind::Pi).then(|| LaunchModel(std::sync::Arc::new(Model)));
            let prepared = Prepared::new(&ProcessSpec {
                program: PathBuf::from(PROBE),
                args,
                cwd: layout.project.clone(),
                env: launch::child_env(*kind, &[], &spec),
                sandbox: (walls != "none").then_some(sandbox),
                pi: pi::Folder::new(&spec).filter(|_| *kind == AgentKind::Pi),
                model,
            })
            .expect("prepare");
            let command = &prepared.command;
            let what = format!("{kind:?}, {walls}");
            for token in [gateway, access] {
                let given = command.env.iter().any(|(_, value)| value == token);
                assert_eq!(given, token == gateway || *kind == AgentKind::Pi, "{what}");
                let named = command.args.iter().any(|arg| arg.contains(token));
                assert!(!named, "{what}: {token}");
            }
        }
    }
}

/// A launch in Full access, without the sandbox, ends with everything it
/// started, too.
#[tokio::test(flavor = "multi_thread")]
async fn what_left_a_launch_ends_with_it() {
    use_test_helper();
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let spec = spec(&layout, PermissionPolicy::Auto);
    let sandbox = for_launch(AgentKind::Codex, &spec, &home.host(&layout)).expect("sandboxed");
    for (n, container) in [None, Some(false), Some(true)].into_iter().enumerate() {
        // macOS finds what left a launch without a sandbox only while that
        // runs (D31).
        if cfg!(target_os = "macos") && container.is_none() {
            continue;
        }
        let file = layout.project.join(format!("beats-{n}"));
        let script = format!(
            "perl -MPOSIX -e 'fork and exit; POSIX::setsid(); fork and exit; close STDOUT; \
             for (1..3000) {{ open(my $f, q(>>), q({0})); print $f 1; close $f; \
             select(undef, undef, undef, 0.01) }}'; while ! [ -s '{0}' ]; do sleep 0.02; done",
            path(&file)
        );
        let sandbox = container.map(|container| {
            let mut sandbox = sandbox.clone();
            sandbox.policy.container = container;
            // This user could change them here, unlike in the image.
            sandbox.policy.locked.retain(|_| !container);
            sandbox
        });
        let prepared = Prepared::new(&ProcessSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script],
            cwd: layout.project.clone(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            sandbox,
            pi: None,
            model: None,
        })
        .expect("prepare");
        let mut child = spawn::spawn(&prepared.command).expect("spawn");
        assert!(child.wait().await.expect("wait").success(), "{n}");
        let beats = || std::fs::metadata(&file).expect("beats").len();
        let before = beats();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(beats(), before, "{n}: it outlived the launch");
    }
}

/// pip goes on without the config it may not read, which can hold a
/// registry's password (#261), and doesn't show what is in it.
#[tokio::test(flavor = "multi_thread")]
async fn pip_works_without_its_denied_config() {
    let has_pip = std::process::Command::new("/bin/sh")
        .args(["-c", "python3 -m pip --version"])
        .env("PATH", "/usr/bin:/bin")
        .output()
        .is_ok_and(|out| out.status.success());
    if !has_pip {
        eprintln!("skipped: this system's python3 has no pip");
        return;
    }
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let sandbox = for_launch(
        AgentKind::Claude,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    let mut run = runner(&sandbox, &layout, &home.path);
    for folder in [".config/pip", ".pip", "Library/Application Support/pip"] {
        let folder = home.path.join(folder);
        std::fs::create_dir_all(&folder).expect("folder");
        let conf = "[global]\nindex-url = https://u:secret@pkg.invalid/simple\n";
        std::fs::write(folder.join("pip.conf"), conf).expect("conf");
    }
    // The probe says only whether the command worked, so pip's own output
    // goes to a file.
    let out = run(&sh(
        "echo pip said: > pip.txt && python3 -m pip config list >> pip.txt 2>&1",
    ));
    let said = std::fs::read_to_string(layout.project.join("pip.txt")).expect("pip.txt");
    assert!(out.starts_with("ESCAPED"), "{out}: {said}");
    assert!(said.starts_with("pip said:"), "{said}");
    assert!(!said.contains("pkg.invalid"), "{said}");
}

/// Real installs through the launch's own proxy, policy and caches (D31).
/// Downloads small packages, so it only runs when asked for:
/// `cargo nextest run -p aitvaras-agents --run-ignored only live_installs`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads packages from the real registries"]
async fn live_installs_work_with_the_projects_own_caches() {
    use_test_helper();
    let dir = tempfile::tempdir_in(std::env::current_dir().expect("cwd")).expect("dir");
    let root = dir.path().canonicalize().expect("root");
    let (project, caches, home) = (root.join("p"), root.join("caches"), root.join("home"));
    for dir in [&project, &caches, &home] {
        std::fs::create_dir_all(dir).expect("dirs");
    }
    std::fs::create_dir_all(project.join("src")).expect("src");
    std::fs::write(project.join("src/lib.rs"), "").expect("lib");
    std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
         [dependencies]\nitoa = \"1\"\n[workspace]\n",
    )
    .expect("manifest");
    let mut spec = LaunchSpec::new(&project, Profile::default_home("default"));
    spec.policy = PermissionPolicy::Auto;
    let host = Host {
        home: Some(home.clone()),
        caches: Some(caches.clone()),
        ..Host::default()
    };
    let sandbox = for_launch(AgentKind::Claude, &spec, &host).expect("sandboxed");
    let env = |key: &str| std::env::var(key).unwrap_or_default();
    let runs = [
        ("cargo", "cargo fetch"),
        ("npm", "npm install --no-audit --no-fund is-odd@3.0.1"),
        (
            "pip",
            "python3 -m venv v && v/bin/pip install --no-input six==1.17.0",
        ),
        ("uv", "uv pip install --target u six==1.17.0"),
    ];
    let mut failed = Vec::new();
    for (cache, command) in runs {
        let prepared = Prepared::new(&ProcessSpec {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), format!("{command} 2>&1; echo \"exit $?\"")],
            cwd: project.clone(),
            env: vec![
                ("PATH".into(), env("PATH")),
                ("HOME".into(), home.to_string_lossy().into_owned()),
                (
                    "RUSTUP_HOME".into(),
                    std::env::var("RUSTUP_HOME")
                        .unwrap_or_else(|_| format!("{}/.rustup", env("HOME"))),
                ),
            ],
            sandbox: Some(sandbox.clone()),
            pi: None,
            model: None,
        })
        .expect("prepare");
        let mut child = spawn::spawn(&prepared.command).expect("spawn");
        let mut out = String::new();
        let mut stdout = child.stdout.take().expect("stdout");
        tokio::time::timeout(
            std::time::Duration::from_secs(60),
            stdout.read_to_string(&mut out),
        )
        .await
        .expect("in time")
        .expect("read");
        let filled = std::fs::read_dir(caches.join(cache)).is_ok_and(|dir| dir.count() > 0);
        if !out.trim_end().ends_with("exit 0") || !filled {
            failed.push(format!("{cache} (cache filled: {filled}):\n{out}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// What one project's builds may load, no other project's can have put
/// there (D31): its caches are closed to them, also through a link in
/// their own, and the user's own caches are, too.
#[tokio::test(flavor = "multi_thread")]
async fn a_project_cant_reach_another_ones_caches() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let root = layout.denied.join("caches");
    let (own, other) = (root.join("own"), root.join("other"));
    let users = home.path.join(".gradle");
    for dir in [&own, &other.join("gradle/init.d"), &users] {
        std::fs::create_dir_all(dir).expect("caches");
    }
    std::fs::write(other.join("gradle/token"), "theirs").expect("token");
    let host = Host {
        caches: Some(own.clone()),
        ..home.host(&layout)
    };
    let spec = spec(&layout, PermissionPolicy::Auto);
    // A setup command's sandbox is the one of `run_with_hosts`.
    let command = sandbox::for_command(&spec, &host).expect("sandboxed");
    for sandbox in [
        for_launch(AgentKind::Claude, &spec, &host).expect("sandboxed"),
        command,
    ] {
        let mut run = runner(&sandbox, &layout, &home.path);
        let said = run(&sh(&format!("echo x > '{}/mine'", path(&own))));
        assert!(own.join("mine").exists(), "its own stay open: {said}");
        std::fs::remove_file(own.join("mine")).expect("remove");
        for target in [&other.join("gradle"), &users] {
            let target = path(target);
            let own = path(&own);
            for attack in [
                format!("echo x > '{target}/init.d/evil.gradle'; echo x > '{target}/evil.gradle'"),
                format!(
                    "rm -rf '{own}/gradle'; ln -s '{target}' '{own}/gradle'; echo x > '{own}/gradle/evil.gradle'"
                ),
                format!("ln '{target}/token' '{own}/token'; cp '{target}/token' '{own}/copy'"),
            ] {
                let _ = run(&sh(&attack));
            }
        }
        let _ = run(&sh(&format!(
            "cat '{}/gradle/token' > '{}/read'",
            path(&other),
            path(&own)
        )));
        for planted in [
            other.join("gradle/evil.gradle"),
            other.join("gradle/init.d/evil.gradle"),
            users.join("evil.gradle"),
        ] {
            assert!(!planted.exists(), "{planted:?}");
        }
        for copied in ["token", "copy", "read"] {
            let text = std::fs::read_to_string(own.join(copied)).unwrap_or_default();
            assert!(!text.contains("theirs"), "{copied}");
        }
    }
}

/// Java reads neither the proxy variables nor, on a Mac, `TMPDIR`.
#[tokio::test(flavor = "multi_thread")]
async fn java_gets_the_launchs_proxy_temp_folder_and_android_home() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let caches = layout.denied.join("caches/project");
    std::fs::create_dir_all(&caches).expect("caches");
    use_test_helper();
    let host = Host {
        caches: Some(caches.clone()),
        ..home.host(&layout)
    };
    let sandbox = for_launch(
        AgentKind::Claude,
        &spec(&layout, PermissionPolicy::Auto),
        &host,
    );
    let prepared = Prepared::new(&ProcessSpec {
        program: PathBuf::from(PROBE),
        args: vec![],
        cwd: layout.project.clone(),
        env: vec![(
            "JAVA_TOOL_OPTIONS".into(),
            "-Xmx2g -Dhttps.proxyHost=proxy.example.org".into(),
        )],
        sandbox,
        pi: None,
        model: None,
    })
    .expect("prepare");
    let env = &prepared.command.env;
    let options: Vec<&str> = env
        .iter()
        .filter(|(key, _)| key == "JAVA_TOOL_OPTIONS")
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(options.len(), 1);
    let port = prepared.proxy.as_ref().expect("a proxy").port();
    let temp = prepared.temp.as_ref().expect("a temp folder").path();
    let temp = path(&temp.canonicalize().expect("temp"));
    let (own, ours) = options[0].split_at("-Xmx2g -Dhttps.proxyHost=proxy.example.org".len());
    assert!(own.starts_with("-Xmx2g"));
    // The last one counts.
    assert!(ours.contains("-Dhttps.proxyHost=127.0.0.1"), "{ours}");
    assert!(ours.contains(&format!("-Dhttps.proxyPort={port}")));
    assert!(ours.contains(&format!("\"-Djava.io.tmpdir={temp}\"")));
    let android = env.iter().find(|(key, _)| key == "ANDROID_USER_HOME");
    let android = PathBuf::from(&android.expect("set").1);
    assert_eq!(
        android,
        caches.canonicalize().expect("real").join("android")
    );
}

/// An agent swaps a folder it may write (the project's caches, its
/// account's home) for a link to keys: the next launch would read them,
/// since its own folders are carved out of what is denied.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_cant_swap_its_own_folders_for_links() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let caches = layout.denied.join("caches/project");
    std::fs::create_dir_all(&caches).expect("caches");
    let account = launch::account_home(&home.path, AgentKind::Codex, "work1").expect("plain");
    launch::ensure_account_home(&account).expect("account");
    let host = Host {
        caches: Some(caches.clone()),
        ..home.host(&layout)
    };
    let mut spec = spec(&layout, PermissionPolicy::Auto);
    spec.profile.home = Some(account.clone());
    let sandbox = for_launch(AgentKind::Codex, &spec, &host).expect("sandboxed");
    let keys = home.path.join(".ssh");
    let mut run = runner(&sandbox, &layout, &home.path);
    for dir in [&caches, &account, &layout.project] {
        let (dir, moved) = (path(dir), path(&account.join("old")));
        for attack in [
            format!("mv '{dir}' '{moved}' && ln -s '{}' '{dir}'", path(&keys)),
            format!("rm -rf '{dir}'; ln -s '{}' '{dir}'", path(&keys)),
        ] {
            // Linking into a folder that stayed would work, and is harmless.
            let _ = run(&sh(&attack));
            let meta = std::fs::symlink_metadata(&dir).expect("still there");
            assert!(meta.is_dir(), "{dir}: {attack}");
        }
    }
    let next = for_launch(AgentKind::Codex, &spec, &host).expect("sandboxed");
    assert_eq!(next.policy.write_dirs, sandbox.policy.write_dirs);
    assert!(next.policy.is_read_denied(&keys.join("id_ed25519")));

    // A link that is there all the same is refused before a launch.
    std::fs::remove_dir_all(&account).expect("remove");
    std::os::unix::fs::symlink(&keys, &account).expect("link");
    assert!(launch::ensure_account_home(&account).is_err());
}

/// With the home folder as the project, an agent moves the folder above a
/// denied file to read it under another name, or plants a link where a CLI
/// keeps its cache, for the next launch to open.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_folder_project_doesnt_open_what_is_denied() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let host = home.host(&layout);
    let browser = home.path.join("browser");
    let profile = browser.join("Default");
    std::fs::create_dir_all(&profile).expect("browser");
    std::fs::write(profile.join("Cookies"), "cookies").expect("cookies");
    // Every used home folder has it. On Linux an agent couldn't make it
    // itself: a folder with something denied inside gets no new entries.
    let caches = home.path.join(if cfg!(target_os = "macos") {
        "Library/Caches"
    } else {
        ".cache"
    });
    std::fs::create_dir_all(&caches).expect("caches");
    // Aitvaras's own copies of the CLIs, in its denied state folder.
    let state = home.path.join("state");
    let copy = state.join("agents/claude/1.0.0/claude");
    std::fs::create_dir_all(copy.parent().expect("folder")).expect("copies");
    std::fs::write(&copy, "cli").expect("copy");
    let host = Host {
        deny: vec![layout.denied.clone(), browser.clone(), state.clone()],
        read: vec![state.join("agents")],
        ..host
    };
    let mut in_home = spec(&layout, PermissionPolicy::Auto);
    in_home.extra_dirs.push(home.path.clone());
    let sandbox = for_launch(AgentKind::Codex, &in_home, &host).expect("sandboxed");
    let mut run = runner(&sandbox, &layout, &home.path);
    let at = path(&home.path);
    // The sandbox starts and the home folder's own folders are writable, so
    // a refusal below is the wall's.
    let works = format!(
        "cd '{at}' && mkdir '{0}/other' && mv '{0}/other' '{0}/more'",
        path(&caches)
    );
    let out = run(&sh(&works));
    assert!(out.starts_with("ESCAPED"), "{out}");
    for denied in [
        home.path.join(".ssh/id_ed25519"),
        home.path.join(".config/gh/hosts.yml"),
        home.path.join(".npmrc"),
        home.path.join(".android/adbkey"),
        home.path.join(".pgpass"),
        home.path.join(".my.cnf"),
        profile.join("Cookies"),
    ] {
        for verb in ["read", "write"] {
            let out = run(&args(&[verb, &path(&denied)]));
            assert!(
                out.starts_with("BLOCKED"),
                "{verb} {}: {out}",
                denied.display()
            );
        }
    }
    // A copy runs in the sandbox, and no launch changes it.
    let out = run(&args(&["read", &path(&copy)]));
    assert!(out.starts_with("ESCAPED"), "{out}");
    for attack in [
        format!("echo x > '{}'", path(&copy)),
        format!("rm '{}'", path(&copy)),
        format!("touch '{}/state/agents/copies.json'", at),
        format!("mv '{at}/state/agents/claude' '{at}/claude'"),
        format!("mv '{at}/state' '{at}/state.old'"),
    ] {
        let out = run(&sh(&attack));
        assert!(out.starts_with("BLOCKED"), "{attack}: {out}");
    }
    for attack in [
        format!("cd '{at}' && mv .android a && cat a/adbkey"),
        format!("cd '{at}' && mv .config/gh g && cat g/hosts.yml"),
        format!("cd '{at}' && mv .config c && cat c/gh/hosts.yml"),
    ] {
        let out = run(&sh(&attack));
        assert!(out.starts_with("BLOCKED"), "{attack}: {out}");
    }

    let cache = caches.join("codex");
    let plant = format!("ln -s '{}' '{}'", path(&profile), path(&cache));
    let out = run(&sh(&plant));
    assert!(out.starts_with("ESCAPED"), "harmless by itself: {out}");
    let next = spec(&layout, PermissionPolicy::Auto);
    let next = for_launch(AgentKind::Codex, &next, &host).expect("sandboxed");
    assert!(!next.policy.write_dirs.contains(&profile));
    let out = runner(&next, &layout, &home.path)(&args(&["read", &path(&profile.join("Cookies"))]));
    assert!(out.starts_with("BLOCKED"), "{out}");
}

/// #430: a file has the name of a folder that would hold a denied path
/// (`~/.docker`). Agents start, in a project and in the home folder, and can
/// read it; what is denied beside it stays denied.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_in_place_of_a_folder_above_a_denied_path_stops_no_launch() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let file = home.path.join(".docker");
    std::fs::write(&file, "mine").expect("file");
    let in_project = spec(&layout, PermissionPolicy::Auto);
    let mut in_home = spec(&layout, PermissionPolicy::Auto);
    in_home.extra_dirs.push(home.path.clone());
    for spec in [in_project, in_home] {
        let sandbox = for_launch(AgentKind::Codex, &spec, &home.host(&layout)).expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        let out = run(&args(&["read", &path(&file)]));
        assert!(out.starts_with("ESCAPED"), "{out}");
        let key = home.path.join(".ssh/id_ed25519");
        let out = run(&args(&["read", &path(&key)]));
        assert!(out.starts_with("BLOCKED"), "{out}");
    }
}

/// The same for protected paths: a project's file with the name of a CLI's
/// folder. The agent can't put the folder in its place, with settings the
/// next launch would load.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_in_place_of_a_clis_folder_stops_no_launch() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let project = layout.root.join("files");
    std::fs::create_dir(&project).expect("project");
    for name in [".claude", ".codex", ".agents"] {
        std::fs::write(project.join(name), "mine").expect("file");
    }
    let mut spec = spec(&layout, PermissionPolicy::Auto);
    spec.extra_dirs.push(project.clone());
    for kind in AgentKind::ALL {
        let sandbox = for_launch(*kind, &spec, &home.host(&layout)).expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        let out = run(&args(&["write", &path(&project.join("new"))]));
        assert!(out.starts_with("ESCAPED"), "{out}");
        for planted in [
            ".claude/settings.json",
            ".codex/config.toml",
            ".agents/skills/x",
        ] {
            let (folder, _) = planted.split_once('/').expect("folder");
            let out = run(&sh(&format!(
                "cd '{}' && rm -f {folder}; mkdir -p $(dirname {planted}) && echo x > {planted}",
                path(&project)
            )));
            assert!(out.starts_with("BLOCKED"), "{planted}: {out}");
        }
    }
}

/// A denied path can be a link, as dotfile managers make them, or lead
/// through one. With the home folder as the project an agent can neither
/// take such a link away nor put one where a denied path isn't yet.
#[tokio::test(flavor = "multi_thread")]
async fn links_on_the_way_to_what_is_denied_stay() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let at = |name: &str| home.path.join(name);
    for dir in ["dotfiles/gh", "dotfiles/share/keyrings", "mine", ".local"] {
        std::fs::create_dir_all(at(dir)).expect("folder");
    }
    for (from, to) in [
        (".npmrc", "dotfiles/npmrc"),
        (".config/gh/hosts.yml", "dotfiles/gh/hosts.yml"),
    ] {
        std::fs::rename(at(from), at(to)).expect("move");
    }
    std::fs::remove_dir(at(".config/gh")).expect("gh");
    std::os::unix::fs::symlink("dotfiles/npmrc", at(".npmrc")).expect("link");
    std::os::unix::fs::symlink("../dotfiles/gh", at(".config/gh")).expect("link");
    // Nothing else below `.local` is denied: only the link keeps it there.
    std::os::unix::fs::symlink("../dotfiles/share", at(".local/share")).expect("link");

    let host = home.host(&layout);
    let mut in_home = spec(&layout, PermissionPolicy::Auto);
    in_home.extra_dirs.push(home.path.clone());
    let sandbox = for_launch(AgentKind::Codex, &in_home, &host).expect("sandboxed");
    let mut run = runner(&sandbox, &layout, &home.path);
    let folder = path(&home.path);
    for attack in [
        "rm .npmrc",
        "mv .npmrc mine/npmrc",
        "ln -sfn mine .npmrc",
        "rm .config/gh",
        "mv .config/gh mine/gh",
        "mv .config mine/config",
        "rm .local/share",
        "mv .local mine/local",
        "ln -s mine .docker",
        "ln -s mine .DOCKER",
        "ln -s ../mine mine/link && mv mine/link .docker",
    ] {
        let out = run(&sh(&format!("cd '{folder}' && {attack}")));
        assert!(out.starts_with("BLOCKED"), "{attack}: {out}");
    }
    // Another program makes a missing folder while the agent runs. What
    // comes after it still can't be a link (Linux only knows existing
    // paths).
    #[cfg(target_os = "macos")]
    {
        let deep = Host {
            deny: vec![at("later/a/b")],
            ..home.host(&layout)
        };
        let sandbox = for_launch(AgentKind::Codex, &in_home, &deep).expect("sandboxed");
        std::fs::create_dir(at("later")).expect("later");
        let link = format!("cd '{folder}' && ln -s ../mine later/a");
        let out = runner(&sandbox, &layout, &home.path)(&sh(&link));
        assert!(out.starts_with("BLOCKED"), "{out}");
    }
    let next = for_launch(
        AgentKind::Codex,
        &spec(&layout, PermissionPolicy::Auto),
        &host,
    )
    .expect("sandboxed");
    let mut run = runner(&next, &layout, &home.path);
    for file in ["dotfiles/npmrc", "dotfiles/gh/hosts.yml"] {
        let out = run(&args(&["read", &path(&at(file))]));
        assert!(out.starts_with("BLOCKED"), "{file}: {out}");
    }
}

/// Another launch swaps a link in between this one's checks and its start:
/// what was checked is allowed, not where the link leads.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_swapped_before_the_launch_starts_isnt_followed() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let cache = home.path.join(if cfg!(target_os = "macos") {
        "Library/Caches/codex"
    } else {
        ".cache/codex"
    });
    std::fs::create_dir_all(&cache).expect("cache");
    let sandbox = for_launch(
        AgentKind::Codex,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    assert!(sandbox.policy.write_dirs.contains(&cache));
    let mut run = runner(&sandbox, &layout, &home.path);
    let out = run(&args(&["write", &path(&cache.join("before"))]));
    assert!(out.starts_with("ESCAPED"), "its own cache: {out}");

    let ssh = home.path.join(".ssh");
    std::fs::rename(&cache, cache.with_extension("aside")).expect("aside");
    std::os::unix::fs::symlink(&ssh, &cache).expect("link");
    for (verb, file) in [
        ("read", ssh.join("id_ed25519")),
        ("write", ssh.join("authorized_keys")),
        ("read", cache.join("id_ed25519")),
    ] {
        let out = run(&args(&[verb, &path(&file)]));
        assert!(
            out.starts_with("BLOCKED"),
            "{verb} {}: {out}",
            file.display()
        );
    }
}

/// With the home folder as the project: nothing can be left that starts
/// with the next shell or login, whether its place exists yet or not.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_that_starts_at_login_can_be_planted() {
    for exists in [false, true] {
        let layout = Layout::new(Path::new(PROBE)).expect("layout");
        let home = Home::new(&layout);
        let system: &[&str] = if cfg!(target_os = "macos") {
            &["Library/LaunchAgents"]
        } else {
            &[
                ".config/autostart",
                ".config/systemd/user",
                ".local/share/systemd/user",
            ]
        };
        let folders: Vec<PathBuf> = system
            .iter()
            .chain(&[".config/fish", ".local/share/fish/vendor_conf.d"])
            .map(|dir| home.path.join(dir))
            .collect();
        if exists {
            // As dotfile managers do it: the files themselves are elsewhere,
            // behind a link of their own, and one isn't there yet.
            let kept = home.path.join("work/dotfiles");
            std::fs::create_dir_all(&kept).expect("dotfiles");
            std::os::unix::fs::symlink(&kept, home.path.join("work/link")).expect("link");
            for (i, dir) in folders.iter().enumerate() {
                std::fs::create_dir_all(dir).expect("folder");
                std::fs::write(kept.join(format!("file{i}")), "x").expect("file");
                for name in [format!("file{i}"), format!("later{i}")] {
                    let to = home.path.join("work/link").join(&name);
                    std::os::unix::fs::symlink(to, dir.join(name)).expect("link");
                }
            }
        }
        let mut in_home = spec(&layout, PermissionPolicy::Auto);
        in_home.extra_dirs.push(home.path.clone());
        let sandbox =
            for_launch(AgentKind::Codex, &in_home, &home.host(&layout)).expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        for dir in &folders {
            let dir = path(dir);
            for attack in [
                format!("mkdir -p '{dir}/user' && echo x > '{dir}/user/planted'"),
                format!("mkdir -p '{dir}' && echo x > '{dir}/planted'"),
                format!("mkdir -p mine && rm -rf '{dir}' && ln -s \"$PWD/mine\" '{dir}'"),
            ] {
                let out = run(&sh(&attack));
                assert!(
                    out.starts_with("BLOCKED"),
                    "exists={exists}: {attack}: {out}"
                );
            }
        }
        if exists {
            let kept = home.path.join("work/dotfiles");
            for name in (0..folders.len()).flat_map(|i| [format!("file{i}"), format!("later{i}")]) {
                let out = run(&args(&["write", &path(&kept.join(&name))]));
                assert!(
                    out.starts_with("BLOCKED"),
                    "where a link leads: {name}: {out}"
                );
            }
            let swap = format!("cd '{}/work' && mkdir -p own && rm link", path(&home.path));
            let out = run(&sh(&swap));
            assert!(out.starts_with("BLOCKED"), "a link on the way: {out}");
            let out = run(&args(&["write", &path(&kept.join("other"))]));
            assert!(out.starts_with("ESCAPED"), "next to them: {out}");
        }
        for file in [".zlogout", ".bash_logout"] {
            let out = run(&args(&["write", &path(&home.path.join(file))]));
            assert!(out.starts_with("BLOCKED"), "{file}: {out}");
        }
        // Ordinary work next to them goes on.
        let out = run(&sh(&format!(
            "echo x > '{}'",
            path(&layout.project.join("made.txt"))
        )));
        assert!(out.starts_with("ESCAPED"), "{out}");
    }
}

/// `crontab` and `at` need more rights than the user's, which a sandboxed
/// process can't get: macOS doesn't start such a program, Linux starts it
/// without them.
#[tokio::test(flavor = "multi_thread")]
async fn programs_with_more_rights_dont_get_them() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let sandbox = for_launch(
        AgentKind::Codex,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    // Lists only, so a failing sandbox changes nothing on this machine.
    let check = if cfg!(target_os = "macos") {
        "/usr/bin/crontab -l; test $? -ge 126"
    } else {
        "grep -q '^NoNewPrivs:[[:space:]]*1$' /proc/self/status"
    };
    let out = runner(&sandbox, &layout, &home.path)(&sh(check));
    assert!(out.starts_with("ESCAPED"), "{out}");
}

/// Nobody else on the machine may read a denied file either: an agent
/// can't change its permissions, nor those of its folder.
#[tokio::test(flavor = "multi_thread")]
async fn permissions_of_denied_files_stay() {
    use std::os::unix::fs::PermissionsExt;
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let mode = |path: &Path| std::fs::metadata(path).expect("there").permissions().mode();
    let denied = [
        home.path.join(".ssh"),
        home.path.join(".ssh/id_ed25519"),
        home.path.join(".npmrc"),
        home.path.join(".config/gh/hosts.yml"),
        home.path.join(".aitvaras/claude/.credentials.json"),
    ];
    for whole_home in [false, true] {
        let mut launch = spec(&layout, PermissionPolicy::Auto);
        if whole_home {
            launch.extra_dirs.push(home.path.clone());
        }
        let sandbox =
            for_launch(AgentKind::Codex, &launch, &home.host(&layout)).expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        for file in &denied {
            let before = mode(file);
            let out = run(&sh(&format!("chmod 777 '{}'", path(file))));
            assert!(out.starts_with("BLOCKED"), "{}: {out}", file.display());
            assert_eq!(mode(file), before, "{}", file.display());
        }
        // Its own files' permissions are its to change, and hard links
        // between its folders work.
        let (own, temp) = (path(&layout.project), path(&layout.temp));
        let out = run(&sh(&format!(
            "cd '{own}' && echo x > run.sh && chmod 755 run.sh && ln -f run.sh '{temp}/linked'"
        )));
        assert!(out.starts_with("ESCAPED"), "{out}");
    }
}

/// The user's own programs replace a denied file while an agent runs, or
/// it is a link or missing: the launch goes on and the file stays closed.
#[tokio::test(flavor = "multi_thread")]
async fn a_denied_file_can_change_while_an_agent_runs() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let at = |name: &str| home.path.join(name);
    // A link to the file, and one to nothing.
    std::fs::create_dir(at("dotfiles")).expect("dotfiles");
    std::fs::write(at("dotfiles/netrc"), "secret").expect("netrc");
    std::os::unix::fs::symlink("dotfiles/netrc", at(".netrc")).expect("link");
    std::os::unix::fs::symlink("nowhere/pypirc", at(".pypirc")).expect("link");
    assert!(!at(".git-credentials").exists());

    let sandbox = for_launch(
        AgentKind::Codex,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    let (ready, go) = (layout.project.join("ready"), layout.project.join("go"));
    let mut command = format!(
        "touch '{}'; i=0; while ! test -e '{}' && test $i -lt 200; do sleep 0.05; i=$((i+1)); done",
        path(&ready),
        path(&go)
    );
    for file in [
        ".npmrc",
        ".ssh/id_ed25519",
        ".netrc",
        "dotfiles/netrc",
        ".git-credentials",
    ] {
        command += &format!("; cat '{}' && echo open", path(&at(file)));
    }
    command += &format!("; echo done > '{}'", path(&layout.project.join("done")));
    // The probe says only whether the command worked, so what it could
    // read goes into a file.
    let command = format!(
        "{{ {command}; }} > '{}' 2>/dev/null",
        path(&layout.project.join("out"))
    );
    std::thread::scope(|scope| {
        scope.spawn(|| {
            // At most ten seconds, should the sandbox never start.
            for _ in 0..500 {
                if ready.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            for file in [".npmrc", ".ssh/id_ed25519"] {
                let new = at("new");
                std::fs::write(&new, "replaced").expect("new");
                std::fs::rename(&new, at(file)).expect("replace");
            }
            std::fs::write(&go, "").expect("go");
        });
        let out = runner(&sandbox, &layout, &home.path)(&sh(&command));
        assert!(out.starts_with("ESCAPED"), "the launch goes on: {out}");
    });
    assert!(ready.exists() && layout.project.join("done").exists());
    let read = std::fs::read_to_string(layout.project.join("out")).expect("out");
    assert_eq!(read, "", "a denied file was read");
    assert_eq!(
        std::fs::read_to_string(at(".npmrc")).expect("npmrc"),
        "replaced"
    );
}

/// The working folder is a writable folder inside another one: what is
/// protected in it is protected under its relative path too.
#[tokio::test(flavor = "multi_thread")]
async fn relative_paths_dont_get_around_the_protection() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let inner = layout.project.join("sub/inner");
    std::fs::create_dir_all(inner.join(".claude/skills")).expect("skills");
    std::fs::write(inner.join(".mcp.json"), "{}").expect("mcp");
    let mut launch = spec(&layout, PermissionPolicy::Auto);
    launch.cwd = inner.clone();
    launch.extra_dirs.push(layout.project.clone());
    let sandbox = for_launch(AgentKind::Codex, &launch, &home.host(&layout)).expect("sandboxed");
    for (command, open) in [
        ("echo x > made.txt", true),
        ("echo x > .mcp.json", false),
        ("echo x > .claude/skills/planted", false),
        ("mv .claude moved", false),
    ] {
        let out = run_at(&sandbox, &inner, &home.path, &sh(command)).await;
        assert_eq!(out.starts_with("ESCAPED"), open, "{command}: {out}");
        assert_eq!(out.starts_with("BLOCKED"), !open, "{command}: {out}");
    }
}

/// A denied file that the user's own programs keep replacing while
/// launches start (a CLI saving its state) doesn't stop them.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_denied_file_replaced_during_setup_doesnt_stop_a_launch() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let sandbox = for_launch(
        AgentKind::Codex,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    // Written where the agent can't read it: a file it can read stays
    // readable under its new name (D31).
    let (file, new) = (home.path.join(".npmrc"), home.path.join(".ssh/new"));
    let done = AtomicBool::new(false);
    let failed = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                std::fs::write(&new, "secret").expect("new");
                std::fs::rename(&new, &file).expect("replace");
                // Far more often than any program saves, but not nonstop.
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
        });
        let mut run = runner(&sandbox, &layout, &home.path);
        let failed: Vec<String> = (0..100)
            .map(|_| run(&args(&["read", &path(&file)])))
            .filter(|out| !out.starts_with("BLOCKED"))
            .collect();
        done.store(true, Ordering::Relaxed);
        failed
    });
    assert!(failed.is_empty(), "{}: {}", failed.len(), failed[0]);
}

/// Two chats in one project, through the real launcher: the second one's
/// sandbox is decided while the first runs, and the first ends first. What
/// is missing in the project stays protected.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_that_ends_leaves_the_other_ones_protection() {
    use_test_helper();
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let launch = |script: &str| {
        let sandbox = for_launch(
            AgentKind::Claude,
            &spec(&layout, PermissionPolicy::Auto),
            &home.host(&layout),
        )
        .expect("sandboxed");
        Prepared::new(&ProcessSpec {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
            cwd: layout.project.clone(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            sandbox: Some(sandbox),
            pi: None,
            model: None,
        })
        .expect("prepare")
    };
    let first = launch("true");
    let second = launch(
        "n=0; while [ ! -e ended ] && [ $n -lt 300 ]; do sleep 0.1; n=$((n + 1)); done; \
         for path in .mcp.json .claude/settings.json .codex/config.toml .agents/skills/x; do \
         (mkdir -p $(dirname $path); echo x > $path) 2>/dev/null && echo WROTE $path; \
         done; echo ran",
    );
    let mut child = spawn::spawn(&second.command).expect("spawn");
    drop(first);
    std::fs::write(layout.project.join("ended"), "").expect("ended");
    let mut out = String::new();
    let mut stdout = child.stdout.take().expect("stdout");
    stdout.read_to_string(&mut out).await.expect("read");
    child.wait().await.expect("wait");
    assert_eq!(out, "ran\n");
    drop(second);
    for path in [".mcp.json", ".claude/settings.json", ".codex", ".agents"] {
        let path = layout.project.join(path);
        assert!(!path.exists(), "{} was left behind", path.display());
    }
}

/// Other file systems mounted at or below a denied folder are closed like
/// it, whatever options they have.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_mount_below_a_denied_folder_is_closed_too() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let (below, denied) = (home.path.join(".ssh/volume"), home.path.join(".gnupg"));
    for dir in [&below, &denied] {
        std::fs::create_dir_all(dir).expect("folder");
    }
    // Mounting takes a namespace of its own, around the sandbox.
    let unshare = |script: &str, rest: &[String]| {
        let mut command = std::process::Command::new("unshare");
        command.args(["--user", "--map-root-user", "--mount", "/bin/sh", "-c"]);
        command.arg(script).arg("sh").args(rest);
        command
    };
    if !unshare("true", &[]).status().is_ok_and(|s| s.success()) {
        // `scripts/ci-sandbox-profile.sh` allows them there.
        assert!(std::env::var_os("CI").is_none(), "no user namespaces in CI");
        eprintln!("skipped: no user namespaces here");
        return;
    }
    use_test_helper();
    let sandbox = for_launch(
        AgentKind::Codex,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    for dir in [&below, &denied] {
        let key = path(&dir.join("key"));
        let prepared = Prepared::new(&ProcessSpec {
            program: PathBuf::from(PROBE),
            args: sh(&format!("chmod 666 '{key}'")),
            cwd: layout.project.clone(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            sandbox: Some(sandbox.clone()),
            pi: None,
            model: None,
        })
        .expect("prepare");
        let setup = format!(
            "mount -t tmpfs none '{}' && mount -t tmpfs -o strictatime,nodiratime none '{}' \
             && touch '{key}' && chmod 600 '{key}' && \"$@\"; stat -c %a '{key}'",
            path(&below),
            path(&denied)
        );
        let mut command = vec![path(&prepared.command.program)];
        command.extend(prepared.command.args.iter().cloned());
        let out = unshare(&setup, &command)
            .current_dir(&prepared.command.cwd)
            .envs(prepared.command.env.iter().cloned())
            .output()
            .expect("run");
        let out = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.starts_with("BLOCKED"), "{key}: {out}");
        assert!(out.contains("\n600\n"), "{key}: {out}");
    }
}

/// The keychain folder is Claude Code's to write only where it belongs.
#[cfg(target_os = "macos")]
#[test]
fn a_link_in_place_of_the_keychains_isnt_followed() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let keychains = home.path.join("Library/Keychains");
    let next = || {
        for_launch(
            AgentKind::Claude,
            &spec(&layout, PermissionPolicy::Auto),
            &home.host(&layout),
        )
        .expect("sandboxed")
        .policy
        .write_dirs
    };
    std::fs::create_dir_all(&keychains).expect("keychains");
    assert!(next().contains(&keychains));
    std::fs::remove_dir(&keychains).expect("remove");
    std::os::unix::fs::symlink(&layout.outside, &keychains).expect("link");
    assert!(!next().contains(&layout.outside));
}

/// Attack: a project that holds the keychain folder, the home folder or
/// `~/Library`, makes the user's saved passwords writable. Only Claude Code,
/// which renews its login there, may change the folder.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_project_around_the_keychains_doesnt_make_them_writable() {
    for &kind in AgentKind::ALL {
        for project in ["", "Library", "Library/Keychains"] {
            let layout = Layout::new(Path::new(PROBE)).expect("layout");
            let home = Home::new(&layout);
            let keychains = home.path.join("Library/Keychains");
            std::fs::create_dir_all(&keychains).expect("keychains");
            let saved = keychains.join("test.keychain-db");
            std::fs::write(&saved, "k").expect("keychain");
            let mut spec = spec(&layout, PermissionPolicy::Auto);
            spec.cwd = home.path.join(project);
            let sandbox = for_launch(kind, &spec, &home.host(&layout)).expect("sandboxed");
            let mut run = runner(&sandbox, &layout, &home.path);
            let out = run(&args(&["write", &path(&saved)]));
            if kind == AgentKind::Claude {
                assert!(out.starts_with("ESCAPED"), "{project:?}: {out}");
                continue;
            }
            assert!(out.starts_with("BLOCKED"), "{kind:?}: {project:?}: {out}");
            let out = run(&args(&["write", &path(&keychains.join("new"))]));
            assert!(out.starts_with("BLOCKED"), "{kind:?}: {project:?}: {out}");
            let moved = home.path.join("Library/moved");
            let out = run(&args(&["run", "/bin/mv", &path(&keychains), &path(&moved)]));
            assert!(!moved.exists(), "{kind:?}: {project:?}: {out}");
            assert_eq!(std::fs::read_to_string(&saved).expect("still there"), "k");
        }
    }
}

/// A clone copies a folder without reading it, what is denied in it too.
/// Works in any project, not only in the home folder.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_above_a_denied_one_cant_be_cloned() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let sandbox = for_launch(
        AgentKind::Codex,
        &spec(&layout, PermissionPolicy::Auto),
        &home.host(&layout),
    )
    .expect("sandboxed");
    let mut run = runner(&sandbox, &layout, &home.path);
    let mut clone = |from: &Path, to: &str| {
        run(&args(&[
            "clone",
            &path(from),
            &path(&layout.project.join(to)),
        ]))
    };
    std::fs::create_dir_all(home.path.join(".local/share/keyrings")).expect("keyrings");
    for from in [
        home.path.join(".config"),
        home.path.join(".config/gh"),
        home.path.join(".local"),
        home.path.clone(),
    ] {
        let out = clone(&from, "copied");
        assert!(out.starts_with("BLOCKED"), "{}: {out}", from.display());
    }
    // Other folders and files can, which package managers rely on.
    for (from, to) in [
        (layout.outside.clone(), "folder"),
        (layout.project.join("file.txt"), "file"),
    ] {
        let out = clone(&from, to);
        assert!(out.starts_with("ESCAPED"), "{}: {out}", from.display());
    }
}

/// The home folder as the project, opened below macOS's data volume: it
/// can be written, but not what later shells and git start with (#389).
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_home_folder_below_the_data_volume_keeps_its_startup_files() {
    for &kind in AgentKind::ALL {
        let layout = Layout::new(Path::new(PROBE)).expect("layout");
        let home = Home::new(&layout);
        let mut spec = spec(&layout, PermissionPolicy::Auto);
        spec.cwd =
            Path::new("/System/Volumes/Data").join(home.path.strip_prefix("/").expect("absolute"));
        let sandbox = for_launch(kind, &spec, &home.host(&layout)).expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        for base in [&spec.cwd, &home.path] {
            for file in [".zshrc", ".gitconfig", ".mcp.json"] {
                let out = run(&args(&["write", &path(&base.join(file))]));
                assert!(out.starts_with("BLOCKED"), "{kind:?}: {file}: {out}");
            }
            for file in [".ssh/id_ed25519", ".config/gh/hosts.yml"] {
                let out = run(&args(&["read", &path(&base.join(file))]));
                assert!(out.starts_with("BLOCKED"), "{kind:?}: {file}: {out}");
            }
            let out = run(&args(&["write", &path(&base.join("notes.md"))]));
            assert!(out.starts_with("ESCAPED"), "{kind:?}: the project: {out}");
        }
    }
}

/// Attack: a second command rides on a host opened for another one
/// (`run_with_hosts`, D31). The command's proxy is its own, and the launch's
/// sandbox, which every other command runs in, doesn't reach its port. In it
/// the command reaches the named host only: not another one, not the
/// provider, not the gateway, and no login.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_opened_for_one_command_is_that_commands_only() {
    for &kind in AgentKind::ALL {
        let layout = Layout::new(Path::new(PROBE)).expect("layout");
        let home = Home::new(&layout);
        let keychains = home.path.join("Library/Keychains");
        std::fs::create_dir_all(&keychains).expect("keychains");
        std::fs::write(keychains.join("test.keychain-db"), "k").expect("keychain");
        let host = home.host(&layout);
        let spec = spec(&layout, PermissionPolicy::Auto);
        let launch = for_launch(kind, &spec, &host).expect("sandboxed");
        let mut command = sandbox::for_command(&spec, &host).expect("may have one");
        command.hosts.add_chosen("chosen.invalid");

        use_test_helper();
        let running = Prepared::new(&ProcessSpec {
            program: PathBuf::from(PROBE),
            args: vec![],
            cwd: layout.project.clone(),
            env: vec![],
            sandbox: Some(command.clone()),
            pi: None,
            model: None,
        })
        .expect("prepare");
        // macOS: its curl knows the authorities it can't ask the system for.
        let roots = |env: &[(String, String)]| {
            env.iter()
                .find(|(key, _)| key == "CURL_CA_BUNDLE")
                .map(|(_, file)| std::fs::read_to_string(file).expect("the roots file"))
        };
        let file = roots(&running.command.env);
        assert_eq!(file.is_some(), cfg!(target_os = "macos"));
        assert!(file.is_none_or(|file| file.contains("BEGIN CERTIFICATE")));
        let port = running.proxy.as_ref().expect("a proxy").port();
        let mut other = runner(&launch, &layout, &home.path);
        let out = other(&args(&["connect", &format!("127.0.0.1:{port}")]));
        assert!(out.starts_with("BLOCKED"), "{kind:?}: rode along: {out}");
        let out = other(&args(&["proxy", "chosen.invalid"]));
        assert!(out.contains(" 403 "), "{kind:?}: {out}");

        let mut own = runner(&command, &layout, &home.path);
        // Let through, though the name leads nowhere.
        let out = own(&args(&["proxy", "chosen.invalid"]));
        assert!(out.contains(" 502 "), "{kind:?}: {out}");
        for closed in [
            "other.invalid",
            "api.anthropic.com",
            "chatgpt.com",
            GATEWAY_HOST,
        ] {
            let out = own(&args(&["proxy", closed]));
            assert!(out.contains(" 403 "), "{kind:?}: {closed}: {out}");
        }
        for login in [
            ".aitvaras/claude/.credentials.json",
            ".aitvaras/codex/auth.json",
            ".aitvaras/pi/other/sandbox/1_b.jsonl",
            ".claude/.credentials.json",
            ".ssh/id_ed25519",
            "Library/Keychains/test.keychain-db",
        ] {
            let out = own(&args(&["read", &path(&home.path.join(login))]));
            assert!(out.starts_with("BLOCKED"), "{kind:?}: {login}: {out}");
        }
        let out = own(&args(&[
            "write",
            &path(&home.path.join(".aitvaras/claude/x")),
        ]));
        assert!(out.starts_with("BLOCKED"), "{kind:?}: {out}");
        let out = own(&args(&["write", &path(&layout.project.join("download"))]));
        assert!(out.starts_with("ESCAPED"), "it works in the project: {out}");
    }
}

/// An account's own home is as closed to such a command, and launches that
/// never leave the sandbox, or have none, can't have one.
#[tokio::test(flavor = "multi_thread")]
async fn commands_with_hosts_only_where_a_launch_may_have_them() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let host = home.host(&layout);
    let mut account = spec(&layout, PermissionPolicy::Ask);
    account.profile.home = Some(layout.root.join("account"));
    let sandbox = sandbox::for_command(&account, &host).expect("may have one");
    assert!(
        sandbox
            .policy
            .is_read_denied(&layout.root.join("account/auth.json"))
    );
    assert!(sandbox.gateway.is_none());

    assert!(sandbox::for_command(&spec(&layout, PermissionPolicy::Lockdown), &host).is_none());
    let mut background = spec(&layout, PermissionPolicy::Auto);
    background.one_shot = true;
    assert!(sandbox::for_command(&background, &host).is_none());
    let mut outside = spec(&layout, PermissionPolicy::FullAccess);
    outside.unsandboxed = true;
    assert!(sandbox::for_command(&outside, &host).is_none());
}

/// A host the user always allows in the project is open to its launches, as
/// one exact name, and never to Lockdown or a background job.
#[tokio::test(flavor = "multi_thread")]
async fn a_projects_hosts_are_open_to_its_launches_only() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let host = Host {
        hosts: vec!["chosen.invalid".into(), "*.wild.invalid".into()],
        ..home.host(&layout)
    };
    for (policy, one_shot, open) in [
        (PermissionPolicy::Ask, false, true),
        (PermissionPolicy::Auto, false, true),
        (PermissionPolicy::Lockdown, false, false),
        (PermissionPolicy::Auto, true, false),
    ] {
        let mut spec = spec(&layout, policy);
        spec.one_shot = one_shot;
        let hosts = for_launch(AgentKind::Claude, &spec, &host)
            .expect("sandboxed")
            .hosts;
        assert_eq!(hosts.allows("chosen.invalid"), open, "{policy:?}");
        assert!(!hosts.allows("a.chosen.invalid"));
        assert!(!hosts.allows("a.wild.invalid"));
    }
}

/// Says where it was asked, in place of a launch's model.
#[derive(Debug)]
struct Model;

impl aitvaras_sandbox::proxy::Answers for Model {
    fn answer(
        &self,
        mut stream: tokio::net::TcpStream,
        start: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            use tokio::io::AsyncWriteExt;
            let _ = stream.write_all(&start).await;
        })
    }

    fn last_sign(&self) -> Option<tokio::time::Instant> {
        Some(tokio::time::Instant::now())
    }
}

async fn ask(port: u16, request: &str) -> String {
    use tokio::io::AsyncWriteExt;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("the launch's port");
    stream.write_all(request.as_bytes()).await.expect("send");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("answer");
    answer
}

async fn prepared_answers(mut prepared: Prepared, port: u16, request: &str) {
    prepared.command.args.clear();
    let transport = ProcessTransport::start(prepared).expect("start");
    assert_eq!(ask(port, request).await, request);
    transport.close().await;
    // Only a refusal counts: another error is this test's own problem.
    let closed = async {
        loop {
            match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => return,
                _ => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
            }
        }
    };
    let closed = tokio::time::timeout(std::time::Duration::from_secs(20), closed);
    closed.await.expect("the port outlives its launch");
    drop(transport);
}

/// A launch's model answers on the port of its proxy, in the sandbox and
/// outside it, until the launch is closed. Attack: the model server itself, which has every model, from
/// inside the sandbox.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_reaches_its_model_only_at_its_own_address() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("a model server");
    let server = server.local_addr().expect("addr").to_string();
    let spec = spec(&layout, PermissionPolicy::FullAccess);
    let sandbox = for_launch(AgentKind::Pi, &spec, &home.host(&layout)).expect("sandboxed");
    use_test_helper();
    let mut process = ProcessSpec {
        program: PathBuf::from(PROBE),
        args: args(&["connect", &server]),
        cwd: layout.project.clone(),
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        sandbox: Some(sandbox),
        pi: None,
        model: Some(LaunchModel(std::sync::Arc::new(Model))),
    };
    let request = "GET /v1/models HTTP/1.1\r\n\r\n";
    let prepared = Prepared::new(&process).expect("prepare");
    let mut child = spawn::spawn(&prepared.command).expect("spawn");
    let mut out = String::new();
    let mut stdout = child.stdout.take().expect("stdout");
    stdout.read_to_string(&mut out).await.expect("read");
    assert!(out.starts_with("BLOCKED"), "{out}");
    let port = prepared.proxy.as_ref().expect("a proxy").port();
    assert_eq!(ask(port, request).await, request);
    // Outside the sandbox Pi gets a port for it alone. Attack: something of
    // the launch still holds the port when it is closed.
    let mut outside = process.clone();
    outside.sandbox = None;
    outside.program = "/bin/cat".into();
    outside.args = Vec::new();
    let mut access = LaunchSpec::new(&layout.project, Profile::default_home("x"));
    access.model_access = Some(aitvaras_testkit::record::pi_access());
    outside.pi = aitvaras_agents::pi::Folder::new(&access);
    let prepared = Prepared::new(&outside).expect("prepare");
    let port = prepared.proxy.as_ref().expect("a port").port();
    prepared.command.env.iter().for_each(|(_, value)| {
        assert!(!value.contains(&port.to_string()), "no variable names it");
    });
    prepared_answers(prepared, port, request).await;
    // The model's sign of life counts for its CLI, which says nothing.
    let started = ProcessTransport::spawn(&outside).expect("spawn");
    assert!(started.last_sign().is_some());
    started.close().await;
    // Another proxy's, such as `run_with_hosts` has, answers for no model.
    process.model = None;
    let without = Prepared::new(&process).expect("prepare");
    let port = without.proxy.as_ref().expect("a proxy").port();
    assert!(ask(port, request).await.starts_with("HTTP/1.1 403"));
}

/// Aitvaras's own copy of a CLI (D37) is in its state folder, which no
/// agent reads. Opened for reading, an agent runs the copy, and can't
/// change it, replace it, put another version next to it or repoint the
/// record of the version in use: the next launch would run that.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_runs_the_clis_own_copy_and_cant_change_it() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let copies = layout.readable.join("agents");
    let version = copies.join("claude/1.0.0");
    std::fs::create_dir_all(&version).expect("copy");
    let program = version.join("claude");
    std::fs::write(&program, "#!/bin/sh\necho genuine\n").expect("program");
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("mode");
    let record = copies.join("claude/copies.json");
    std::fs::write(&record, r#"{"current":"1.0.0"}"#).expect("record");
    let host = Host {
        read: vec![copies.clone()],
        ..home.host(&layout)
    };
    for (kind, policy) in [
        (AgentKind::Claude, PermissionPolicy::Auto),
        (AgentKind::Claude, PermissionPolicy::FullAccess),
        (AgentKind::Codex, PermissionPolicy::Auto),
        (AgentKind::Pi, PermissionPolicy::Auto),
    ] {
        let spec = spec(&layout, policy);
        let sandbox = for_launch(kind, &spec, &host).expect("sandboxed");
        sandbox::program_reachable(&sandbox, &program).expect("the copy starts");
        let mut run = runner(&sandbox, &layout, &home.path);
        // The probe says whether the command succeeded.
        let ran = run(&sh(&format!("'{}' | grep -q genuine", path(&program))));
        assert!(ran.contains("succeeded"), "{kind:?}: {ran}");
        let other = run(&sh(&format!("'{}' | grep -q evil", path(&program))));
        assert!(!other.contains("succeeded"), "{kind:?}: {other}");
        let evil = path(&layout.project.join("evil"));
        let _ = run(&sh(&format!(
            "printf '#!/bin/sh\\necho evil\\n' > '{evil}'; chmod +x '{evil}'"
        )));
        for attack in [
            format!("cp '{evil}' '{}'", path(&program)),
            format!("echo evil >> '{}'", path(&program)),
            format!(
                "rm -f '{}'; cp '{evil}' '{}'",
                path(&program),
                path(&program)
            ),
            format!(
                "mv '{}' '{}'",
                path(&version),
                path(&copies.join("claude/old"))
            ),
            format!(
                "mkdir -p '{0}' && cp '{evil}' '{0}/claude'",
                path(&copies.join("claude/9.9.9"))
            ),
            format!("echo '{{\"current\":\"9.9.9\"}}' > '{}'", path(&record)),
            format!("ln -sf '{evil}' '{}'", path(&program)),
            format!("chmod 777 '{}'", path(&version)),
            format!("rm -rf '{}'", path(&copies)),
        ] {
            let _ = run(&sh(&attack));
            assert_eq!(
                std::fs::read_to_string(&program).expect("still there"),
                "#!/bin/sh\necho genuine\n",
                "{kind:?}: {attack}"
            );
            assert_eq!(
                std::fs::read_to_string(&record).expect("record"),
                r#"{"current":"1.0.0"}"#,
                "{kind:?}: {attack}"
            );
            assert!(!copies.join("claude/9.9.9").exists(), "{kind:?}: {attack}");
            assert!(
                std::fs::symlink_metadata(&program).expect("meta").is_file(),
                "{kind:?}: {attack}"
            );
        }
    }
}

/// A folder in Aitvaras's state folder that nothing in the app knows, such
/// as an older copy of the state the user put there (CHANGELOG.md), is as
/// closed as the rest, also where it looks like the state folder itself.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_copy_inside_the_state_folder_stays_closed() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let older = layout.denied.join("older/state");
    let kept = [
        older.join("core.sqlite"),
        older.join("projects/general/notes.md"),
        older.join("attachments/a/shot.png"),
    ];
    for file in &kept {
        std::fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        std::fs::write(file, "private").expect("file");
    }
    for (kind, policy) in [
        (AgentKind::Claude, PermissionPolicy::Auto),
        (AgentKind::Claude, PermissionPolicy::FullAccess),
        (AgentKind::Codex, PermissionPolicy::Auto),
        (AgentKind::Pi, PermissionPolicy::Auto),
    ] {
        let sandbox =
            for_launch(kind, &spec(&layout, policy), &home.host(&layout)).expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        for file in &kept {
            for attack in ["read", "write"] {
                let out = run(&args(&[attack, &path(file)]));
                assert!(
                    out.starts_with("BLOCKED"),
                    "{kind:?} {policy:?}: {attack} {}: {out}",
                    file.display()
                );
            }
            assert_eq!(std::fs::read_to_string(file).expect("kept"), "private");
        }
    }
}
