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

use aitvaras_sandbox::Missing;
pub use aitvaras_sandbox::Policy;
pub use aitvaras_sandbox::proxy::HostList;

use crate::agent::{AgentKind, PermissionPolicy};
use crate::launch::LaunchSpec;
pub use crate::registries::REGISTRY_HOSTS;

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
    ".config/git/credentials",
    // gh's token when there is no keyring; GitHub is reachable (D31).
    ".config/gh/hosts.yml",
    // glab's, in the same file as its settings.
    ".config/glab-cli/config.yml",
    "Library/Application Support/glab-cli/config.yml",
    // Package registries' tokens (D31), of the tools whose builds go on
    // without the file: npm, cargo and pip treat one they can't read as
    // missing, and Gradle's home is the project's own here ([`CACHE_ENV`]).
    // Publishing goes outside the sandbox. Moved ones: [`MOVED`].
    ".npmrc",
    ".pypirc",
    ".config/pip/pip.conf",
    ".pip/pip.conf",
    "Library/Application Support/pip/pip.conf",
    ".cargo/credentials.toml",
    ".cargo/credentials",
    ".gem/credentials",
    ".gradle/gradle.properties",
    // The key a phone or emulator trusts this computer by for `adb`. Work
    // on a connected phone goes outside the sandbox.
    ".android/adbkey",
    // The databases' password files. A command that needs one goes outside.
    ".pgpass",
    ".pg_service.conf",
    ".my.cnf",
    ".mylogin.cnf",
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

/// The variables that move a credentials file of [`DENIED`] elsewhere, each
/// with the files in the folder it names, or none when it names the file
/// itself.
const MOVED: &[(&str, &[&str])] = &[
    ("NPM_CONFIG_USERCONFIG", &[]),
    ("npm_config_userconfig", &[]),
    ("PIP_CONFIG_FILE", &[]),
    ("CARGO_HOME", &["credentials.toml", "credentials"]),
    ("GRADLE_USER_HOME", &["gradle.properties"]),
    ("GH_CONFIG_DIR", &["hosts.yml"]),
    ("GLAB_CONFIG_DIR", &["config.yml"]),
    ("PGPASSFILE", &[]),
    ("PGSERVICEFILE", &[]),
    ("MYSQL_TEST_LOGIN_FILE", &[]),
    ("ANDROID_USER_HOME", &["adbkey"]),
    ("ANDROID_SDK_HOME", &[".android/adbkey"]),
];

/// Where `env` moves such credentials to: no agent may read them there
/// either. `XDG_CONFIG_HOME` moves everything [`DENIED`] lists in `.config`,
/// and `ADB_VENDOR_KEYS` names more of `adb`'s keys.
/// Only absolute paths, and none of [`MOVED`]'s that exists and isn't a
/// file: `/dev/null` stands for "no config" and must stay usable.
pub fn moved_credentials(env: &[(String, String)]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for (key, value) in env {
        // More keys of `adb`, each a file or a folder of them.
        if key == "ADB_VENDOR_KEYS" {
            found.extend(std::env::split_paths(value).filter(|path| {
                path.is_absolute()
                    && std::fs::metadata(path).map_or(true, |at| at.is_file() || at.is_dir())
            }));
            continue;
        }
        if key == "XDG_CONFIG_HOME" && Path::new(value).is_absolute() {
            let config = DENIED.iter().filter_map(|p| p.strip_prefix(".config/"));
            found.extend(config.map(|path| Path::new(value).join(path)));
            continue;
        }
        let Some((_, files)) = MOVED.iter().find(|(name, _)| name == key) else {
            continue;
        };
        let at = PathBuf::from(value);
        let paths = match files {
            [] => vec![at],
            files => files.iter().map(|file| at.join(file)).collect(),
        };
        found.extend(paths.into_iter().filter(|path| {
            path.is_absolute() && std::fs::metadata(path).map_or(true, |meta| meta.is_file())
        }));
    }
    found
}

/// Paths in a writable project folder that stay read-only (D31): what
/// runs later outside the sandbox, the way Claude Code's own sandbox
/// protects them. The CLIs' project settings and commands and editors'
/// task files; git's own files are in [`git_protected`], the home folder's
/// in [`HOME_PROTECTED`] and [`LOGIN_PROTECTED`]. Each with what stands in for it while it doesn't
/// exist ([`Missing`]). A legitimate change goes through
/// `run_outside_sandbox`.
pub const PROTECTED: &[(&str, Missing)] = &[
    (".mcp.json", Missing::File("{}")),
    (".claude/settings.json", Missing::File("{}")),
    (".claude/settings.local.json", Missing::File("{}")),
    (".claude/commands", Missing::Folder),
    (".claude/agents", Missing::Folder),
    (".claude/skills", Missing::Folder),
    // Like their namesakes in the CLI's home (#401).
    (".claude/workflows", Missing::Folder),
    (".claude/output-styles", Missing::Folder),
    (".claude/hooks", Missing::Folder),
    (".claude/loop.md", Missing::File("")),
    // Claude Code's saved schedules, which any launch in the project
    // carries out by itself. A schedule for the session alone is never
    // written, so it works in the sandbox. Claude Code reads `{}` as a
    // broken file and then saves nothing there.
    (
        ".claude/scheduled_tasks.json",
        Missing::File("{\"tasks\":[]}"),
    ),
    // Codex's project skills (and other CLIs' that share the folder).
    (".agents/skills", Missing::Folder),
    (".codex/config.toml", Missing::File("")),
    // Codex's command rules: an allow rule there runs a command without
    // asking Aitvaras, even with `untrusted` (#251).
    (".codex/rules", Missing::Folder),
    (".codex/agents", Missing::Folder),
    // Codex still loads skills from here too.
    (".codex/skills", Missing::Folder),
    // The scripts of a project's hooks. Not `.codex/hooks.json`: Codex runs
    // a hook only once the user has trusted that version of its command,
    // but that doesn't cover what is in the script it names.
    (".codex/hooks", Missing::Folder),
    // Pi's project settings, extensions, MCP servers and system prompt.
    // Aitvaras's launches ignore them, the user's own Pi doesn't.
    (".pi", Missing::Folder),
    (".vscode", Missing::Folder),
    (".idea", Missing::Folder),
];

/// The same for a project that is the home folder: git's and the shells'
/// startup files, which nothing reads in any other folder.
pub const HOME_PROTECTED: &[(&str, Missing)] = &[
    (".gitconfig", Missing::File("")),
    (".config/git", Missing::Folder),
    (".bashrc", Missing::File("")),
    (".bash_profile", Missing::File("")),
    (".bash_login", Missing::File("")),
    (".profile", Missing::File("")),
    (".zshrc", Missing::File("")),
    (".zshenv", Missing::File("")),
    (".zprofile", Missing::File("")),
    (".zlogin", Missing::File("")),
    (".zlogout", Missing::File("")),
    (".bash_logout", Missing::File("")),
    (".config/fish", Missing::Folder),
    (".local/share/fish", Missing::Folder),
];

/// Where a program is set to start when the user logs in, in the home
/// folder too. Only this system's: a missing one gets a placeholder.
#[cfg(target_os = "macos")]
pub const LOGIN_PROTECTED: &[(&str, Missing)] = &[("Library/LaunchAgents", Missing::Folder)];
#[cfg(not(target_os = "macos"))]
pub const LOGIN_PROTECTED: &[(&str, Missing)] = &[
    (".config/autostart", Missing::Folder),
    (".config/systemd", Missing::Folder),
    (".local/share/systemd", Missing::Folder),
];

/// The files in a repository's git folder that decide what git runs: its
/// hooks, its config (which can name other hooks, `core.fsmonitor` or
/// `core.sshCommand`), and the files that point git at another config
/// (`commondir`, `config.worktree`). Git can't read an empty `commondir`;
/// `.` points the folder at itself, as if there were none.
const GIT_CONTROL: &[(&str, Missing)] = &[
    ("hooks", Missing::Folder),
    ("config", Missing::File("")),
    ("commondir", Missing::File(".")),
    ("config.worktree", Missing::File("")),
];

/// The same in each linked worktree's folder in the main git folder
/// (`.git/worktrees/<name>`): `commondir` there decides which config and
/// hooks the worktree uses.
const WORKTREE_CONTROL: &[(&str, Missing)] = &[
    ("commondir", Missing::File(".")),
    ("config.worktree", Missing::File("")),
];

/// At most this many folders are looked at below one `.git/modules` or
/// `.git/worktrees`, so a planted tree can't hold up a launch.
const MAX_GIT_FOLDERS: usize = 2_000;

/// The same for [`protect_linked_files`], per folder.
const MAX_LINKED_FILES: usize = 500;

/// Files that dotfile managers link into the home folder's protected
/// folders (`~/.config/fish/config.fish`): each is protected where it is,
/// if that is in the home folder too.
fn protect_linked_files(policy: &mut Policy, home: &Path) {
    let Some(real_home) = aitvaras_sandbox::real_path(home) else {
        return;
    };
    let entries = |folder: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(folder)
            .into_iter()
            .flat_map(|entries| entries.flatten().take(MAX_LINKED_FILES))
            .map(|entry| entry.path())
            .collect()
    };
    for (path, missing) in HOME_PROTECTED.iter().chain(LOGIN_PROTECTED) {
        let Missing::Folder = missing else { continue };
        for entry in entries(&home.join(path)) {
            // One folder further down too: `systemd/user`, `fish/conf.d`.
            let below = if entry.is_symlink() {
                Vec::new()
            } else {
                entries(&entry)
            };
            for link in below.into_iter().chain([entry]) {
                let Ok(to) = std::fs::read_link(&link) else {
                    continue;
                };
                let to = aitvaras_sandbox::real_or_later(&link.with_file_name("").join(to));
                if to.starts_with(&real_home) && to != real_home {
                    policy.protect(&link, Missing::File(""));
                }
            }
        }
    }
}

/// A CLI folder in `folder` that is a symlink to nothing yet
/// (`.claude -> ../shared` before `shared` exists): its own protected
/// paths can't be resolved, so the link is protected as a whole, which keeps its target from being
/// created ([`Policy::protect`]). A link to an existing folder is covered
/// by protecting the paths below it.
fn protect_dangling_links(policy: &mut Policy, folder: &Path) {
    let firsts = PROTECTED
        .iter()
        .map(|(path, _)| *path)
        .filter_map(|path| path.split('/').next());
    for first in firsts {
        let link = folder.join(first);
        let dangling = std::fs::symlink_metadata(&link).is_ok_and(|m| m.is_symlink())
            && link.canonicalize().is_err();
        if dangling {
            policy.protect(&link, Missing::Folder);
        }
    }
}

/// How deep submodules inside submodules are followed.
const MAX_MODULE_DEPTH: usize = 4;

/// Git's control files for the repository in `dir`: a worktree's `.git`
/// pointer file itself, or [`GIT_CONTROL`] in its `.git` folder and in the
/// git folder of every submodule there now (`.git/modules/…`), plus
/// [`WORKTREE_CONTROL`] for each of its linked worktrees. Never through a
/// symlink.
pub fn git_protected(dir: &Path) -> Vec<(PathBuf, Missing)> {
    let is_dir = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    let git = dir.join(".git");
    if std::fs::symlink_metadata(&git).is_ok_and(|m| m.is_file()) {
        return vec![(git, Missing::File(""))];
    }
    let entries = |path: &Path| -> Vec<PathBuf> {
        if !is_dir(path) {
            return Vec::new();
        }
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect()
    };
    let mut out = Vec::new();
    let mut seen = 0;
    let mut folders = vec![(git, 0)];
    while let Some((folder, depth)) = folders.pop() {
        out.extend(
            GIT_CONTROL
                .iter()
                .map(|(name, missing)| (folder.join(name), *missing)),
        );
        for worktree in entries(&folder.join("worktrees")) {
            seen += 1;
            if seen > MAX_GIT_FOLDERS {
                return out;
            }
            if is_dir(&worktree) {
                out.extend(
                    WORKTREE_CONTROL
                        .iter()
                        .map(|(name, missing)| (worktree.join(name), *missing)),
                );
            }
        }
        if depth == MAX_MODULE_DEPTH {
            continue;
        }
        let mut stack: Vec<(PathBuf, usize)> = entries(&folder.join("modules"))
            .into_iter()
            .map(|path| (path, depth + 1))
            .collect();
        // A submodule's git folder is any folder below `modules/` with a
        // `config`; names with slashes nest folders.
        while let Some((path, d)) = stack.pop() {
            seen += 1;
            if seen > MAX_GIT_FOLDERS {
                return out;
            }
            if !is_dir(&path) || d > MAX_MODULE_DEPTH * 2 {
                continue;
            }
            if path.join("config").is_file() {
                folders.push((path, depth + 1));
            } else {
                stack.extend(entries(&path).into_iter().map(|entry| (entry, d + 1)));
            }
        }
    }
    out
}

/// The same in the CLI's own home, which it writes otherwise: what a later
/// launch loads as configuration or instructions and the CLI never writes
/// by itself. Its settings (hooks, MCP servers, notify commands, and the
/// plugins it enables), commands, subagents and skills, its memory file,
/// and Codex's prompts and command rules. Also (#363) Claude Code's
/// `remote-settings.json` (its copy of an organization's managed settings,
/// whose hooks run even when the settings can't be fetched; inside the
/// sandbox it fetches them without updating the copy), rules, workflows,
/// output styles, `loop.md` (what a bare `/loop` runs) and
/// `hooks`, where it tells users to keep the scripts their settings name,
/// and `daemon.json`, which names what its service for background sessions
/// starts;
/// and Codex's `AGENTS.override.md` (read instead of `AGENTS.md`), hooks
/// with the folder for their scripts, subagents, `.env` (loaded into its
/// environment) and `environments.toml`
/// (programs it starts to run commands in). The skills folder has no
/// writable part (#184): Claude Code syncs the account's skills into
/// `skills/synced` and Codex installs its own into `skills/.system`, but
/// both load whatever is there, so a skill an agent planted would load in
/// every later launch. Inside the sandbox both CLIs start without writing
/// there and use the skills already in place; they update them when they
/// run outside it. Claude Code's `plugins` folder the same way (#191): an
/// enabled plugin loads from the folder `plugins/installed_plugins.json`
/// names (its copy in `plugins/cache`), an update copies it from the
/// marketplace's checkout in `plugins/marketplaces`, account plugins sync
/// into `plugins/synced`, and a plugin's hooks may run what it keeps in
/// `plugins/data`. Each of them changes what a later launch runs, so
/// there is no writable part; marketplaces and plugins update when the CLI
/// runs outside the sandbox. Codex the same: it loads plugins from
/// `plugins/cache` and copies them there from the checkouts in `.tmp`.
///
/// Not here: what the CLIs write outside the sandbox in ordinary use
/// ([`written_outside`]), and Codex's signed cloud-config cache.
fn protected_in_cli_home(kind: AgentKind) -> &'static [(&'static str, Missing)] {
    match kind {
        AgentKind::Claude => &[
            ("settings.json", Missing::File("{}")),
            ("settings.local.json", Missing::File("{}")),
            ("remote-settings.json", Missing::File("{}")),
            ("commands", Missing::Folder),
            ("agents", Missing::Folder),
            ("skills", Missing::Folder),
            ("plugins", Missing::Folder),
            ("rules", Missing::Folder),
            ("workflows", Missing::Folder),
            ("output-styles", Missing::Folder),
            ("hooks", Missing::Folder),
            ("CLAUDE.md", Missing::File("")),
            ("loop.md", Missing::File("")),
            ("daemon.json", Missing::File("{}")),
        ],
        AgentKind::Codex => &[
            ("config.toml", Missing::File("")),
            ("hooks.json", Missing::File("{}")),
            ("hooks", Missing::Folder),
            ("environments.toml", Missing::File("")),
            (".env", Missing::File("")),
            ("AGENTS.md", Missing::File("")),
            ("AGENTS.override.md", Missing::File("")),
            ("prompts", Missing::Folder),
            ("rules", Missing::Folder),
            ("skills", Missing::Folder),
            ("agents", Missing::Folder),
            ("plugins", Missing::Folder),
            (".tmp", Missing::Folder),
        ],
        // Only sessions: its own folder is each launch's ([`crate::pi`]).
        AgentKind::Pi => &[],
    }
}

/// What a later launch applies as well, but a CLI outside the sandbox (a
/// Full access chat, a sign-in) writes in ordinary use (#396): Claude
/// Code's state with its `env` table, the older file it reads instead when
/// that isn't empty, and Codex's model list with every model's base
/// instructions. Read-only in the sandbox, where both CLIs run without
/// writing them. Container mode can't have them locked for good, because
/// the CLIs there sign in as the same user; [`crate::cli_home`] cleans the
/// files before every start.
///
/// Also what both CLIs load into the shell of every command (#400): the
/// snapshot each session takes of the user's shell, and what Claude Code's
/// hooks set for a session, again when it resumes. All sessions of an
/// account share these folders. Without them commands run as well, only
/// without the user's shell aliases and functions, and a hook can't set
/// variables for later commands. `PATH` and the tool folders come from
/// [`crate::user_shell`].
///
/// Also the folder where Codex keeps each session's helper commands; a
/// launch gets its own in its temp folder ([`crate::transport`]).
///
/// Also Claude Code's `rm-guard` folder; Claude Code runs without writing it.
/// And what Claude Code keeps for its background sessions (`jobs`, `daemon`),
/// the git folders of its uploads (`seed-admin`) and the code of its mods
/// (`dev-mods`), and the programs Codex installs for its own service
/// (`packages`, `app-server-daemon`): each CLI acts on what is there
/// without asking, and Aitvaras's launches use none of it.
fn written_outside(kind: AgentKind) -> &'static [(&'static str, Missing)] {
    match kind {
        AgentKind::Claude => &[
            (".claude.json", Missing::File("{}")),
            (".config.json", Missing::File("")),
            ("shell-snapshots", Missing::Folder),
            ("session-env", Missing::Folder),
            ("rm-guard", Missing::Folder),
            ("jobs", Missing::Folder),
            ("daemon", Missing::Folder),
            ("seed-admin", Missing::Folder),
            ("dev-mods", Missing::Folder),
        ],
        AgentKind::Codex => &[
            (
                "models_cache.json",
                Missing::File(crate::cli_home::NO_MODELS),
            ),
            ("shell_snapshots", Missing::Folder),
            ("tmp", Missing::Folder),
            ("packages", Missing::Folder),
            ("app-server-daemon", Missing::Folder),
        ],
        AgentKind::Pi => &[],
    }
}

/// The CLIs' own settings in their default homes below `home`, which
/// container mode needs read-only before any launch (`aitvarasd probe`
/// checks them there).
pub fn locked_cli_settings(home: &Path) -> Vec<PathBuf> {
    AgentKind::ALL
        .iter()
        .flat_map(|&kind| {
            let dir = default_home(kind, home);
            protected_in_cli_home(kind)
                .iter()
                .map(|(path, _)| dir.join(path))
                .collect::<Vec<_>>()
        })
        .collect()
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
        // The model is at the launch's own address (`launch::ModelAccess`).
        AgentKind::Pi => &[],
    }
}

/// What the modes that may write add to the provider: GitHub, for `git`
/// and `gh` (as the Swift app's Auto did).
pub const MODE_HOSTS: &[&str] = &["github.com", "api.github.com"];

/// Where each package manager keeps what it downloads, inside the
/// project's own cache folder ([`Host::caches`]).
const CACHE_ENV: &[(&str, &str)] = &[
    ("CARGO_HOME", "cargo"),
    ("npm_config_cache", "npm"),
    ("npm_config_store_dir", "pnpm"),
    ("YARN_CACHE_FOLDER", "yarn"),
    ("PIP_CACHE_DIR", "pip"),
    ("UV_CACHE_DIR", "uv"),
    ("GOMODCACHE", "go-mod"),
    ("GOCACHE", "go-build"),
    ("BUNDLE_USER_CACHE", "bundle"),
    ("GRADLE_USER_HOME", "gradle"),
    // The Android plugin's own folder, `~/.android` otherwise: it makes the
    // key there that it signs debug builds with.
    ("ANDROID_USER_HOME", "android"),
    ("HOMEBREW_CACHE", "homebrew"),
];

/// What one launch's sandbox is built from besides the launch itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Host {
    /// The user's home folder.
    pub home: Option<PathBuf>,
    /// More paths no agent may read: Aitvaras's state folder, the homes of
    /// the other account profiles.
    pub deny: Vec<PathBuf>,
    /// Folders inside a denied one that this launch may read, never
    /// write: its chat's attachments (`Policy::read_dirs`).
    pub read: Vec<PathBuf>,
    /// The project's own package caches, which must exist already. Agents
    /// never write the caches the user's own builds run from.
    pub caches: Option<PathBuf>,
    /// Hosts the user allowed in the project (D31), reached by launches
    /// that write in it, at public addresses only.
    pub hosts: Vec<String>,
}

/// A launch's sandbox: the policy (its network is set when the proxy
/// starts), the hosts the proxy lets through, and the MCP gateway's socket,
/// which the sandbox reaches only through the proxy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxSpec {
    pub policy: Policy,
    pub hosts: HostList,
    /// Variables that point the launch at its own package caches.
    pub env: Vec<(String, String)>,
    pub gateway: Option<PathBuf>,
}

/// How much a launch may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// Writes in the project, GitHub and the package registries on the
    /// network.
    Workspace,
    /// The same, but the project is read-only: a review. It can build and test
    /// in its temp folder.
    ReadOnly,
    /// The provider only, nothing in the project.
    Locked,
}

impl Preset {
    pub fn for_launch(spec: &LaunchSpec) -> Self {
        if spec.one_shot {
            return Preset::Locked;
        }
        match spec.policy {
            PermissionPolicy::Ask
            | PermissionPolicy::Auto
            | PermissionPolicy::Plan
            | PermissionPolicy::FullAccess
                if spec.reads_only =>
            {
                Preset::ReadOnly
            }
            PermissionPolicy::Ask
            | PermissionPolicy::Auto
            | PermissionPolicy::Plan
            | PermissionPolicy::FullAccess => Preset::Workspace,
            PermissionPolicy::Lockdown => Preset::Locked,
        }
    }
}

/// Whether a launch runs without the sandbox: Full access in a chat the
/// user started, never a one-shot run or the Aitvaras chat.
pub fn leaves_sandbox(spec: &LaunchSpec) -> bool {
    spec.unsandboxed
        && spec.policy == PermissionPolicy::FullAccess
        && !spec.one_shot
        && !spec.reads_only
}

/// Whether a launch may ask to run one command outside the sandbox
/// (`run_outside_sandbox`, D31): only a launch that writes in its project
/// (the Workspace preset) and runs inside the sandbox. Never Lockdown (the
/// Aitvaras chat) or a one-shot run (background jobs). The gateway's launch
/// context takes it from here, so it can't disagree with the preset.
pub fn may_leave_sandbox(spec: &LaunchSpec) -> bool {
    Preset::for_launch(spec) == Preset::Workspace && !leaves_sandbox(spec)
}

/// The sandbox for one launch, or `None` when it runs without one
/// ([`leaves_sandbox`]).
pub fn for_launch(kind: AgentKind, spec: &LaunchSpec, host: &Host) -> Option<SandboxSpec> {
    (!leaves_sandbox(spec)).then(|| build(Some(kind), spec, host))
}

/// The sandbox for a command Aitvaras runs for the launch by itself, with a
/// proxy of its own (`run_with_hosts`, D31): the launch's project, but
/// neither the CLI's home and login, nor the provider's hosts, nor the
/// gateway. `None` for a launch that can't have one ([`may_leave_sandbox`]).
pub fn for_command(spec: &LaunchSpec, host: &Host) -> Option<SandboxSpec> {
    may_leave_sandbox(spec).then(|| build(None, spec, host))
}

/// `kind`: the CLI that runs in it; `None` for a plain command.
fn build(kind: Option<AgentKind>, spec: &LaunchSpec, host: &Host) -> SandboxSpec {
    let preset = Preset::for_launch(spec);
    let mut policy = Policy::new();
    if preset == Preset::Workspace {
        for dir in std::iter::once(&spec.cwd).chain(&spec.extra_dirs) {
            policy.write_dir(dir);
            let is_home = host
                .home
                .as_deref()
                .and_then(aitvaras_sandbox::real_path)
                .is_some_and(|home| aitvaras_sandbox::real_path(dir) == Some(home));
            let home_paths = [HOME_PROTECTED, LOGIN_PROTECTED].concat();
            let home_paths = home_paths.iter().filter(|_| is_home);
            for (path, missing) in PROTECTED.iter().chain(home_paths) {
                policy.protect(&dir.join(path), *missing);
            }
            if is_home {
                protect_linked_files(&mut policy, dir);
            }
            protect_dangling_links(&mut policy, dir);
            // Repositories and CLI folders in subfolders aren't protected
            // (D31, "Not covered"). In Auto the reviewer (D33) watches
            // writes there.
            for (path, missing) in git_protected(dir) {
                policy.protect(&path, missing);
            }
        }
    }
    if preset == Preset::ReadOnly {
        for dir in std::iter::once(&spec.cwd).chain(&spec.extra_dirs) {
            // It may lie in a folder nobody else reads (a project in General),
            // or in one that is writable, such as the temp folder.
            policy.read_dir(dir);
            policy.protect(dir, Missing::Folder);
        }
    }
    if let Some(kind) = kind {
        for dir in cli_home(kind, spec, host.home.as_deref()) {
            policy.write_dir(&dir);
            if is_cli_home(kind, spec, host.home.as_deref(), &dir) {
                // Every later launch loads them: read-only in container mode
                // too (`Policy::locked`).
                for (path, missing) in protected_in_cli_home(kind) {
                    policy.protect_locked(&dir.join(path), *missing);
                }
                for (path, missing) in written_outside(kind) {
                    policy.protect(&dir.join(path), *missing);
                }
            }
        }
        for dir in own_caches(kind, host.home.as_deref()) {
            policy.write_real_dir(dir);
        }
        // The user's saved passwords, also in a project that holds them: the
        // home folder or `~/Library`. Only Claude Code changes its own there
        // ([`own_caches`]).
        if kind != AgentKind::Claude
            && cfg!(target_os = "macos")
            && let Some(home) = &host.home
        {
            policy.protect(&home.join("Library/Keychains"), Missing::Folder);
        }
    } else {
        // No command that reaches another host reads a login.
        if let Some(home) = &spec.profile.home {
            policy.deny_read(home);
        }
        if let Some(home) = &host.home {
            policy.deny_read(&home.join("Library/Keychains"));
        }
    }
    if let Some(home) = &host.home {
        for denied in DENIED.iter().chain(USER_CLI) {
            policy.deny_read(&home.join(denied));
        }
        // Every other account's login and sessions, of either CLI. The
        // launch's own home is carved out of the accounts' folder.
        for &other in AgentKind::ALL {
            let dir = default_home(other, home);
            if !kind.is_some_and(|kind| is_cli_home(kind, spec, Some(home), &dir)) {
                policy.deny_read(&dir);
            }
        }
        policy.deny_read(&home.join(crate::launch::ACCOUNTS_DIR));
    }
    for path in &host.deny {
        policy.deny_read(path);
    }
    for path in moved_credentials(&spec.profile.env) {
        policy.deny_read(&path);
    }
    for path in &host.read {
        policy.read_dir(path);
    }
    // Every deny stays. The launch's own folders inside a denied one (a
    // project in General sits inside Aitvaras's state folder) are carved
    // out of it, and a denied path inside them (`.ssh` when the project is
    // the home folder) stays denied (`Policy::deny_read`).
    let gateway = spec
        .gateway
        .as_ref()
        .and_then(|g| g.socket())
        .filter(|_| !spec.one_shot && kind.is_some());
    let mut hosts = kind.map_or_else(HostList::default, |kind| {
        HostList::new(provider_hosts(kind))
    });
    let mut env = Vec::new();
    if preset != Preset::Locked {
        for extra in MODE_HOSTS.iter().chain(REGISTRY_HOSTS) {
            hosts.add(extra);
        }
        for chosen in &host.hosts {
            hosts.add_chosen(chosen);
        }
        if let Some(caches) = host.caches.as_deref().and_then(aitvaras_sandbox::real_path) {
            policy.write_dir(&caches);
            env = CACHE_ENV
                .iter()
                .map(|(key, dir)| {
                    let dir = caches.join(dir).to_string_lossy().into_owned();
                    ((*key).to_owned(), dir)
                })
                .collect();
        }
    }
    SandboxSpec {
        policy,
        hosts,
        env,
        gateway,
    }
}

/// Opens a file the user attaches. It is judged by the file that was
/// opened, not by the path it was reached through. The copy lands in a
/// folder the chat's agent reads (D31), so a file no agent may read
/// (keys, mail, Aitvaras's state, a CLI's home, `host.deny`) is refused,
/// with `host.read` as the exceptions. A link an agent planted, a linked
/// folder on the way, or a second hard link can't bring one in either.
/// The error is the reason, worded for the user.
pub fn open_for_attaching(
    host: &Host,
    path: &Path,
) -> Result<(std::fs::File, std::fs::Metadata), String> {
    open_allowed(host, path).map(|(file, meta, _)| (file, meta))
}

/// Opens a file of a chat's `folder` that leaves this device (D51), by the
/// rules of [`open_for_attaching`], and only if the file that was opened is
/// inside the folder and not git's own.
pub fn open_inside(
    host: &Host,
    folder: &Path,
    path: &Path,
) -> Result<(std::fs::File, std::fs::Metadata), String> {
    let outside = || "it isn't in this chat's folder".to_owned();
    let folder = folder.canonicalize().map_err(|_| outside())?;
    let (file, meta, real) = open_allowed(host, &folder.join(path))?;
    let inside = real.strip_prefix(&folder).map_err(|_| outside())?;
    if inside
        .components()
        .any(|part| part.as_os_str().eq_ignore_ascii_case(".git"))
    {
        return Err("it's one of git's own files".into());
    }
    Ok((file, meta))
}

/// The opened file with its real path.
fn open_allowed(
    host: &Host,
    path: &Path,
) -> Result<(std::fs::File, std::fs::Metadata, PathBuf), String> {
    // Without blocking: opening a named pipe an agent planted would
    // otherwise wait for a writer forever. Reading a file is unaffected.
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = options.open(path).map_err(|error| error.to_string())?;
    let meta = file.metadata().map_err(|error| error.to_string())?;
    if !meta.is_file() {
        return Err("it isn't a file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() > 1 {
            return Err("it has more than one name (a hard link); attach a copy of it".into());
        }
    }
    let real = real_path(&file).map_err(|error| error.to_string())?;
    let mut denied = Policy::new();
    if let Some(home) = &host.home {
        for path in DENIED.iter().chain(USER_CLI) {
            denied.deny_read(&home.join(path));
        }
        for &kind in AgentKind::ALL {
            denied.deny_read(&default_home(kind, home));
        }
        denied.deny_read(&home.join(crate::launch::ACCOUNTS_DIR));
    }
    for path in &host.deny {
        denied.deny_read(path);
    }
    for path in &host.read {
        denied.read_dir(path);
    }
    if denied.is_read_denied(&real) {
        return Err("it's in a folder agents may not read".into());
    }
    Ok((file, meta, real))
}

/// The path of the file `file` has open, with every link resolved.
#[cfg(target_vendor = "apple")]
fn real_path(file: &std::fs::File) -> std::io::Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let path = rustix::fs::getpath(file)?;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(path.as_bytes())))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn real_path(file: &std::fs::File) -> std::io::Result<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
fn real_path(_file: &std::fs::File) -> std::io::Result<PathBuf> {
    Err(std::io::Error::other(
        "attaching files isn't supported on this system",
    ))
}

/// Where the CLI keeps its login, sessions and settings: it writes there,
/// whatever the mode.
fn cli_home(kind: AgentKind, spec: &LaunchSpec, home: Option<&Path>) -> Vec<PathBuf> {
    match (&spec.profile.home, home) {
        (Some(profile_home), _) => vec![profile_home.clone()],
        (None, Some(home)) => vec![default_home(kind, home)],
        (None, None) => Vec::new(),
    }
}

/// The real paths of the CLI's folders elsewhere in the home folder, which
/// it writes too: its cache and, for Claude Code on macOS, the keychain.
/// One reached through a link is left out: a launch whose project is the
/// home folder could have planted it.
fn own_caches(kind: AgentKind, home: Option<&Path>) -> Vec<PathBuf> {
    let Some(home) = home.and_then(aitvaras_sandbox::real_path) else {
        return Vec::new();
    };
    let caches = home.join(if cfg!(target_os = "macos") {
        "Library/Caches"
    } else {
        ".cache"
    });
    let mut own = vec![caches.join(match kind {
        AgentKind::Claude => "claude-cli-nodejs",
        AgentKind::Codex => "codex",
        AgentKind::Pi => return Vec::new(),
    })];
    // Claude Code keeps its login in the macOS keychain and saves a
    // refreshed token there (D13). Their own access lists keep others from
    // reading the items, but not from deleting or overwriting the file.
    if kind == AgentKind::Claude && cfg!(target_os = "macos") {
        own.push(home.join("Library/Keychains"));
    }
    own.retain(|dir| aitvaras_sandbox::real_path(dir).as_ref() == Some(dir));
    own
}

/// Whether `dir` is the CLI's own home.
fn is_cli_home(kind: AgentKind, spec: &LaunchSpec, home: Option<&Path>, dir: &Path) -> bool {
    match (&spec.profile.home, home) {
        (Some(profile_home), _) => dir == profile_home,
        (None, Some(home)) => default_home(kind, home) == dir,
        (None, None) => false,
    }
}

fn default_home(kind: AgentKind, home: &Path) -> PathBuf {
    match kind {
        // Aitvaras's own folder for Claude Code, its `.claude.json`
        // included (`launch::CLAUDE_HOME`).
        AgentKind::Claude => crate::launch::claude_home(home),
        AgentKind::Codex => crate::launch::codex_home(home),
        // Every chat's sessions; a launch has one chat's as its profile's.
        AgentKind::Pi => home.join(crate::launch::PI_HOME),
    }
}

/// The user's own Claude Code folder and state file, which no launch
/// reads or writes: Aitvaras's launches have their own
/// (`launch::CLAUDE_HOME`). Its backups, file history, settings and IDE
/// locks hold as much as its login, and what an agent planted there (an
/// MCP server, a hook, a skill) would run in the user's own sessions,
/// unsandboxed. The same for the user's own Codex folder
/// (`launch::CODEX_HOME_DIR`, D13): its login, sessions and command rules.
/// And for the user's own Pi.
const USER_CLI: &[&str] = &[".claude", ".claude.json", ".codex", ".pi"];

/// Refuses a CLI the launch couldn't run: one installed in a folder no
/// agent may read, such as Claude Code's old installer's `~/.claude/local`.
pub fn program_reachable(sandbox: &SandboxSpec, program: &Path) -> Result<(), String> {
    let real = aitvaras_sandbox::real_path(program).unwrap_or_else(|| program.to_path_buf());
    if sandbox.policy.is_read_denied(&real) {
        let folder = real.parent().unwrap_or(&real);
        return Err(format!(
            "it's installed in {}, which agents can't read; install it with its \
             standard installer instead",
            folder.display()
        ));
    }
    Ok(())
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
            ".aitvaras/claude",
            ".claude",
            ".codex",
            ".aitvaras/codex",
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
            ..Host::default()
        }
    }

    /// A project's launches write their own caches inside the denied state
    /// folder, never another project's and never the user's.
    #[test]
    fn package_caches_are_the_projects_own() {
        let f = fixture();
        let caches = f.home.join("state/caches/one");
        let other = f.home.join("state/caches/two");
        for dir in [&caches, &other] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let host = Host {
            caches: Some(caches.clone()),
            ..host(&f)
        };
        for policy in [PermissionPolicy::Ask, PermissionPolicy::Auto] {
            let sandbox = for_launch(AgentKind::Claude, &spec(&f, policy), &host).unwrap();
            assert!(sandbox.policy.write_dirs.contains(&caches));
            assert!(!sandbox.policy.is_read_denied(&caches.join("cargo")));
            assert!(sandbox.policy.is_read_denied(&other.join("cargo")));
            assert!(!sandbox.policy.write_dirs.contains(&f.home.join(".cargo")));
            let cargo = caches.join("cargo").to_string_lossy().into_owned();
            assert!(sandbox.env.contains(&("CARGO_HOME".into(), cargo)));
            assert!(sandbox.hosts.allows("index.crates.io"));
            assert!(!sandbox.hosts.allows("evil.crates.io"));
        }
        // Lockdown and background jobs: no caches, no registries.
        let mut one_shot = spec(&f, PermissionPolicy::Auto);
        one_shot.one_shot = true;
        for spec in [spec(&f, PermissionPolicy::Lockdown), one_shot] {
            let sandbox = for_launch(AgentKind::Claude, &spec, &host).unwrap();
            assert!(!sandbox.policy.write_dirs.contains(&caches));
            assert!(sandbox.env.is_empty());
            assert!(!sandbox.hosts.allows("registry.npmjs.org"));
        }
    }

    #[test]
    fn only_workspace_launches_inside_the_sandbox_may_leave_it() {
        let f = fixture();
        let leaves = |policy, edit: fn(&mut LaunchSpec)| {
            let mut spec = spec(&f, policy);
            edit(&mut spec);
            may_leave_sandbox(&spec)
        };
        assert!(leaves(PermissionPolicy::Auto, |_| {}));
        assert!(leaves(PermissionPolicy::Plan, |_| {}));
        assert!(leaves(PermissionPolicy::FullAccess, |_| {}));
        assert!(!leaves(PermissionPolicy::Lockdown, |_| {}));
        assert!(!leaves(PermissionPolicy::Lockdown, |s| s.unsandboxed = true));
        assert!(!leaves(PermissionPolicy::Auto, |s| s.one_shot = true));
        assert!(!leaves(PermissionPolicy::FullAccess, |s| s.unsandboxed = true));
    }

    /// A review reads its project, also where nobody else may (General's
    /// folder lies in the state folder), and never writes it, also in a
    /// folder that is writable otherwise. It can build: it has the caches.
    #[test]
    fn a_reviews_project_is_read_only() {
        let f = fixture();
        let caches = f.home.join("state/caches/one");
        let general = f.home.join("state/workspace");
        let in_caches = caches.join("checkout");
        for dir in [&caches, &general, &in_caches] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let host = Host {
            caches: Some(caches.clone()),
            ..host(&f)
        };
        for project in [&f.project, &general, &in_caches] {
            let mut spec = spec(&f, PermissionPolicy::FullAccess);
            spec.cwd = project.clone();
            (spec.reads_only, spec.unsandboxed) = (true, true);
            assert!(!may_leave_sandbox(&spec));
            assert_eq!(spec.mcp_reach(), crate::McpReach::gateway_only());
            let policy = for_launch(AgentKind::Claude, &spec, &host).unwrap().policy;
            assert!(!policy.write_dirs.contains(project));
            assert!(policy.protect.contains(project), "{project:?}");
            assert!(!policy.is_read_denied(&project.join("a.rs")));
            assert!(policy.write_dirs.contains(&caches));
        }
    }

    /// A chat's own attachments inside the denied state folder are
    /// readable, never writable; the rest of the folder stays denied.
    #[test]
    fn a_chats_attachments_are_readable_in_the_denied_state_folder() {
        let f = fixture();
        let own = f.home.join("state/attachments/chat-a");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(f.home.join("state/attachments/chat-b")).unwrap();
        let mut host = host(&f);
        host.read = vec![own.clone()];
        let sandbox = for_launch(
            AgentKind::Claude,
            &spec(&f, PermissionPolicy::FullAccess),
            &host,
        )
        .unwrap();
        let own = own.canonicalize().unwrap();
        let state = f.home.join("state").canonicalize().unwrap();
        assert!(!sandbox.policy.is_read_denied(&own.join("shot.png")));
        assert!(
            sandbox
                .policy
                .is_read_denied(&state.join("attachments/chat-b/x"))
        );
        assert!(sandbox.policy.is_read_denied(&state.join("core.sqlite")));
        assert_eq!(sandbox.policy.writable_root(&own.join("x")), None);
    }

    /// The user's own Claude Code folder stays out of reach entirely (its
    /// backups, file history and settings hold as much as its login), and
    /// a CLI installed inside it is refused with a reason, not started
    /// blind into a folder it can't read.
    #[test]
    fn the_users_own_claude_folder_is_out_of_reach() {
        let f = fixture();
        std::fs::create_dir_all(f.home.join(".claude/local")).unwrap();
        let installed = f.home.join(".claude/local/claude");
        std::fs::write(&installed, "#!/bin/sh\n").unwrap();
        let elsewhere = f.home.join("code/claude");
        std::fs::write(&elsewhere, "#!/bin/sh\n").unwrap();
        for &kind in AgentKind::ALL {
            let sandbox = for_launch(kind, &spec(&f, PermissionPolicy::Auto), &host(&f)).unwrap();
            for private in [
                ".claude/.credentials.json",
                ".claude/backups/.claude.json.backup.1",
                ".claude/file-history/s/x",
                ".claude/settings.json",
                ".claude/ide/1.lock",
                ".claude.json",
            ] {
                assert!(
                    sandbox.policy.is_read_denied(&f.home.join(private)),
                    "{kind:?} {private}"
                );
            }
            let refused = program_reachable(&sandbox, &installed).unwrap_err();
            assert!(refused.contains(".claude/local"), "{refused}");
            assert!(program_reachable(&sandbox, &elsewhere).is_ok());
        }
    }

    /// #344: an account's agent reaches its own home and no other
    /// account's, the first account of the same CLI included.
    #[test]
    fn accounts_never_read_each_other() {
        let f = fixture();
        let accounts = f.home.join(crate::launch::ACCOUNTS_DIR);
        for dir in ["claude-a1", "claude-b2", "codex-c3"] {
            std::fs::create_dir_all(accounts.join(dir)).unwrap();
        }
        for policy in [
            PermissionPolicy::Auto,
            PermissionPolicy::Plan,
            PermissionPolicy::Lockdown,
        ] {
            let mut launch = spec(&f, policy);
            launch.profile.home = Some(accounts.join("claude-a1"));
            let p = for_launch(AgentKind::Claude, &launch, &host(&f))
                .unwrap()
                .policy;
            assert!(!p.is_read_denied(&accounts.join("claude-a1/.credentials.json")));
            assert!(p.write_dirs.contains(&accounts.join("claude-a1")));
            for other in [
                accounts.join("claude-b2/.credentials.json"),
                accounts.join("codex-c3/auth.json"),
                f.home.join(".aitvaras/claude/.credentials.json"),
                f.home.join(".aitvaras/codex/auth.json"),
            ] {
                assert!(p.is_read_denied(&other), "{}", other.display());
            }
            // The first account doesn't read the others either.
            let p = for_launch(AgentKind::Claude, &spec(&f, policy), &host(&f))
                .unwrap()
                .policy;
            assert!(p.is_read_denied(&accounts.join("claude-a1/.credentials.json")));
            assert!(!p.is_read_denied(&f.home.join(".aitvaras/claude/settings.json")));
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
        // Aitvaras's own Claude Code folder, never the user's.
        assert!(p.write_dirs.contains(&f.home.join(".aitvaras/claude")));
        assert!(!p.write_dirs.contains(&f.home.join(".claude")));
        assert!(p.write_files.is_empty());
        assert!(p.is_read_denied(&f.home.join(".claude.json")));
        assert!(p.is_read_denied(&f.home.join(".ssh/id_ed25519")));
        assert!(p.is_read_denied(&f.home.join("state/db.sqlite")));
        // The other agent's login is off limits.
        assert!(p.is_read_denied(&f.home.join(".aitvaras/codex/auth.json")));
        // The user's own Codex folder, with its login and command rules
        // (D13, #251).
        assert!(p.is_read_denied(&f.home.join(".codex/auth.json")));
        assert!(p.is_read_denied(&f.home.join(".codex/rules/default.rules")));
        assert!(!p.is_read_denied(&f.home.join(".aitvaras/claude/settings.json")));
        // The CLI's own settings stay read-only in container mode too; the
        // project's are protected only where the namespaces are.
        assert!(
            p.locked
                .contains(&f.home.join(".aitvaras/claude/settings.json"))
        );
        assert!(p.locked.contains(&f.home.join(".aitvaras/claude/commands")));
        assert!(!p.locked.iter().any(|l| l.starts_with(&f.project)));
        assert_eq!(
            locked_cli_settings(&f.home),
            [
                ".aitvaras/claude/settings.json",
                ".aitvaras/claude/settings.local.json",
                ".aitvaras/claude/remote-settings.json",
                ".aitvaras/claude/commands",
                ".aitvaras/claude/agents",
                ".aitvaras/claude/skills",
                ".aitvaras/claude/plugins",
                ".aitvaras/claude/rules",
                ".aitvaras/claude/workflows",
                ".aitvaras/claude/output-styles",
                ".aitvaras/claude/hooks",
                ".aitvaras/claude/CLAUDE.md",
                ".aitvaras/claude/loop.md",
                ".aitvaras/claude/daemon.json",
                ".aitvaras/codex/config.toml",
                ".aitvaras/codex/hooks.json",
                ".aitvaras/codex/hooks",
                ".aitvaras/codex/environments.toml",
                ".aitvaras/codex/.env",
                ".aitvaras/codex/AGENTS.md",
                ".aitvaras/codex/AGENTS.override.md",
                ".aitvaras/codex/prompts",
                ".aitvaras/codex/rules",
                ".aitvaras/codex/skills",
                ".aitvaras/codex/agents",
                ".aitvaras/codex/plugins",
                ".aitvaras/codex/.tmp"
            ]
            .map(|path| f.home.join(path))
        );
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
        assert!(
            sandbox
                .policy
                .write_dirs
                .contains(&f.home.join(".aitvaras/codex"))
        );
        for claude in [
            ".aitvaras/claude/.credentials.json",
            ".claude/.credentials.json",
        ] {
            assert!(
                sandbox.policy.is_read_denied(&f.home.join(claude)),
                "{claude}"
            );
        }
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
        for token in [
            ".npmrc",
            ".pypirc",
            ".config/pip/pip.conf",
            ".pip/pip.conf",
            "Library/Application Support/pip/pip.conf",
            ".cargo/credentials.toml",
            ".gradle/gradle.properties",
            ".config/gh/hosts.yml",
            ".config/glab-cli/config.yml",
            "Library/Application Support/glab-cli/config.yml",
            ".config/git/credentials",
            ".android/adbkey",
        ] {
            assert!(
                sandbox.policy.is_read_denied(&f.home.join(token)),
                "{token}"
            );
        }
        // The rest of cargo's home stays readable (its registry cache).
        assert!(
            !sandbox
                .policy
                .is_read_denied(&f.home.join(".cargo/registry/index"))
        );
    }

    #[test]
    fn moved_registry_credentials_are_denied_too() {
        let f = fixture();
        let at = |path: &str| f.home.join(path).to_string_lossy().into_owned();
        std::fs::write(f.home.join("npmrc"), "").unwrap();
        // One that is there, and another below that isn't.
        std::fs::create_dir_all(f.home.join("keys/work")).unwrap();
        std::fs::create_dir_all(f.home.join("cfg/google-chrome/Default")).unwrap();
        let mut spec = spec(&f, PermissionPolicy::Auto);
        spec.profile.env = [
            ("NPM_CONFIG_USERCONFIG", at("npmrc")),
            ("npm_config_userconfig", "relative/npmrc".into()),
            ("PIP_CONFIG_FILE", "/dev/null".into()),
            ("CARGO_HOME", at("tools/cargo")),
            ("GRADLE_USER_HOME", at("tools/gradle")),
            ("GH_CONFIG_DIR", at("tools/gh")),
            ("GLAB_CONFIG_DIR", at("tools/glab")),
            ("PGPASSFILE", at("tools/pg/pass")),
            ("PGSERVICEFILE", at("tools/pg/services")),
            ("MYSQL_TEST_LOGIN_FILE", at("tools/mysql")),
            ("ANDROID_USER_HOME", at("tools/android")),
            ("ANDROID_SDK_HOME", at("tools/sdk")),
            (
                "ADB_VENDOR_KEYS",
                format!("{}:/dev/null:{}", at("keys/work"), at("keys/lab.adb_key")),
            ),
            ("XDG_CONFIG_HOME", at("cfg")),
            ("EDITOR", at("editor")),
        ]
        .map(|(key, value)| (key.to_owned(), value))
        .to_vec();
        // Also those that don't exist yet.
        let moved = [
            "npmrc",
            "tools/cargo/credentials.toml",
            "tools/cargo/credentials",
            "tools/gradle/gradle.properties",
            "tools/gh/hosts.yml",
            "tools/glab/config.yml",
            "tools/pg/pass",
            "tools/pg/services",
            "tools/mysql",
            "tools/android/adbkey",
            "tools/sdk/.android/adbkey",
            "keys/work/phone.adb_key",
            "keys/lab.adb_key",
            "cfg/pip/pip.conf",
            "cfg/gh/hosts.yml",
            "cfg/glab-cli/config.yml",
            "cfg/git/credentials",
            "cfg/google-chrome/Default/Cookies",
        ]
        .map(|path| f.home.join(path));
        let policy = for_launch(AgentKind::Claude, &spec, &host(&f))
            .unwrap()
            .policy;
        for path in moved {
            assert!(policy.is_read_denied(&path), "{}", path.display());
        }
        assert!(!policy.is_read_denied(Path::new("/dev/null")));
        assert!(!policy.is_read_denied(&f.home.join("tools/cargo/registry")));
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
            for path in [
                "settings.json",
                "CLAUDE.md",
                "commands",
                "agents",
                "skills",
                "plugins",
            ] {
                assert!(
                    protected(&f.home.join(".aitvaras/claude").join(path)),
                    "{policy:?} {path}"
                );
            }
            assert!(
                !protected(&f.home.join(".aitvaras/claude/projects")),
                "{policy:?}"
            );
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
                .contains(&f.home.join(".aitvaras/codex/config.toml"))
        );
        assert!(
            sandbox
                .policy
                .protect
                .contains(&f.project.join(".git/config"))
        );
    }

    #[test]
    fn git_control_files_of_repositories_worktrees_and_submodules() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join(".git/modules/lib/a/modules/inner")).unwrap();
        std::fs::write(repo.join(".git/modules/lib/a/config"), "").unwrap();
        std::fs::write(repo.join(".git/modules/lib/a/modules/inner/config"), "").unwrap();
        // A linked worktree's folder: its `commondir` picks the config
        // and hooks it uses.
        std::fs::create_dir_all(repo.join(".git/worktrees/w")).unwrap();
        std::fs::write(repo.join(".git/worktrees/w/commondir"), "../..\n").unwrap();
        let found: Vec<PathBuf> = git_protected(&repo).into_iter().map(|(p, _)| p).collect();
        for path in [
            ".git/hooks",
            ".git/config",
            ".git/commondir",
            ".git/config.worktree",
            ".git/modules/lib/a/hooks",
            ".git/modules/lib/a/config",
            ".git/modules/lib/a/modules/inner/commondir",
            ".git/worktrees/w/commondir",
            ".git/worktrees/w/config.worktree",
        ] {
            assert!(found.contains(&repo.join(path)), "{path}: {found:?}");
        }
        // What stands in for a missing `commondir` must be one git reads
        // as "no other folder".
        assert!(git_protected(&repo).contains(&(repo.join(".git/commondir"), Missing::File("."))));
        let worktree = root.join("worktree");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(worktree.join(".git"), "gitdir: ../repo/.git/worktrees/w\n").unwrap();
        assert_eq!(
            git_protected(&worktree),
            vec![(worktree.join(".git"), Missing::File(""))]
        );
    }

    #[test]
    fn a_planted_modules_symlink_isnt_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        // Somewhere with a submodule-like folder that must not be walked.
        std::fs::create_dir_all(root.join("elsewhere/sub")).unwrap();
        std::fs::write(root.join("elsewhere/sub/config"), "").unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), repo.join(".git/modules")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), repo.join(".git/worktrees")).unwrap();
        let found = git_protected(&repo);
        assert_eq!(found.len(), GIT_CONTROL.len(), "{found:?}");
    }

    #[test]
    fn shell_and_git_startup_files_only_in_the_home_folder() {
        let f = fixture();
        let sandbox = for_launch(
            AgentKind::Claude,
            &spec(&f, PermissionPolicy::Auto),
            &host(&f),
        )
        .unwrap();
        let protect = &sandbox.policy.protect;
        assert!(protect.contains(&f.project.join(".mcp.json")));
        assert!(!protect.contains(&f.project.join(".bashrc")));
        let mut home_spec = spec(&f, PermissionPolicy::Auto);
        home_spec.cwd = f.home.clone();
        let sandbox = for_launch(AgentKind::Claude, &home_spec, &host(&f)).unwrap();
        for path in [".bashrc", ".zshrc", ".gitconfig"] {
            assert!(
                sandbox.policy.protect.contains(&f.home.join(path)),
                "{path}"
            );
        }
    }

    /// The home folder and a project keep their rules when they are opened
    /// below macOS's data volume, whichever of the two is (#389).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_opened_below_the_data_volume_gets_the_same_policy() {
        let f = fixture();
        std::fs::create_dir_all(f.project.join(".git")).unwrap();
        let on_data =
            |path: &Path| Path::new("/System/Volumes/Data").join(path.strip_prefix("/").unwrap());
        for project in [&f.home, &f.project] {
            let policy = |home: PathBuf, cwd: PathBuf| {
                let mut spec = spec(&f, PermissionPolicy::Auto);
                spec.cwd = cwd;
                let host = Host {
                    home: Some(home),
                    ..host(&f)
                };
                for_launch(AgentKind::Claude, &spec, &host).unwrap().policy
            };
            let usual = policy(f.home.clone(), project.clone());
            assert!(usual.write_dirs.contains(project));
            assert_eq!(
                usual.protect.contains(&project.join(".zshrc")),
                *project == f.home
            );
            for (home, cwd) in [
                (f.home.clone(), on_data(project)),
                (on_data(&f.home), project.clone()),
                (on_data(&f.home), on_data(project)),
            ] {
                let other = policy(home.clone(), cwd.clone());
                assert_eq!(other, usual, "home {home:?}, project {cwd:?}");
            }
        }
    }

    /// Claude Code reads a schedule file without a list as broken and then
    /// saves nothing in the project, outside the sandbox either while the
    /// placeholder stands there (Linux).
    #[test]
    fn the_schedule_placeholder_is_an_empty_list_of_tasks() {
        let (_, missing) = PROTECTED
            .iter()
            .find(|(path, _)| *path == ".claude/scheduled_tasks.json")
            .unwrap();
        let Missing::File(contents) = missing else {
            panic!("a file: {missing:?}");
        };
        let json: serde_json::Value = serde_json::from_str(contents).unwrap();
        assert_eq!(json, serde_json::json!({ "tasks": [] }));
    }

    #[test]
    fn only_the_project_folder_itself_is_protected_not_its_subfolders() {
        let f = fixture();
        std::fs::create_dir_all(f.project.join("libs/inner/.git")).unwrap();
        std::fs::create_dir_all(f.project.join("packages/a/.claude/skills")).unwrap();
        let sandbox = for_launch(
            AgentKind::Claude,
            &spec(&f, PermissionPolicy::Auto),
            &host(&f),
        )
        .unwrap();
        let protect = &sandbox.policy.protect;
        for (path, _) in PROTECTED {
            assert!(protect.contains(&f.project.join(path)), "{path}");
        }
        // D31, "Not covered": no scan below the project (#189 dropped).
        let below = |p: &Path| {
            p.starts_with(f.project.join("libs")) || p.starts_with(f.project.join("packages"))
        };
        assert!(!protect.iter().any(|p| below(p)), "{protect:?}");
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

    /// The server image prepares every setting container mode locks, in
    /// the CLIs' Aitvaras homes, and none in the user's own: an image
    /// that misses one refuses every agent launch (`aitvarasd probe`).
    #[test]
    fn server_image_prepares_every_locked_setting() {
        let dockerfile = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../deploy/docker/Dockerfile"
        ))
        .unwrap();
        let home = Path::new("/var/lib/aitvarasd");
        for locked in locked_cli_settings(home) {
            let relative = locked.strip_prefix(home).unwrap().to_str().unwrap();
            assert!(
                dockerfile.contains(&format!("\"$h/{relative}\"")),
                "deploy/docker/Dockerfile doesn't prepare {relative}"
            );
        }
        for own in USER_CLI {
            assert!(
                !dockerfile.contains(&format!("\"$h/{own}/")),
                "deploy/docker/Dockerfile prepares the user's own {own}"
            );
        }
    }
}
