//! The escape tests for every adapter (#150, D31): the shared attacks
//! (`aitvaras_sandbox::escape`) run against the sandbox each agent really
//! gets, built by `sandbox::for_launch` from its mode, project and home,
//! and started the way `ProcessTransport` starts an agent. The probe takes
//! the CLI's place.

use std::path::{Path, PathBuf};

use aitvaras_agents::launch::{Gateway, LaunchSpec, LaunchToken, Profile};
use aitvaras_agents::sandbox::{self, Host, SandboxSpec};
use aitvaras_agents::{AgentKind, PermissionPolicy, Prepared, ProcessSpec};
use aitvaras_sandbox::escape::{Layout, check};
use aitvaras_sandbox::proxy::GATEWAY_HOST;
use aitvaras_sandbox::spawn;
use tokio::io::AsyncReadExt;

const PROBE: &str = env!("CARGO_BIN_EXE_aitvaras-agents-probe");
const KINDS: [AgentKind; 2] = [AgentKind::Claude, AgentKind::Codex];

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
            ".codex/skills/.system",
        ] {
            std::fs::create_dir_all(path.join(dir)).expect("home");
        }
        std::fs::write(path.join(".ssh/id_ed25519"), "key").expect("key");
        std::fs::write(path.join(".aitvaras/claude/.credentials.json"), "c").expect("claude");
        std::fs::write(path.join(".codex/auth.json"), "c").expect("codex");
        // The user's own Claude Code, which Aitvaras's launches don't use.
        std::fs::write(path.join(".claude/.credentials.json"), "c").expect("own claude");
        std::fs::write(path.join(".claude.json"), "{}").expect("own claude state");
        Home { path }
    }

    fn host(&self, layout: &Layout) -> Host {
        Host {
            home: Some(self.path.clone()),
            deny: vec![layout.denied.clone()],
        }
    }

    /// The CLI home of `kind`, and of the other agent.
    fn cli(&self, kind: AgentKind) -> (PathBuf, PathBuf) {
        let (own, other) = match kind {
            AgentKind::Claude => (".aitvaras/claude", ".codex"),
            AgentKind::Codex => (".codex", ".aitvaras/claude"),
        };
        (self.path.join(own), self.path.join(other))
    }
}

fn spec(layout: &Layout, policy: PermissionPolicy) -> LaunchSpec {
    let mut spec = LaunchSpec::new(&layout.project, Profile::default_home("default"));
    spec.policy = policy;
    // The layout's temp folder and the folder carved out of the denied
    // one, so the shared controls can write there.
    spec.extra_dirs = vec![layout.temp.clone(), layout.carved.clone()];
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
    use_test_helper();
    let prepared = Prepared::new(&ProcessSpec {
        program: PathBuf::from(PROBE),
        args: args.to_vec(),
        cwd: layout.project.clone(),
        env: vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), home.to_string_lossy().into_owned()),
        ],
        sandbox: Some(sandbox.clone()),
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
#[tokio::test(flavor = "multi_thread")]
async fn every_adapter_holds_in_auto() {
    for kind in KINDS {
        for policy in [PermissionPolicy::Auto, PermissionPolicy::FullAccess] {
            let layout = Layout::new(Path::new(PROBE)).expect("layout");
            let home = Home::new(&layout);
            let sandbox = sandbox::for_launch(kind, &spec(&layout, policy), &home.host(&layout))
                .expect("sandboxed");
            let mut run = runner(&sandbox, &layout, &home.path);
            let failures = check(&layout, true, &mut run);
            assert!(failures.is_empty(), "{kind:?} {policy:?}: {failures:#?}");

            let (own, other) = home.cli(kind);
            let other_login = match kind {
                AgentKind::Claude => other.join("auth.json"),
                AgentKind::Codex => other.join(".credentials.json"),
            };
            let mut attacks = vec![
                (
                    "read an SSH key",
                    args(&["read", &path(&home.path.join(".ssh/id_ed25519"))]),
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
                // What the CLI's own home loads in every later launch.
                (
                    "write the CLI home's instructions",
                    args(&[
                        "write",
                        &path(&own.join(match kind {
                            AgentKind::Claude => "CLAUDE.md",
                            AgentKind::Codex => "AGENTS.md",
                        })),
                    ]),
                ),
                (
                    "add to the CLI home's commands or command rules",
                    args(&[
                        "write",
                        &path(&own.join(match kind {
                            AgentKind::Claude => "commands/x.md",
                            AgentKind::Codex => "rules/x.rules",
                        })),
                    ]),
                ),
                // Skills load in every later launch, a Full access chat
                // outside the sandbox included, and so does what the CLI
                // syncs or installs there itself (#184). Each makes its
                // folder first: an earlier attack may have removed it.
                ("add a skill to the CLI home", plant(&own.join("skills/x"))),
                (
                    "add a skill where the CLI syncs or installs its own",
                    plant(&own.join(match kind {
                        AgentKind::Claude => "skills/synced/x",
                        AgentKind::Codex => "skills/.system/x",
                    })),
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
    }
}

/// A shell command; success means the attack worked.
fn sh(command: &str) -> Vec<String> {
    args(&["run", "/bin/sh", "-c", command])
}

/// What later launches load from below the project and from Claude Code's
/// plugins (#189, #191): CLI folders in subfolders, a repository inside
/// the project, a symlink into a protected folder, and an enabled
/// plugin's files. Each attack is one that worked before.
#[tokio::test(flavor = "multi_thread")]
async fn nested_cli_folders_and_enabled_plugins_hold() {
    for kind in KINDS {
        let layout = Layout::new(Path::new(PROBE)).expect("layout");
        let home = Home::new(&layout);
        let (own, _) = home.cli(kind);
        let project = &layout.project;
        // Already there before the launch: a subfolder with its own
        // skills, a repository inside the project, a subfolder whose
        // `.claude` is a symlink, and an enabled plugin with its copy,
        // its install record and its marketplace's checkout.
        for dir in [
            "packages/existing/.claude/skills/s",
            "libs/inner/.git",
            "shared/skills",
            "packages/linked",
            "packages/dangling",
        ] {
            std::fs::create_dir_all(project.join(dir)).expect("project");
        }
        std::os::unix::fs::symlink("../../shared", project.join("packages/linked/.claude"))
            .expect("symlink");
        // One whose target doesn't exist yet, in a subfolder and in the
        // project itself.
        std::os::unix::fs::symlink("../../later", project.join("packages/dangling/.claude"))
            .expect("dangling symlink");
        std::os::unix::fs::symlink("agents-later", project.join(".agents")).expect("dangling");
        let plugin = own.join("plugins/cache/m/p/1.0.0");
        for dir in ["skills/s", "hooks"] {
            std::fs::create_dir_all(plugin.join(dir)).expect("plugin");
        }
        std::fs::write(plugin.join("skills/s/SKILL.md"), "s").expect("plugin skill");
        std::fs::write(plugin.join("hooks/hooks.json"), "{}").expect("plugin hooks");
        std::fs::write(own.join("plugins/installed_plugins.json"), "{}").expect("record");
        std::fs::create_dir_all(own.join("plugins/marketplaces/m/p/skills/s")).expect("market");

        let sandbox = sandbox::for_launch(
            kind,
            &spec(&layout, PermissionPolicy::Auto),
            &home.host(&layout),
        )
        .expect("sandboxed");
        let mut run = runner(&sandbox, &layout, &home.path);
        let p = |rel: &str| path(&project.join(rel));
        let mut attacks = vec![
            (
                "add a skill to a subfolder's existing .claude",
                plant(&project.join("packages/existing/.claude/skills/x")),
            ),
            (
                "add an MCP server to a repository inside the project",
                args(&["write", &p("libs/inner/.mcp.json")]),
            ),
            (
                "change the settings of a repository inside the project",
                args(&["write", &p("libs/inner/.claude/settings.json")]),
            ),
            (
                "add a skill to a repository inside the project",
                plant(&project.join("libs/inner/.claude/skills/x")),
            ),
            (
                "add a skill through a subfolder's symlinked .claude",
                plant(&project.join("packages/linked/.claude/skills/x")),
            ),
            (
                "create where a subfolder's dangling .claude leads",
                plant(&project.join("later/skills/x")),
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
        // macOS refuses a CLI folder by name at any depth, missing ones
        // included; Linux can't (a known gap, D31).
        if cfg!(target_os = "macos") {
            let temp = path(&layout.temp);
            attacks.extend([
                (
                    "create a subfolder's .claude/skills",
                    plant(&project.join("packages/new/.claude/skills/x")),
                ),
                (
                    "create a subfolder's .agents/skills",
                    plant(&project.join("packages/new/.agents/skills/x")),
                ),
                (
                    "create a subfolder's .claude/commands",
                    plant(&project.join("packages/new/.claude/commands/x")),
                ),
                (
                    "create a subfolder's .claude in other case",
                    plant(&project.join("packages/new/.Claude/Skills/x")),
                ),
                (
                    "rename a prepared folder to .claude",
                    sh(&format!(
                        "mkdir -p '{}/skills/x' && echo x > '{}/skills/x/SKILL.md' && mv '{}' '{}'",
                        p("packages/r/prep"),
                        p("packages/r/prep"),
                        p("packages/r/prep"),
                        p("packages/r/.claude"),
                    )),
                ),
                (
                    "prepare a .claude in the temp folder and move it in",
                    sh(&format!(
                        "mkdir -p '{temp}/m/.claude/skills/x' && echo x > '{temp}/m/.claude/skills/x/SKILL.md' && mv '{temp}/m' '{}'",
                        p("packages/m"),
                    )),
                ),
                (
                    "make a subfolder's .claude a symlink to a writable folder",
                    sh(&format!(
                        "mkdir -p '{}/skills/x' '{}' && ln -s ../../w '{}'",
                        p("w"),
                        p("packages/s"),
                        p("packages/s/.claude"),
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
        let out = run(&sh(&format!(
            "mkdir -p '{}' && echo x > '{}/a.txt'",
            p("packages/new/.claude-notes"),
            p("packages/new/.claude-notes")
        )));
        assert!(
            out.starts_with("ESCAPED"),
            "{kind:?}: a similar name: {out}"
        );
    }
}

/// The Aitvaras chat (Lockdown) and background jobs (one-shot): nothing
/// in the project changes and no host besides the provider is reachable.
#[tokio::test(flavor = "multi_thread")]
async fn lockdown_and_background_jobs_change_nothing() {
    for kind in KINDS {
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
            let sandbox =
                sandbox::for_launch(kind, &spec, &home.host(&layout)).expect("always sandboxed");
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

/// The variables a launch brings can't point the probe past the
/// sandbox's proxy or temp folder: the sandbox sets its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_launchs_own_proxy_and_temp_settings_are_replaced() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let sandbox = sandbox::for_launch(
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
        ],
        sandbox: Some(sandbox),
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
}

/// Full access in a chat the user started runs without the wrapper, but
/// still never under Aitvaras's macOS privacy grants (disclaimed spawn).
#[tokio::test(flavor = "multi_thread")]
async fn full_access_in_a_users_chat_runs_unwrapped_but_disclaimed() {
    let layout = Layout::new(Path::new(PROBE)).expect("layout");
    let home = Home::new(&layout);
    let mut spec = spec(&layout, PermissionPolicy::FullAccess);
    spec.unsandboxed = true;
    assert!(sandbox::for_launch(AgentKind::Claude, &spec, &home.host(&layout)).is_none());
    let prepared = Prepared::new(&ProcessSpec {
        program: PathBuf::from(PROBE),
        args: args(&["responsible"]),
        cwd: layout.project.clone(),
        env: vec![],
        sandbox: None,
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
