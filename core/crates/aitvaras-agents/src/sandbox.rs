//! The sandbox one launch runs in (D31, #150): built from the chat's mode,
//! the project and the agent, the same way for every provider.
//!
//! | Launch | Writes | Network besides the provider |
//! |---|---|---|
//! | Ask, Auto, Plan, Full access in a chat the user didn't start | project folders and worktrees, the CLI's home, a temp folder | GitHub |
//! | Lockdown (the Aitvaras chat), one-shot runs (background jobs) | the CLI's home, a temp folder | none |
//! | Full access in a chat the user started | no sandbox | everything |
//!
//! Reads are allowed everywhere except [`DENIED`] (keys, credentials,
//! browser profiles), other agents' homes and what the caller adds
//! (Aitvaras's state, other profiles' homes). The agent's own CLI keeps its
//! sandbox switched off inside this one (no sandbox in a sandbox).
//!
//! Plan gets the same sandbox as Auto: it is a phase within a session, and
//! the session goes on to carry the plan out after the user approves it.
//! Until then the CLI's plan mode keeps it from changing anything (Claude
//! Code's enforces it; Codex's is only instructions, see `codex.rs`).

use std::path::{Path, PathBuf};

pub use aitvaras_sandbox::Policy;
pub use aitvaras_sandbox::proxy::HostList;

use crate::agent::{AgentKind, PermissionPolicy};
use crate::launch::LaunchSpec;

/// Paths below the home folder no sandboxed process may read.
pub const DENIED: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".config/gcloud",
    ".kube",
    ".docker/config.json",
    ".netrc",
    ".git-credentials",
    ".password-store",
    ".local/share/keyrings",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    "Library/Cookies",
    "Library/Safari",
    "Library/Mail",
    "Library/Messages",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Firefox",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge",
    "Library/Application Support/Arc",
];

/// Paths in a writable project folder that stay read-only (D31): what
/// runs later outside the sandbox, the way Claude Code's own sandbox
/// protects them. Git hooks and the repository's config (which can name
/// other hooks, `core.fsmonitor` or `core.sshCommand`), the CLIs' project
/// settings and commands, editors' task files, and shell startup files for
/// a project that is the home folder. A legitimate change goes through
/// `run_outside_sandbox`.
pub const PROTECTED: &[&str] = &[
    ".git/hooks",
    ".git/config",
    ".mcp.json",
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".claude/commands",
    ".claude/agents",
    ".codex/config.toml",
    ".vscode",
    ".idea",
    ".gitconfig",
    ".config/git",
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
];

/// The same in the CLI's own home, which it writes otherwise: its
/// settings (hooks, MCP servers, notify commands) and commands.
fn protected_in_cli_home(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Claude => &["settings.json", "settings.local.json", "commands", "agents"],
        AgentKind::Codex => &["config.toml"],
    }
}

/// Hosts each agent's CLI needs to reach its provider (and sign in).
pub fn provider_hosts(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Claude => &[
            "api.anthropic.com",
            "*.anthropic.com",
            "claude.ai",
            "*.claude.ai",
            "claude.com",
            "*.claude.com",
        ],
        AgentKind::Codex => &[
            "chatgpt.com",
            "*.chatgpt.com",
            "api.openai.com",
            "*.openai.com",
        ],
    }
}

/// What the modes that may write add to the provider: GitHub, for `git`
/// and `gh` (as the Swift app's Auto did).
pub const MODE_HOSTS: &[&str] = &["github.com", "api.github.com"];

/// What one launch's sandbox is built from besides the launch itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Host {
    /// The user's home folder.
    pub home: Option<PathBuf>,
    /// More paths no agent may read: Aitvaras's state folder, the homes of
    /// the other account profiles.
    pub deny: Vec<PathBuf>,
}

/// A launch's sandbox: the policy (its network is set when the proxy
/// starts), the hosts the proxy lets through, and the MCP gateway's socket,
/// which the sandbox reaches only through the proxy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxSpec {
    pub policy: Policy,
    pub hosts: HostList,
    pub gateway: Option<PathBuf>,
}

/// How much a launch may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// Writes in the project, GitHub on the network.
    Workspace,
    /// The provider only, nothing in the project.
    Locked,
}

impl Preset {
    pub fn for_launch(spec: &LaunchSpec) -> Self {
        if spec.one_shot {
            return Preset::Locked;
        }
        match spec.policy {
            PermissionPolicy::Auto | PermissionPolicy::Plan | PermissionPolicy::FullAccess => {
                Preset::Workspace
            }
            PermissionPolicy::Lockdown => Preset::Locked,
        }
    }
}

/// Whether a launch runs without the sandbox: Full access in a chat the
/// user started, never a one-shot run or the Aitvaras chat.
pub fn leaves_sandbox(spec: &LaunchSpec) -> bool {
    spec.unsandboxed && spec.policy == PermissionPolicy::FullAccess && !spec.one_shot
}

/// The sandbox for one launch, or `None` when it runs without one
/// ([`leaves_sandbox`]).
pub fn for_launch(kind: AgentKind, spec: &LaunchSpec, host: &Host) -> Option<SandboxSpec> {
    if leaves_sandbox(spec) {
        return None;
    }
    let preset = Preset::for_launch(spec);
    let mut policy = Policy::new();
    if preset == Preset::Workspace {
        for dir in std::iter::once(&spec.cwd).chain(&spec.extra_dirs) {
            policy.write_dir(dir);
            for path in PROTECTED {
                policy.protect(&dir.join(path));
            }
        }
    }
    for path in cli_home(kind, spec, host.home.as_deref()) {
        match path {
            HomePath::Dir(dir) => {
                policy.write_dir(&dir);
                if is_cli_home(kind, spec, host.home.as_deref(), &dir) {
                    for path in protected_in_cli_home(kind) {
                        policy.protect(&dir.join(path));
                    }
                }
            }
            HomePath::File(file) => {
                policy.write_file(&file);
            }
        }
    }
    if let Some(home) = &host.home {
        for denied in DENIED {
            policy.deny_read(&home.join(denied));
        }
        for other in [AgentKind::Claude, AgentKind::Codex] {
            if other == kind {
                continue;
            }
            for path in default_home(other, home) {
                let (HomePath::Dir(path) | HomePath::File(path)) = path;
                policy.deny_read(&path);
            }
        }
    }
    for path in &host.deny {
        policy.deny_read(path);
    }
    // Every deny stays. The launch's own folders inside a denied one (a
    // project in General sits inside Aitvaras's state folder) are carved
    // out of it, and a denied path inside them (`.ssh` when the project is
    // the home folder) stays denied (`Policy::deny_read`).
    let gateway = spec
        .gateway
        .as_ref()
        .and_then(|g| g.socket())
        .filter(|_| !spec.one_shot);
    let mut hosts = HostList::new(provider_hosts(kind));
    if preset != Preset::Locked {
        for extra in MODE_HOSTS {
            hosts.add(extra);
        }
    }
    Some(SandboxSpec {
        policy,
        hosts,
        gateway,
    })
}

enum HomePath {
    Dir(PathBuf),
    File(PathBuf),
}

/// Where the CLI keeps its login, sessions, settings and caches: it
/// writes there, whatever the mode.
fn cli_home(kind: AgentKind, spec: &LaunchSpec, home: Option<&Path>) -> Vec<HomePath> {
    let mut paths = match (&spec.profile.home, home) {
        (Some(profile_home), _) => vec![HomePath::Dir(profile_home.clone())],
        (None, Some(home)) => default_home(kind, home),
        (None, None) => Vec::new(),
    };
    if let Some(home) = home {
        let caches = if cfg!(target_os = "macos") {
            home.join("Library/Caches")
        } else {
            home.join(".cache")
        };
        let cache = match kind {
            AgentKind::Claude => "claude-cli-nodejs",
            AgentKind::Codex => "codex",
        };
        paths.push(HomePath::Dir(caches.join(cache)));
        // Claude Code keeps its login in the macOS keychain and saves a
        // refreshed token there (D13). Items stay protected by their own
        // access lists.
        if kind == AgentKind::Claude && cfg!(target_os = "macos") {
            paths.push(HomePath::Dir(home.join("Library/Keychains")));
        }
    }
    paths
}

/// Whether `dir` is the CLI's own home (not a cache or the keychain).
fn is_cli_home(kind: AgentKind, spec: &LaunchSpec, home: Option<&Path>, dir: &Path) -> bool {
    match (&spec.profile.home, home) {
        (Some(profile_home), _) => dir == profile_home,
        (None, Some(home)) => default_home(kind, home)
            .first()
            .is_some_and(|first| matches!(first, HomePath::Dir(d) if d == dir)),
        (None, None) => false,
    }
}

fn default_home(kind: AgentKind, home: &Path) -> Vec<HomePath> {
    match kind {
        AgentKind::Claude => vec![
            HomePath::Dir(home.join(".claude")),
            HomePath::File(home.join(".claude.json")),
        ],
        AgentKind::Codex => vec![HomePath::Dir(home.join(".codex"))],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::{Gateway, LaunchToken, Profile};

    struct Fixture {
        _dir: tempfile::TempDir,
        home: PathBuf,
        project: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        let project = home.join("code/project");
        for sub in [
            ".ssh",
            ".claude",
            ".codex",
            "code/project",
            "state",
            "Library/Caches/claude-cli-nodejs",
        ] {
            std::fs::create_dir_all(home.join(sub)).unwrap();
        }
        Fixture {
            _dir: dir,
            home,
            project,
        }
    }

    fn spec(f: &Fixture, policy: PermissionPolicy) -> LaunchSpec {
        let mut spec = LaunchSpec::new(&f.project, Profile::default_home("default"));
        spec.policy = policy;
        spec
    }

    fn host(f: &Fixture) -> Host {
        Host {
            home: Some(f.home.clone()),
            deny: vec![f.home.join("state")],
        }
    }

    #[test]
    fn auto_writes_in_the_project_and_the_cli_home() {
        let f = fixture();
        let sandbox = for_launch(
            AgentKind::Claude,
            &spec(&f, PermissionPolicy::Auto),
            &host(&f),
        )
        .unwrap();
        let p = &sandbox.policy;
        assert!(p.write_dirs.contains(&f.project));
        assert!(p.write_dirs.contains(&f.home.join(".claude")));
        assert!(p.write_files.contains(&f.home.join(".claude.json")));
        assert!(p.is_read_denied(&f.home.join(".ssh/id_ed25519")));
        assert!(p.is_read_denied(&f.home.join("state/db.sqlite")));
        // The other agent's login is off limits.
        assert!(p.is_read_denied(&f.home.join(".codex/auth.json")));
        assert!(!p.is_read_denied(&f.home.join(".claude/settings.json")));
        assert!(sandbox.hosts.allows("api.anthropic.com"));
        assert!(sandbox.hosts.allows("github.com"));
        assert!(!sandbox.hosts.allows("chatgpt.com"));
    }

    #[test]
    fn codex_gets_its_own_home_and_provider() {
        let f = fixture();
        let sandbox = for_launch(
            AgentKind::Codex,
            &spec(&f, PermissionPolicy::Auto),
            &host(&f),
        )
        .unwrap();
        assert!(sandbox.policy.write_dirs.contains(&f.home.join(".codex")));
        assert!(
            sandbox
                .policy
                .is_read_denied(&f.home.join(".claude/.credentials.json"))
        );
        assert!(sandbox.hosts.allows("chatgpt.com"));
        assert!(!sandbox.hosts.allows("api.anthropic.com"));
    }

    #[test]
    fn plan_can_carry_out_the_approved_plan() {
        let f = fixture();
        let sandbox = for_launch(
            AgentKind::Claude,
            &spec(&f, PermissionPolicy::Plan),
            &host(&f),
        )
        .unwrap();
        assert!(sandbox.policy.write_dirs.contains(&f.project));
        assert!(sandbox.hosts.allows("github.com"));
    }

    #[test]
    fn lockdown_and_one_shot_reach_only_the_provider() {
        let f = fixture();
        let mut one_shot = spec(&f, PermissionPolicy::Auto);
        one_shot.one_shot = true;
        for spec in [spec(&f, PermissionPolicy::Lockdown), one_shot] {
            let sandbox = for_launch(AgentKind::Claude, &spec, &host(&f)).unwrap();
            assert!(!sandbox.policy.write_dirs.contains(&f.project));
            assert!(!sandbox.hosts.allows("github.com"));
            assert!(sandbox.hosts.allows("api.anthropic.com"));
        }
    }

    #[test]
    fn only_full_access_in_a_user_chat_leaves_the_sandbox() {
        let f = fixture();
        let mut full = spec(&f, PermissionPolicy::FullAccess);
        // Full access in a chat the user didn't start stays inside.
        assert!(for_launch(AgentKind::Codex, &full, &host(&f)).is_some());
        full.unsandboxed = true;
        assert!(for_launch(AgentKind::Codex, &full, &host(&f)).is_none());
        // The flag means nothing for other modes, background jobs or the
        // Aitvaras chat.
        for policy in [
            PermissionPolicy::Auto,
            PermissionPolicy::Plan,
            PermissionPolicy::Lockdown,
        ] {
            let mut other = spec(&f, policy);
            other.unsandboxed = true;
            assert!(
                for_launch(AgentKind::Codex, &other, &host(&f)).is_some(),
                "{policy:?}"
            );
        }
        full.one_shot = true;
        assert!(for_launch(AgentKind::Codex, &full, &host(&f)).is_some());
    }

    #[test]
    fn a_denied_path_never_hides_the_project() {
        let f = fixture();
        let mut host = host(&f);
        host.deny.push(f.home.join("code"));
        let sandbox =
            for_launch(AgentKind::Claude, &spec(&f, PermissionPolicy::Auto), &host).unwrap();
        assert!(!sandbox.policy.is_read_denied(&f.project.join("src")));
        // The rest of the denied folder stays denied.
        assert!(
            sandbox
                .policy
                .is_read_denied(&f.home.join("code/other/key"))
        );
    }

    #[test]
    fn a_project_inside_the_state_folder_keeps_the_rest_of_it_denied() {
        // General's folder sits inside Aitvaras's state folder.
        let f = fixture();
        let general = f.home.join("state/projects/general");
        std::fs::create_dir_all(&general).unwrap();
        let mut spec = spec(&f, PermissionPolicy::Auto);
        spec.cwd = general.clone();
        let sandbox = for_launch(AgentKind::Claude, &spec, &host(&f)).unwrap();
        assert!(
            sandbox
                .policy
                .is_read_denied(&f.home.join("state/core.sqlite"))
        );
        assert!(!sandbox.policy.is_read_denied(&general.join("notes.md")));
    }

    #[test]
    fn a_project_at_home_keeps_the_keys_denied() {
        let f = fixture();
        let mut spec = spec(&f, PermissionPolicy::Auto);
        spec.cwd = f.home.clone();
        let sandbox = for_launch(AgentKind::Claude, &spec, &host(&f)).unwrap();
        assert!(
            sandbox
                .policy
                .is_read_denied(&f.home.join(".ssh/id_ed25519"))
        );
        assert!(
            sandbox
                .policy
                .is_read_denied(&f.home.join("state/core.sqlite"))
        );
        assert!(!sandbox.policy.is_read_denied(&f.home.join("notes.md")));
    }

    #[test]
    fn hooks_config_and_cli_settings_stay_read_only() {
        let f = fixture();
        for policy in [PermissionPolicy::Auto, PermissionPolicy::Lockdown] {
            let sandbox = for_launch(AgentKind::Claude, &spec(&f, policy), &host(&f)).unwrap();
            let protected = |path: &Path| sandbox.policy.protect.contains(&path.to_path_buf());
            assert_eq!(
                protected(&f.project.join(".git/hooks")),
                policy == PermissionPolicy::Auto,
                "{policy:?}"
            );
            assert!(
                protected(&f.home.join(".claude/settings.json")),
                "{policy:?}"
            );
            assert!(!protected(&f.home.join(".claude/projects")), "{policy:?}");
        }
        let sandbox = for_launch(
            AgentKind::Codex,
            &spec(&f, PermissionPolicy::Auto),
            &host(&f),
        )
        .unwrap();
        assert!(
            sandbox
                .policy
                .protect
                .contains(&f.home.join(".codex/config.toml"))
        );
        assert!(
            sandbox
                .policy
                .protect
                .contains(&f.project.join(".git/config"))
        );
    }

    #[test]
    fn the_gateway_is_reachable_except_in_one_shot_runs() {
        let f = fixture();
        let socket = f.home.join("state/gateway.sock");
        let mut spec = spec(&f, PermissionPolicy::Auto);
        spec.gateway = Some(Gateway {
            helper: PathBuf::from("/opt/aitvaras/aitvaras-mcp"),
            args: vec!["--socket".into(), socket.to_string_lossy().into_owned()],
            token: LaunchToken::new("t"),
        });
        let sandbox = for_launch(AgentKind::Claude, &spec, &host(&f)).unwrap();
        assert_eq!(sandbox.gateway, Some(socket.clone()));
        spec.one_shot = true;
        let sandbox = for_launch(AgentKind::Claude, &spec, &host(&f)).unwrap();
        assert_eq!(sandbox.gateway, None);
    }
}
