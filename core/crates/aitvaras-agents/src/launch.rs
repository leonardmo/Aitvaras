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
/// transcript and its own folder), never moved: the user's copy stays.
/// True when it copied the transcript. An id that isn't a plain name
/// copies nothing.
///
/// It runs outside the sandbox but writes where agents can, so it goes
/// folder by folder through handles: it never follows a link on either
/// side (a planted one fails the copy), never overwrites a file, stages
/// each copy under a name of its own, and publishes the transcript under
/// its name in one step that fails if the name is taken, so two launches
/// copying at once can't undo each other's turns.
pub fn adopt_claude_session(home: &Path, session: &str) -> std::io::Result<bool> {
    let plain = !session.is_empty()
        && session
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !plain {
        return Ok(false);
    }
    let file = format!("{session}.jsonl");
    // Project folders and transcripts as they are, never through a link.
    let has = |projects: &Path| -> Option<PathBuf> {
        std::fs::read_dir(projects)
            .ok()?
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .find(|dir| std::fs::symlink_metadata(dir.join(&file)).is_ok_and(|meta| meta.is_file()))
    };
    let claude = claude_home(home);
    if has(&claude.join("projects")).is_some() {
        return Ok(false);
    }
    let Some(old) = has(&home.join(".claude/projects")) else {
        return Ok(false);
    };
    let Some(project) = old.file_name().and_then(|name| name.to_str()) else {
        return Ok(false);
    };
    // Its own folder sits where agents can't write (`~/.aitvaras`).
    ensure_claude_home(home)?;
    let root = at::open_dir(rustix::fs::CWD, &claude, false)?;
    let projects = at::open_dir(&root, "projects", true)?;
    let target = at::open_dir(&projects, project, true)?;
    at::copy_tree(&old.join(session), &target, session)?;
    // The transcript last, so a launch that sees it sees the rest. Each
    // copy stages under its own name, which only it removes, so a second
    // launch copying at once never touches the first one's.
    let staged = format!(".{file}.adopting-{}", uuid::Uuid::new_v4());
    if !at::copy_new(&old.join(&file), &target, &staged)? {
        return Ok(false);
    }
    let published = at::link(&target, &staged, &file);
    at::remove_file(&target, &staged)?;
    published
}

/// Codex's own folder for Aitvaras's launches, below the home folder
/// (`CODEX_HOME`). Not the user's `~/.codex`: command rules saved there
/// (`rules/*.rules`) would run commands without asking Aitvaras, and
/// app-server can't ignore them (D13, #251). It has its own sign-in.
pub const CODEX_HOME_DIR: &str = ".aitvaras/codex";

/// Where the homes of the accounts beyond each CLI's first are (#344),
/// below the home folder: one folder each, only for this user. No launch
/// reads another account's.
pub const ACCOUNTS_DIR: &str = ".aitvaras/accounts";

/// Where Pi's sessions are, below the home folder: a folder per chat, and
/// in it one for sessions inside the sandbox and one for those outside
/// ([`pi_sessions`]). A launch gets one of them as its profile's home and
/// can't read the others.
pub const PI_HOME: &str = ".aitvaras/pi";

/// The folder for the Pi sessions of `chat` (a plain name) that run inside
/// or outside the sandbox, made if missing, only for this user. Sessions a
/// sandboxed command could have written are never opened outside.
pub fn pi_sessions(home: &Path, chat: &str, sandboxed: bool) -> std::io::Result<PathBuf> {
    if !plain_chat(chat) {
        return Err(std::io::Error::other("the chat's name isn't plain"));
    }
    let place = if sandboxed { "sandbox" } else { "outside" };
    let dir = home.join(PI_HOME).join(chat).join(place);
    ensure_account_home(&dir)?;
    Ok(dir)
}

/// Removes every Pi session of `chat`, which is gone. Links in there are
/// removed, not followed.
pub fn forget_pi_sessions(home: &Path, chat: &str) -> std::io::Result<()> {
    if !plain_chat(chat) {
        return Err(std::io::Error::other("the chat's name isn't plain"));
    }
    match std::fs::remove_dir_all(home.join(PI_HOME).join(chat)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn plain_chat(chat: &str) -> bool {
    !chat.is_empty() && chat.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The CLI home of the account `own` (letters and digits) of `kind`.
/// `None` for a name that isn't plain.
pub fn account_home(home: &Path, kind: AgentKind, own: &str) -> Option<PathBuf> {
    let plain = !own.is_empty()
        && own.len() <= 32
        && own
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let kind = match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Pi => "pi",
    };
    plain.then(|| home.join(ACCOUNTS_DIR).join(format!("{kind}-{own}")))
}

/// Creates an account's home (only for this user) if it's missing. Refuses
/// a link in its place: a launch may write where it leads.
pub fn ensure_account_home(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    if std::fs::symlink_metadata(dir)?.is_symlink() {
        return Err(std::io::Error::other("a link is in its place"));
    }
    Ok(())
}

/// Why [`ensure_account_home`] failed for `dir`, in words for the user.
pub fn account_home_error(dir: &Path, error: &std::io::Error) -> String {
    account_home_error_in(dir, error, aitvaras_sandbox::container_mode())
}

fn account_home_error_in(dir: &Path, error: &std::io::Error, container: bool) -> String {
    let why = format!(
        "the account's folder {} can't be used: {error}",
        dir.display()
    );
    // The image prepares the default homes only (D31), and the folder
    // around them belongs to root.
    if container && error.kind() == std::io::ErrorKind::PermissionDenied {
        format!("{why}. In the container image only each agent's first account works for now")
    } else {
        why
    }
}

/// [`CODEX_HOME_DIR`] below `home`.
pub fn codex_home(home: &Path) -> PathBuf {
    home.join(CODEX_HOME_DIR)
}

/// Creates [`codex_home`] (only for this user) if it's missing.
pub fn ensure_codex_home(home: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = codex_home(home);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    Ok(dir)
}

/// `CODEX_HOME` for the default profile: [`codex_home`] below the `HOME`
/// in `parent`.
pub fn codex_home_env(parent: &[(String, String)]) -> Option<(String, String)> {
    let home = parent.iter().find(|(key, _)| key == "HOME")?;
    Some((
        "CODEX_HOME".to_owned(),
        codex_home(Path::new(&home.1))
            .to_string_lossy()
            .into_owned(),
    ))
}

/// How many folder entries [`adopt_codex_session`] reads in one Codex
/// home: years of daily use, each day with dozens of sessions.
const MAX_SESSION_ENTRIES: usize = 200_000;

/// Copies a Codex session (a thread's rollout,
/// `sessions/YYYY/MM/DD/rollout-…-<thread>.jsonl`) started before
/// Aitvaras had its own folder from the user's `~/.codex` into
/// [`codex_home`], at the same place, so its chat can still be resumed.
/// The same care as [`adopt_claude_session`]: never through a link, never
/// over a file, published in one step. True when it copied.
pub fn adopt_codex_session(home: &Path, thread: &str) -> std::io::Result<bool> {
    let plain = !thread.is_empty()
        && thread
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !plain {
        return Ok(false);
    }
    let suffix = format!("-{thread}.jsonl");
    // Only date folders (`2026`, `12`, `01`), and at most a bounded number
    // of entries read in all: launches can write Aitvaras's Codex home, and
    // a planted tree must not stall a launch.
    let visited = std::cell::Cell::new(0usize);
    let entries = |dir: &Path| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .take_while(|_| {
                visited.set(visited.get() + 1);
                visited.get() <= MAX_SESSION_ENTRIES
            })
    };
    let folders = |dir: &Path, digits: usize| -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = entries(dir)
            .filter(|entry| {
                entry.file_name().to_str().is_some_and(|name| {
                    name.len() == digits && name.bytes().all(|b| b.is_ascii_digit())
                })
            })
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect();
        found.sort();
        found
    };
    // `sessions/<year>/<month>/<day>/<file>`, relative to a Codex home.
    let find = |codex: &Path| -> Option<(Vec<String>, String)> {
        visited.set(0);
        for year in folders(&codex.join("sessions"), 4) {
            for month in folders(&year, 2) {
                for day in folders(&month, 2) {
                    let file = entries(&day)
                        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                        .filter_map(|entry| entry.file_name().into_string().ok())
                        .find(|name| name.starts_with("rollout-") && name.ends_with(&suffix));
                    if let Some(file) = file {
                        let parts = [&year, &month, &day]
                            .iter()
                            .filter_map(|p| p.file_name()?.to_str().map(str::to_owned))
                            .collect();
                        return Some((parts, file));
                    }
                }
            }
        }
        None
    };
    let codex = codex_home(home);
    if find(&codex).is_some() {
        return Ok(false);
    }
    let old = home.join(".codex");
    let Some((parts, file)) = find(&old) else {
        return Ok(false);
    };
    ensure_codex_home(home)?;
    let mut dir = at::open_dir(rustix::fs::CWD, &codex, false)?;
    let mut source = old.join("sessions");
    for part in std::iter::once("sessions").chain(parts.iter().map(String::as_str)) {
        dir = at::open_dir(&dir, part, true)?;
        if part != "sessions" {
            source.push(part);
        }
    }
    let staged = format!(".{file}.adopting-{}", uuid::Uuid::new_v4());
    if !at::copy_new(&source.join(&file), &dir, &staged)? {
        return Ok(false);
    }
    let published = at::link(&dir, &staged, &file);
    at::remove_file(&dir, &staged)?;
    published
}

/// Folder-relative file operations that never follow a link.
mod at {
    use std::io;
    use std::os::fd::{AsFd, OwnedFd};
    use std::path::Path;

    use rustix::fs::{AtFlags, Mode, OFlags};
    use rustix::io::Errno;

    /// Opens the folder `name` in `dir`, creating it (only for this user)
    /// first if `create`. A link or anything but a folder fails.
    pub(super) fn open_dir<P: rustix::path::Arg>(
        dir: impl AsFd,
        name: P,
        create: bool,
    ) -> io::Result<OwnedFd> {
        let name = name.into_with_c_str(|name| Ok(name.to_owned()))?;
        if create {
            match rustix::fs::mkdirat(&dir, name.as_c_str(), Mode::from_raw_mode(0o700)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(rustix::fs::openat(
            &dir,
            name.as_c_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?)
    }

    /// Copies `from` into a new file `name` in `dir`. False when `name`
    /// already exists (left alone) or `from` has more than one name;
    /// a link at either end fails.
    pub(super) fn copy_new(from: &Path, dir: impl AsFd, name: &str) -> io::Result<bool> {
        let mut source = std::fs::File::from(rustix::fs::openat(
            rustix::fs::CWD,
            from,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        // A second name for a file could be a planted link to one the
        // agent can't read: only a plain file with one name is copied.
        let stat = rustix::fs::fstat(&source)?;
        if stat.st_nlink != 1
            || rustix::fs::FileType::from_raw_mode(stat.st_mode)
                != rustix::fs::FileType::RegularFile
        {
            // Skipped, not an error: the user's own dedupe tools make such
            // links too, and the session then starts fresh.
            return Ok(false);
        }
        let created = rustix::fs::openat(
            &dir,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        );
        let fd = match created {
            Ok(fd) => fd,
            Err(Errno::EXIST) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let mut target = std::fs::File::from(fd);
        io::copy(&mut source, &mut target)?;
        target.sync_all()?;
        Ok(true)
    }

    /// Copies the regular files and folders of `from` into the folder
    /// `name` in `dir`, skipping files that exist and every link. Nothing
    /// when `from` isn't a folder.
    pub(super) fn copy_tree(from: &Path, dir: impl AsFd, name: &str) -> io::Result<()> {
        let Ok(meta) = std::fs::symlink_metadata(from) else {
            return Ok(());
        };
        if !meta.is_dir() {
            return Ok(());
        }
        let to = open_dir(&dir, name, true)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let Some(child) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                copy_tree(&entry.path(), &to, &child)?;
            } else if kind.is_file() {
                copy_new(&entry.path(), &to, &child)?;
            }
        }
        Ok(())
    }

    /// Hard-links `from` to `to` in `dir`. False when `to` exists.
    pub(super) fn link(dir: impl AsFd, from: &str, to: &str) -> io::Result<bool> {
        match rustix::fs::linkat(&dir, from, &dir, to, AtFlags::empty()) {
            Ok(()) => Ok(true),
            Err(Errno::EXIST) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Removes the file or link `name` in `dir`, if there is one.
    pub(super) fn remove_file(dir: impl AsFd, name: &str) -> io::Result<()> {
        match rustix::fs::unlinkat(&dir, name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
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

/// The gateway's tool that runs one command with hosts the sandbox doesn't
/// reach (D31).
pub const RUN_WITH_HOSTS_TOOL: &str = aitvaras_model::RUN_WITH_HOSTS_TOOL;

/// The gateway's tool that runs one command with ports of this device (D31).
pub const RUN_WITH_PORTS_TOOL: &str = aitvaras_model::RUN_WITH_PORTS_TOOL;

/// The gateway's one-turn chat label tool.
pub const SET_CHAT_TITLE_TOOL: &str = "aitvaras_set_title";

/// The gateway's step list, for agents without one ([`crate::steps`]).
pub const SET_STEPS_TOOL: &str = "aitvaras_set_steps";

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
/// the user answers (D14), and every CLI's default (Codex 60 s, Claude 30
/// minutes of silence) would fail a call while its card is still open. No
/// CLI takes "no limit", so it's the longest they all keep: one more day and
/// it no longer fits their timers, which then fire at once.
pub const GATEWAY_TOOL_TIMEOUT: Duration = Duration::from_secs(24 * 24 * 60 * 60);

/// How long a CLI waits for the gateway to start and list its tools. The
/// gateway starts the user's servers for the first listing, which a first
/// `npx` download can make slow; a CLI that gives up loses every tool.
pub const GATEWAY_START_TIMEOUT: Duration = Duration::from_secs(90);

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

/// How a harness without a provider of its own reaches the model of its
/// launch: an OpenAI-compatible address on this device
/// (`docs/features/local-models.md`, "Model access").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelAccess {
    /// Its own token, never the gateway's. The address is always `/v1` on
    /// the port of the launch's own proxy, also outside the sandbox.
    pub token: LaunchToken,
    pub model: String,
    /// The context the model can use, in tokens.
    pub context_tokens: u64,
    pub images: bool,
    /// Whether the model can call tools.
    pub tools: bool,
    /// The model counted as local when the launch got it. Everything that
    /// decides about sensitive text goes by this; a launch without model
    /// access of its own runs on a cloud model.
    pub local: bool,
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
    /// Allow the CLI to send title calls to Aitvaras without a native prompt.
    pub allow_chat_title: bool,
    /// Appended to the agent's own instructions, for example what the chat
    /// can display.
    pub instructions: Option<String>,
    /// Codex context for its first model turn after opening a saved thread.
    pub first_turn_context: Option<String>,
    /// A one-shot isolated run: no tools, one answer (background jobs).
    pub one_shot: bool,
    pub extra_dirs: Vec<PathBuf>,
    /// Run without Aitvaras's sandbox (D31). Only honored for Full access
    /// in a chat the user started; see [`crate::sandbox::leaves_sandbox`].
    pub unsandboxed: bool,
    /// A review: the project is read-only, and it never leaves the sandbox.
    pub reads_only: bool,
    /// The user's "Web access" setting: off, the CLI's own web tools are too.
    pub web: bool,
    /// The model of a launch on Pi, which doesn't start without one.
    pub model_access: Option<ModelAccess>,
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
            allow_chat_title: false,
            instructions: None,
            first_turn_context: None,
            one_shot: false,
            extra_dirs: Vec::new(),
            unsandboxed: false,
            reads_only: false,
            web: true,
            model_access: None,
        }
    }

    /// Whether this launch runs inside Aitvaras's sandbox.
    pub fn sandboxed(&self) -> bool {
        !crate::sandbox::leaves_sandbox(self)
    }

    /// Whether the gateway's policy alone decides on its tools, so the CLI
    /// doesn't ask for them too (a second card for one call). Only in a
    /// chat's modes, where the gateway gets the same mode. Not while the
    /// CLI's own servers load as well (Sensitive), so none of them can
    /// pass for the gateway; not in Plan, where the CLI's own rules hold.
    pub fn gateway_decides(&self) -> bool {
        self.gateway.is_some()
            && !self.one_shot
            && !self.mcp_reach().cli_servers
            && matches!(
                self.policy,
                PermissionPolicy::Ask | PermissionPolicy::Auto | PermissionPolicy::FullAccess
            )
    }

    /// Whether an agent of `kind` gets Aitvaras's step list
    /// ([`crate::steps`]): not Codex, which has its own, and only where the
    /// agent works on a task and its model can call tools.
    pub fn offers_steps(&self, kind: AgentKind) -> bool {
        kind != AgentKind::Codex
            && !self.one_shot
            && self.policy != PermissionPolicy::Lockdown
            && self.model_access.as_ref().is_none_or(|model| model.tools)
    }

    /// The MCP reach this launch actually gets: lockdown and one-shot runs
    /// load only the gateway, whatever the profile says.
    pub fn mcp_reach(&self) -> McpReach {
        if self.one_shot || self.reads_only || self.policy == PermissionPolicy::Lockdown {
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

/// Claude Code's switches for its own updates: the background check, and
/// every way it could update itself.
pub const NO_UPDATES: [&str; 2] = ["DISABLE_AUTOUPDATER", "DISABLE_UPDATES"];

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
            AgentKind::Claude => Some("CLAUDE_CONFIG_DIR"),
            AgentKind::Codex => Some("CODEX_HOME"),
            // Named on its command line ([`crate::pi::arguments`]).
            AgentKind::Pi => None,
        };
        env.extend(key.map(|key| (key.to_owned(), home.to_string_lossy().into_owned())));
    } else {
        // Never the user's own `~/.claude` or `~/.codex` ([`CLAUDE_HOME`],
        // [`CODEX_HOME_DIR`]).
        match kind {
            AgentKind::Claude => env.extend(claude_config_env(parent)),
            AgentKind::Codex => env.extend(codex_home_env(parent)),
            AgentKind::Pi => {}
        }
    }
    if kind == AgentKind::Claude {
        // One memory, Aitvaras's (D20). `CLAUDE.md` still loads.
        env.push(("CLAUDE_CODE_DISABLE_AUTO_MEMORY".to_owned(), "1".to_owned()));
        if !spec.mcp_reach().account_connectors {
            env.push(("ENABLE_CLAUDEAI_MCP_SERVERS".to_owned(), "false".to_owned()));
        }
        env.push((
            "MCP_TOOL_TIMEOUT".to_owned(),
            GATEWAY_TOOL_TIMEOUT.as_millis().to_string(),
        ));
        env.push((
            "MCP_TIMEOUT".to_owned(),
            GATEWAY_START_TIMEOUT.as_millis().to_string(),
        ));
    }
    for (key, value) in &profile.env {
        env.retain(|(existing, _)| existing != key);
        env.push((key.clone(), value.clone()));
    }
    // Last, so no profile variable can replace it.
    let own = [TOKEN_ENV, PROXY_ENV, crate::pi::MODEL_TOKEN_ENV];
    env.retain(|(key, _)| !own.contains(&key.as_str()) && !NO_UPDATES.contains(&key.as_str()));
    if kind == AgentKind::Claude {
        // A CLI Aitvaras runs never updates itself (D37): not the user's
        // install, which stays as they left it, and not Aitvaras's own
        // copy, which changes only through its checked update.
        env.extend(NO_UPDATES.map(|key| (key.to_owned(), "1".to_owned())));
    }
    if let Some(access) = spec.model_access.as_ref().filter(|_| kind == AgentKind::Pi) {
        let token = access.token.expose().to_owned();
        env.push((crate::pi::MODEL_TOKEN_ENV.to_owned(), token));
    }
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
        // Aitvaras's own copy, which the launcher names. Never one the user
        // installed: the gate is tested with one version.
        AgentKind::Pi => return None,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a folder the image keeps from the service is the image's doing.
    #[test]
    fn the_container_image_is_named_as_the_reason_only_there() {
        let dir = Path::new("/home/user/.aitvaras/accounts/codex-a1");
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let full = std::io::Error::from(std::io::ErrorKind::StorageFull);
        let hint = "container image only each agent's first account";
        for (error, container, hinted) in [
            (&denied, true, true),
            (&denied, false, false),
            (&full, true, false),
        ] {
            let text = account_home_error_in(dir, error, container);
            assert!(text.contains("accounts/codex-a1 can't be used: "), "{text}");
            assert_eq!(text.contains(hint), hinted, "{text}");
        }
    }

    #[test]
    fn only_a_working_agent_without_a_list_gets_aitvarass() {
        let mut spec = LaunchSpec::new("/p", Profile::default_home("default"));
        assert!(spec.offers_steps(AgentKind::Claude) && spec.offers_steps(AgentKind::Pi));
        assert!(!spec.offers_steps(AgentKind::Codex));
        spec.one_shot = true;
        assert!(!spec.offers_steps(AgentKind::Claude));
        spec.one_shot = false;
        spec.model_access = Some(ModelAccess {
            token: LaunchToken::new("t"),
            model: "m".into(),
            context_tokens: 65_536,
            images: false,
            tools: false,
            local: true,
        });
        assert!(!spec.offers_steps(AgentKind::Pi));
        spec.model_access = None;
        spec.policy = PermissionPolicy::Lockdown;
        assert!(!spec.offers_steps(AgentKind::Claude) && !spec.offers_steps(AgentKind::Pi));
    }
}
