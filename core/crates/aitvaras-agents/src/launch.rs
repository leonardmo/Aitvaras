//! How a CLI is started: where it is, its account profile, its environment,
//! and the launch-wide settings (MCP servers, instructions, policy).

use std::path::{Path, PathBuf};

use serde::Serialize;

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
}

impl Profile {
    pub fn default_home(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            home: None,
            env: Vec::new(),
        }
    }
}

/// The name of Aitvaras's own MCP gateway server in every CLI.
pub const GATEWAY_SERVER: &str = "aitvaras";

/// An MCP server passed to the CLI at launch. With Aitvaras owning MCP
/// servers (strict by default), these are the only servers the CLI loads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpServer {
    Stdio {
        name: String,
        command: String,
        args: Vec<String>,
    },
    Http {
        name: String,
        url: String,
    },
}

impl McpServer {
    pub fn name(&self) -> &str {
        match self {
            McpServer::Stdio { name, .. } | McpServer::Http { name, .. } => name,
        }
    }
}

/// Everything that is fixed for the lifetime of one CLI process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSpec {
    pub cwd: PathBuf,
    pub profile: Profile,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub policy: PermissionPolicy,
    /// Aitvaras's MCP servers (the gateway and per-launch stdio servers).
    pub mcp_servers: Vec<McpServer>,
    /// Appended to the agent's own instructions, for example what the chat
    /// can display.
    pub instructions: Option<String>,
    /// A one-shot isolated run: no tools, one answer (background jobs).
    pub one_shot: bool,
    pub extra_dirs: Vec<PathBuf>,
}

impl LaunchSpec {
    pub fn new(cwd: impl Into<PathBuf>, profile: Profile) -> Self {
        Self {
            cwd: cwd.into(),
            profile,
            model: None,
            effort: None,
            policy: PermissionPolicy::Auto,
            mcp_servers: Vec::new(),
            instructions: None,
            one_shot: false,
            extra_dirs: Vec::new(),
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
    profile: &Profile,
) -> Vec<(String, String)> {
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
    }
    for (key, value) in &profile.env {
        env.retain(|(existing, _)| existing != key);
        env.push((key.clone(), value.clone()));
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
