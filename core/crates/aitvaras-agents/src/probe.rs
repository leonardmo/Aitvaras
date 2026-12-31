//! First-time setup help (#82): is the CLI there, signed in, and new enough?
//!
//! The probe runs only the CLI's own `--version` and login-status commands
//! in the profile's environment. It never reads credential files (D13).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use aitvaras_sandbox::disclaim::{Environment, disclaim};
use aitvaras_sandbox::spawn::default_signals;
use serde::Serialize;
use tokio::process::Command;

use crate::agent::AgentKind;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum SetupState {
    /// Not installed: show the official install instructions and Check
    /// again.
    Missing,
    /// Installed, but this profile isn't signed in: offer the CLI's own
    /// sign-in.
    SignedOut {
        version: String,
    },
    /// Signed in with an API key instead of a subscription login. Aitvaras
    /// uses API keys only when the user added one (D13).
    ApiKey {
        version: String,
    },
    /// Older than the oldest version the adapter was recorded against.
    Incompatible {
        version: String,
        minimum: String,
    },
    /// The CLI runs but didn't answer as expected.
    Unusable {
        reason: String,
    },
    Ready {
        version: String,
    },
}

/// The oldest versions the adapters are known to work with.
pub fn minimum_version(kind: AgentKind) -> (u32, u32, u32) {
    match kind {
        AgentKind::Claude => (2, 1, 341),
        AgentKind::Codex => (0, 166, 0),
        AgentKind::Pi => (1, 11, 0),
    }
}

/// The oldest version Aitvaras works with, when `version` is older.
/// `None`: it is new enough, or no version can be read from it.
pub fn too_old(kind: AgentKind, version: &str) -> Option<String> {
    let numbers = crate::models::version_numbers(version)?;
    let (a, b, c) = minimum_version(kind);
    (numbers < vec![u64::from(a), u64::from(b), u64::from(c)]).then(|| format!("{a}.{b}.{c}"))
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// The CLI's version as `major.minor.patch`, or `None` when `--version`
/// fails or can't be read.
pub async fn version(program: &Path, env: &[(String, String)]) -> Option<String> {
    match run(program, &["--version"], env).await {
        Ok((true, out)) => parse_version(&out).map(|(a, b, c)| format!("{a}.{b}.{c}")),
        _ => None,
    }
}

/// The version word `--version` prints, exactly as it is there: a preview
/// (`1.2.0-alpha.3`) isn't the release it is named after.
pub async fn exact_version(program: &Path, env: &[(String, String)]) -> Option<String> {
    match run(program, &["--version"], env).await {
        Ok((true, out)) => out
            .split_whitespace()
            .find(|word| word.starts_with(|first: char| first.is_ascii_digit()))
            .map(str::to_owned),
        _ => None,
    }
}

/// Check one CLI for one profile. `program` is the located executable
/// (`None` when it wasn't found); `env` is the profile's child environment.
pub async fn probe(
    kind: AgentKind,
    program: Option<&Path>,
    env: &[(String, String)],
) -> SetupState {
    let Some(program) = program else {
        return SetupState::Missing;
    };
    if let Err(error) = crate::cli_home::clean_for(kind, env) {
        return SetupState::Unusable {
            reason: error.to_string(),
        };
    }
    let version = match run(program, &["--version"], env).await {
        Ok((true, out)) => match parse_version(&out) {
            Some(version) => version,
            None => {
                return SetupState::Unusable {
                    reason: "the version can't be read".into(),
                };
            }
        },
        Ok((false, _)) => {
            return SetupState::Unusable {
                reason: "--version failed".into(),
            };
        }
        Err(Outcome::NotFound) => return SetupState::Missing,
        Err(Outcome::TimedOut) => {
            return SetupState::Unusable {
                reason: "--version timed out".into(),
            };
        }
    };
    let text = format!("{}.{}.{}", version.0, version.1, version.2);
    let minimum = minimum_version(kind);
    if version < minimum {
        return SetupState::Incompatible {
            version: text,
            minimum: format!("{}.{}.{}", minimum.0, minimum.1, minimum.2),
        };
    }
    let status = match kind {
        AgentKind::Claude => run(program, &["auth", "status", "--json"], env).await,
        AgentKind::Codex => run(program, &["login", "status"], env).await,
        // It has no login; the model's address is each launch's own.
        AgentKind::Pi => return SetupState::Ready { version: text },
    };
    let (succeeded, out) = match status {
        Ok(result) => result,
        Err(Outcome::NotFound) => return SetupState::Missing,
        Err(Outcome::TimedOut) => {
            return SetupState::Unusable {
                reason: "the login status timed out".into(),
            };
        }
    };
    match kind {
        AgentKind::Claude => claude_login(&out, text),
        AgentKind::Codex => codex_login(succeeded, &out, text),
        AgentKind::Pi => SetupState::Ready { version: text },
    }
}

/// Whether the CLI says it is signed in, whatever its version: [`probe`]
/// doesn't ask one that is too old. `None` when it can't tell.
pub async fn signed_in(kind: AgentKind, program: &Path, env: &[(String, String)]) -> Option<bool> {
    let (succeeded, out) = match kind {
        AgentKind::Claude => run(program, &["auth", "status", "--json"], env).await,
        AgentKind::Codex => run(program, &["login", "status"], env).await,
        AgentKind::Pi => return Some(true),
    }
    .ok()?;
    let state = match kind {
        AgentKind::Claude => claude_login(&out, String::new()),
        _ => codex_login(succeeded, &out, String::new()),
    };
    match state {
        SetupState::Ready { .. } | SetupState::ApiKey { .. } => Some(true),
        SetupState::SignedOut { .. } => Some(false),
        _ => None,
    }
}

/// `claude auth status --json`: only `loggedIn` and `authMethod` are read.
pub fn claude_login(out: &str, version: String) -> SetupState {
    let Ok(status) = serde_json::from_str::<serde_json::Value>(out) else {
        return SetupState::Unusable {
            reason: "the login status can't be read".into(),
        };
    };
    match (status["loggedIn"].as_bool(), status["authMethod"].as_str()) {
        (Some(false), _) => SetupState::SignedOut { version },
        (Some(true), Some("claude.ai")) => SetupState::Ready { version },
        (Some(true), Some(method)) if method.contains("api") || method.contains("key") => {
            SetupState::ApiKey { version }
        }
        (Some(true), _) => SetupState::Ready { version },
        _ => SetupState::Unusable {
            reason: "the login status can't be read".into(),
        },
    }
}

/// `codex login status`: "Logged in using ChatGPT", "Logged in using an API
/// key …", or "Not logged in" with a non-zero exit. An API key wins over any
/// mention of ChatGPT, so it is never shown as a subscription login (D13).
pub fn codex_login(succeeded: bool, out: &str, version: String) -> SetupState {
    let lower = out.to_lowercase();
    if lower.contains("not logged in") {
        SetupState::SignedOut { version }
    } else if succeeded && lower.contains("api key") {
        SetupState::ApiKey { version }
    } else if succeeded && lower.contains("chatgpt") {
        SetupState::Ready { version }
    } else {
        SetupState::Unusable {
            reason: "the login status can't be read".into(),
        }
    }
}

/// The first `major.minor.patch` in the text.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find_map(|word| {
            let mut parts = word.split('.').filter(|part| !part.is_empty());
            let major = parts.next()?.parse().ok()?;
            let minor = parts.next()?.parse().ok()?;
            let patch = parts.next()?.parse().ok()?;
            Some((major, minor, patch))
        })
}

enum Outcome {
    NotFound,
    TimedOut,
}

/// Run to completion; stdout and stderr together, so status text on either
/// is seen. The child is killed if it outlives the timeout.
async fn run(
    program: &Path,
    args: &[&str],
    env: &[(String, String)],
) -> Result<(bool, String), Outcome> {
    let mut command = Command::new(program);
    default_signals(command.as_std_mut());
    command
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)));
    disclaim(command.as_std_mut(), Environment::Cleared).map_err(|_| Outcome::NotFound)?;
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Outcome::NotFound)?;
    let output = tokio::time::timeout(PROBE_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| Outcome::TimedOut)?
        .map_err(|_| Outcome::NotFound)?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok((output.status.success(), text))
}
