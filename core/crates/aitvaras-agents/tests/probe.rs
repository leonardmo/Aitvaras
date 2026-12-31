//! First-time setup (#82) against fake CLI binaries.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use aitvaras_agents::AgentKind;
use aitvaras_agents::probe::{SetupState, codex_login, parse_version, probe};

/// A throwaway folder with a fake CLI; removed on drop.
struct Fake {
    dir: PathBuf,
}

impl Fake {
    fn new(name: &str, script: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("aitvaras-probe-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("cli");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).expect("script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        Self { dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.join("cli")
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn claude(name: &str, version: &str, status: &str) -> SetupState {
    let fake = Fake::new(
        name,
        &format!(
            "case \"$1\" in --version) echo '{version} (Claude Code)';; auth) echo '{status}';; esac"
        ),
    );
    probe(AgentKind::Claude, Some(&fake.path()), &[]).await
}

async fn codex(name: &str, version: &str, status: &str, exit: u8) -> SetupState {
    let fake = Fake::new(
        name,
        &format!(
            "case \"$1\" in --version) echo 'codex-cli {version}';; login) echo '{status}'; exit {exit};; esac"
        ),
    );
    probe(AgentKind::Codex, Some(&fake.path()), &[]).await
}

#[tokio::test]
async fn claude_states() {
    let ready = r#"{"loggedIn":true,"authMethod":"claude.ai","email":"person@example.org"}"#;
    assert_eq!(
        claude("c-ready", "2.1.350", ready).await,
        SetupState::Ready {
            version: "2.1.350".into()
        }
    );
    let out = r#"{"loggedIn":false,"authMethod":"none"}"#;
    assert_eq!(
        claude("c-out", "2.1.350", out).await,
        SetupState::SignedOut {
            version: "2.1.350".into()
        }
    );
    let key = r#"{"loggedIn":true,"authMethod":"api_key"}"#;
    assert_eq!(
        claude("c-key", "2.1.350", key).await,
        SetupState::ApiKey {
            version: "2.1.350".into()
        }
    );
    assert_eq!(
        claude("c-old", "2.0.9", ready).await,
        SetupState::Incompatible {
            version: "2.0.9".into(),
            minimum: "2.1.341".into()
        }
    );
    assert!(matches!(
        claude("c-garbage", "2.1.350", "not json").await,
        SetupState::Unusable { .. }
    ));
    assert!(matches!(
        claude("c-noversion", "unknown", ready).await,
        SetupState::Unusable { .. }
    ));
}

#[tokio::test]
async fn codex_states() {
    assert_eq!(
        codex("x-ready", "0.172.0", "Logged in using ChatGPT", 0).await,
        SetupState::Ready {
            version: "0.172.0".into()
        }
    );
    assert_eq!(
        codex("x-out", "0.172.0", "Not logged in", 1).await,
        SetupState::SignedOut {
            version: "0.172.0".into()
        }
    );
    assert_eq!(
        codex("x-key", "0.172.0", "Logged in using an API key - sk-***", 0).await,
        SetupState::ApiKey {
            version: "0.172.0".into()
        }
    );
    assert!(matches!(
        codex("x-old", "0.100.0", "Logged in using ChatGPT", 0).await,
        SetupState::Incompatible { .. }
    ));
    // A broken home: an error, not "signed out".
    assert!(matches!(
        codex("x-broken", "0.172.0", "Error loading configuration", 1).await,
        SetupState::Unusable { .. }
    ));
}

/// An API-key login is never shown as signed in (D13), even when the
/// status text mentions ChatGPT somewhere, for example in a tip.
#[test]
fn a_codex_api_key_login_mentioning_chatgpt_stays_an_api_key() {
    let version = || "0.172.0".to_owned();
    assert_eq!(
        codex_login(
            true,
            "Logged in using an API key - sk-***\nTip: sign in with ChatGPT to use your plan",
            version()
        ),
        SetupState::ApiKey { version: version() }
    );
    // Same text on stderr reaches here joined with stdout (`probe::run`).
    assert_eq!(
        codex_login(true, "\nLogged in using an API key - sk-***\n", version()),
        SetupState::ApiKey { version: version() }
    );
    assert_eq!(
        codex_login(false, "Not logged in\n", version()),
        SetupState::SignedOut { version: version() }
    );
}

#[tokio::test]
async fn missing_cli() {
    assert_eq!(
        probe(AgentKind::Claude, None, &[]).await,
        SetupState::Missing
    );
    assert_eq!(
        probe(AgentKind::Codex, Some(Path::new("/nonexistent/codex")), &[]).await,
        SetupState::Missing
    );
}

/// A CLI that hangs fails within the probe's timeout and is killed.
#[tokio::test(start_paused = true)]
async fn hanging_cli_times_out() {
    let fake = Fake::new("hang", "exec sleep 30");
    assert!(matches!(
        probe(AgentKind::Codex, Some(&fake.path()), &[]).await,
        SetupState::Unusable { .. }
    ));
}

#[test]
fn versions() {
    assert_eq!(parse_version("2.1.350 (Claude Code)"), Some((2, 1, 350)));
    assert_eq!(parse_version("codex-cli 0.172.0"), Some((0, 172, 0)));
    assert_eq!(
        parse_version("codex-cli 0.166.0-alpha.6"),
        Some((0, 166, 0))
    );
    assert_eq!(parse_version("version 7"), None);
}

/// A signal Aitvaras ignores works in the CLI and what it runs (#378).
#[tokio::test]
async fn an_ignored_signal_works_in_the_probe() {
    aitvaras_sandbox::spawn::ignore_signals();
    let ignored = aitvaras_sandbox::spawn::IGNORED_SCRIPT;
    // Answers only where no signal is ignored.
    let fake = Fake::new(
        "c-signals",
        &format!(
            r#"[ -z "$({ignored})" ] || exit 1
            case "$1" in --version) echo '2.1.350 (Claude Code)';;
            auth) echo '{{"loggedIn":true,"authMethod":"claude.ai"}}';; esac"#
        ),
    );
    let state = probe(AgentKind::Claude, Some(&fake.path()), &[]).await;
    assert!(matches!(state, SetupState::Ready { .. }), "{state:?}");
}

/// Attack: a CLI that is only asked for its version acts as Aitvaras.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_version_check_has_none_of_aitvarass_grants() {
    use aitvaras_sandbox::spawn::{WAITING_SCRIPT, waiting_shares_our_grants};
    let fake = Fake::new(
        "grants",
        &format!("{WAITING_SCRIPT}echo 'codex-cli 0.172.0'"),
    );
    let at = fake.path();
    let look = std::thread::spawn(move || waiting_shares_our_grants(&at));
    let version = aitvaras_agents::probe::version(&fake.path(), &[]).await;
    assert!(version.is_some());
    assert!(!look.join().expect("it ran"));
}
