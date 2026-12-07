//! How a CLI is started: where it is, its account profile, its environment,
//! and the launch-wide settings (MCP servers, instructions, policy).

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::agent::{AgentKind, PermissionPolicy};

/// An account profile (#9). Each profile has its own CLI home; `None` uses
/// the CLI's default home (allowed for one profile per CLI).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub home: Option<PathBuf>,
    /// Variables the user set for this profile. Credential and endpoint
    /// overrides reach the CLI only through here.
    pub env: Vec<(String, String)>,
    /// Which MCP servers besides Aitvaras's gateway this profile loads.
    pub mcp: McpReach,
}

impl Profile {
    pub fn default_home(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            home: None,
            env: Vec::new(),
            mcp: McpReach::default(),
        }
    }
}

/// Claude Code's own folder for Aitvaras's launches, below the home folder
/// (`CLAUDE_CONFIG_DIR`). Not the user's `~/.claude`: what a launch writes
/// there (its `.claude.json` with MCP servers, memory, skills) never
/// reaches the user's own Claude Code sessions, and theirs never reaches
/// Aitvaras's. It has its own sign-in (D13).
pub const CLAUDE_HOME: &str = ".aitvaras/claude";

/// [`CLAUDE_HOME`] below `home`.
pub fn claude_home(home: &Path) -> PathBuf {
    home.join(CLAUDE_HOME)
}

/// Creates [`claude_home`] (only for this user) if it's missing, so the
/// sandbox can make it writable before the CLI first runs.
pub fn ensure_claude_home(home: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = claude_home(home);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    Ok(dir)
}

/// Copies a Claude Code session started before Aitvaras had its own
/// folder from the user's `~/.claude/projects` into [`claude_home`], so
/// its chat can still be resumed or forked. Only that session (its
/// transcript and its own folder), only when the new folder doesn't have
/// it yet, and never moved: the user's copy stays. True when it copied.
/// An id that isn't a plain name copies nothing.
pub fn adopt_claude_session(home: &Path, session: &str) -> std::io::Result<bool> {
    let plain = !session.is_empty()
        && session
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !plain {
        return Ok(false);
    }
    let file = format!("{session}.jsonl");
    let new_projects = claude_home(home).join("projects");
    let has = |projects: &Path| -> Option<PathBuf> {
        std::fs::read_dir(projects)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|dir| dir.join(&file).is_file())
    };
    if has(&new_projects).is_some() {
        return Ok(false);
    }
    let Some(old) = has(&home.join(".claude/projects")) else {
        return Ok(false);
    };
    let Some(project) = old.file_name() else {
        return Ok(false);
    };
    let target = new_projects.join(project);
    make_private_dir(&target)?;
    copy_tree(&old.join(session), &target.join(session))?;
    // The transcript last, so a launch that sees it sees the rest.
    let staged = target.join(format!("{file}.adopting"));
    std::fs::copy(old.join(&file), &staged)?;
    std::fs::rename(&staged, target.join(&file))?;
    Ok(true)
}

fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Copies a folder's regular files and folders; symlinks and anything else
/// are left out. Nothing when `from` isn't a folder.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let Ok(meta) = std::fs::symlink_metadata(from) else {
        return Ok(());
    };
    if !meta.is_dir() {
        return Ok(());
    }
    make_private_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// `CLAUDE_CONFIG_DIR` for the default profile: [`claude_home`] below the
/// `HOME` in `parent`.
pub fn claude_config_env(parent: &[(String, String)]) -> Option<(String, String)> {
    let home = parent.iter().find(|(key, _)| key == "HOME")?;
    Some((
        "CLAUDE_CONFIG_DIR".to_owned(),
        claude_home(Path::new(&home.1))
            .to_string_lossy()
            .into_owned(),
    ))
}

/// The name of Aitvaras's own MCP gateway server in every CLI.
pub const GATEWAY_SERVER: &str = "aitvaras";

/// The gateway's tool that runs one command outside Aitvaras's sandbox
/// (D31). Lockdown launches never get it ([`crate::sandbox::may_leave_sandbox`]),
/// and their adapters refuse it by name as well.
pub const RUN_OUTSIDE_TOOL: &str = "run_outside_sandbox";

/// The variable that carries a launch's token to `aitvaras-mcp`. It is set
/// in the CLI's environment, never on its command line, and the CLI passes
/// it on to the helper.
pub const TOKEN_ENV: &str = "AITVARAS_MCP_TOKEN";

/// The variable that tells `aitvaras-mcp` to reach the gateway through the
/// launch's proxy (`127.0.0.1:<port>`) instead of its socket: no sandbox
/// allows a Unix socket (D31). Empty outside the sandbox; the sandbox sets
/// it when the launch starts.
pub const PROXY_ENV: &str = "AITVARAS_MCP_PROXY";

/// How long a CLI waits for one gateway tool call. Approval cards wait until
/// the user answers (D14), so this is long; the CLIs' defaults (Codex 60 s)
/// would fail a call while its card is still open.
pub const GATEWAY_TOOL_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

/// The random token that binds one launch to its chat, project, agent and
/// profile at the gateway. It never appears in `Debug` output or logs.
#[derive(Clone, PartialEq, Eq)]
pub struct LaunchToken(String);

impl LaunchToken {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// The token itself, for the child's environment only.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for LaunchToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LaunchToken(…)")
    }
}

/// Aitvaras's MCP gateway as one launch sees it: the `aitvaras-mcp` helper
/// the CLI starts over stdio, and the token it presents. Every server the
/// user set up runs behind it, so a launch's MCP config has this one entry
/// and never a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gateway {
    pub helper: PathBuf,
    /// Arguments for the helper, such as the gateway's socket path. Never
    /// the token.
    pub args: Vec<String>,
    pub token: LaunchToken,
}

impl Gateway {
    /// The gateway's socket, from the helper's `--socket <path>`. The
    /// sandbox lets the helper connect to it and nothing else local.
    pub fn socket(&self) -> Option<PathBuf> {
        self.args
            .windows(2)
            .find(|pair| pair[0] == "--socket")
            .map(|pair| PathBuf::from(&pair[1]))
    }
}

/// Which MCP servers a profile loads besides the gateway (strict by
/// default, #123).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpReach {
    /// The agent's built-in servers (IDE, browser, computer use) stay on.
    pub builtins: bool,
    /// Built-ins switched off one by one, by server or plugin name.
    pub builtins_off: BTreeSet<String>,
    /// Connectors set up on the provider's website (claude.ai connectors,
    /// Codex's apps). Outside Aitvaras policy, only this account.
    pub account_connectors: bool,
    /// The Sensitive setting: also load the servers configured in the CLI
    /// itself (its config files and plugins), outside Aitvaras policy.
    pub cli_servers: bool,
}

impl Default for McpReach {
    fn default() -> Self {
        Self {
            builtins: true,
            builtins_off: BTreeSet::new(),
            account_connectors: false,
            cli_servers: false,
        }
    }
}

impl McpReach {
    /// Only the gateway: lockdown and one-shot runs.
    pub fn gateway_only() -> Self {
        Self {
            builtins: false,
            ..Self::default()
        }
    }

    /// Whether a server of this origin, with this name, stays on.
    pub fn allows(&self, origin: McpOrigin, name: &str) -> bool {
        match origin {
            McpOrigin::Aitvaras => true,
            McpOrigin::BuiltIn => self.builtins && !self.builtins_off.contains(name),
            McpOrigin::AccountConnector => self.account_connectors,
            McpOrigin::Cli => self.cli_servers,
        }
    }
}

/// Where an MCP server a CLI loaded comes from. The reach view labels every
/// origin except Aitvaras "outside Aitvaras policy".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpOrigin {
    /// The gateway.
    Aitvaras,
    /// Part of the agent itself (IDE, browser, computer use).
    BuiltIn,
    /// Set up on the provider's website for this account.
    AccountConnector,
    /// Configured in the CLI: its config files and plugins.
    Cli,
}

/// Everything that is fixed for the lifetime of one CLI process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSpec {
    pub cwd: PathBuf,
    pub profile: Profile,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub policy: PermissionPolicy,
    /// Aitvaras's MCP gateway; `None` launches without it.
    pub gateway: Option<Gateway>,
    /// Appended to the agent's own instructions, for example what the chat
    /// can display.
    pub instructions: Option<String>,
    /// A one-shot isolated run: no tools, one answer (background jobs).
    pub one_shot: bool,
    pub extra_dirs: Vec<PathBuf>,
    /// Run without Aitvaras's sandbox (D31). Only honored for Full access
    /// in a chat the user started; see [`crate::sandbox::leaves_sandbox`].
    pub unsandboxed: bool,
}

impl LaunchSpec {
    pub fn new(cwd: impl Into<PathBuf>, profile: Profile) -> Self {
        Self {
            cwd: cwd.into(),
            profile,
            model: None,
            effort: None,
            policy: PermissionPolicy::Auto,
            gateway: None,
            instructions: None,
            one_shot: false,
            extra_dirs: Vec::new(),
            unsandboxed: false,
        }
    }

    /// Whether this launch runs inside Aitvaras's sandbox.
    pub fn sandboxed(&self) -> bool {
        !crate::sandbox::leaves_sandbox(self)
    }

    /// The MCP reach this launch actually gets: lockdown and one-shot runs
    /// load only the gateway, whatever the profile says.
    pub fn mcp_reach(&self) -> McpReach {
        if self.one_shot || self.policy == PermissionPolicy::Lockdown {
            McpReach::gateway_only()
        } else {
            self.profile.mcp.clone()
        }
    }
}

/// Variables a child CLI inherits from Aitvaras's own environment. Anything
/// else, including API keys and endpoint overrides, is dropped (D13).
const INHERITED: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "TERM", "TZ",
];

/// The complete child environment for one launch.
pub fn child_env(
    kind: AgentKind,
    parent: &[(String, String)],
    spec: &LaunchSpec,
) -> Vec<(String, String)> {
    let profile = &spec.profile;
    let mut env: Vec<(String, String)> = parent
        .iter()
        .filter(|(key, _)| INHERITED.contains(&key.as_str()) || key.starts_with("LC_"))
        .cloned()
        .collect();
    if let Some(home) = &profile.home {
        let key = match kind {
            AgentKind::Claude => "CLAUDE_CONFIG_DIR",
            AgentKind::Codex => "CODEX_HOME",
        };
        env.push((key.to_owned(), home.to_string_lossy().into_owned()));
    } else if kind == AgentKind::Claude {
        // Never the user's own `~/.claude` ([`CLAUDE_HOME`]).
        env.extend(claude_config_env(parent));
    }
    if kind == AgentKind::Claude {
        if !spec.mcp_reach().account_connectors {
            env.push(("ENABLE_CLAUDEAI_MCP_SERVERS".to_owned(), "false".to_owned()));
        }
        env.push((
            "MCP_TOOL_TIMEOUT".to_owned(),
            GATEWAY_TOOL_TIMEOUT.as_millis().to_string(),
        ));
    }
    for (key, value) in &profile.env {
        env.retain(|(existing, _)| existing != key);
        env.push((key.clone(), value.clone()));
    }
    // Last, so no profile variable can replace it.
    env.retain(|(key, _)| key != TOKEN_ENV && key != PROXY_ENV);
    if let Some(gateway) = &spec.gateway {
        env.push((TOKEN_ENV.to_owned(), gateway.token.expose().to_owned()));
        env.push((PROXY_ENV.to_owned(), String::new()));
    }
    env.sort();
    env
}

/// Where to look for a CLI: `PATH`, the usual install folders, then copies
/// bundled in desktop apps as a fallback. The standalone CLI is the normal
/// case; Aitvaras never requires a desktop app.
pub fn locate(
    kind: AgentKind,
    path_var: Option<&str>,
    home: Option<&Path>,
    is_executable: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let name = match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
    };
    let mut dirs: Vec<PathBuf> = path_var
        .unwrap_or_default()
        .split(':')
        .filter(|dir| dir.starts_with('/'))
        .map(PathBuf::from)
        .collect();
    if let Some(home) = home {
        dirs.push(home.join(".local/bin"));
        if kind == AgentKind::Claude {
            dirs.push(home.join(".claude/local"));
        }
    }
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    let mut candidates: Vec<PathBuf> = dirs.into_iter().map(|dir| dir.join(name)).collect();
    if kind == AgentKind::Codex {
        candidates.push(PathBuf::from("/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex"));
        candidates.push(PathBuf::from(
            "/Applications/Codex.app/Contents/Resources/codex",
        ));
    }
    candidates
        .into_iter()
        .find(|candidate| is_executable(candidate))
}
