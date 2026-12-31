//! A CLI login against a fake CLI: the browser hand-off, the relayed
//! callback, pasting a code, and ending.
#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use aitvaras_agents::login::{self, LoginCli, LoginCommand, LoginEvent, LoginPrompt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Prints a paste-code link, asks the "browser" to open a callback link,
/// then waits for a pasted code: `good` signs in, anything else fails.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
echo "If the browser didn't open, visit:"
echo "https://claude.invalid/oauth/authorize?paste"
"$BROWSER" "https://claude.invalid/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A${FAKE_PORT}%2Fcallback&state=st4te"
printf 'Paste code here if prompted > '
read code
[ "$code" = "good" ]
"#;

fn fake(dir: &Path, body: &str) -> std::path::PathBuf {
    let path = dir.join("fake-cli");
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn command(dir: &Path, program: std::path::PathBuf, env: Vec<(String, String)>) -> LoginCommand {
    let mut base = login::login_env(&[("PATH".into(), "/usr/bin:/bin".into())]);
    base.extend(env);
    LoginCommand {
        cli: LoginCli::ClaudeCode,
        program,
        args: vec![],
        env: base,
        scratch: dir.join("scratch"),
    }
}

async fn prompt_until(
    session: &mut login::LoginSession,
    ready: impl Fn(&LoginPrompt) -> bool,
) -> LoginPrompt {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match session.next().await {
                Some(LoginEvent::Prompt(p)) if ready(&p) => return p,
                Some(LoginEvent::Prompt(_)) => {}
                other => panic!("ended early: {other:?}"),
            }
        }
    })
    .await
    .unwrap()
}

async fn exit(session: &mut login::LoginSession) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(LoginEvent::Exited { success }) = session.next().await {
                return success;
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn browser_link_and_fallback_reach_the_prompt_and_a_pasted_code_signs_in() {
    let dir = tempfile::tempdir().unwrap();
    let program = fake(dir.path(), FAKE_CLAUDE);
    let cmd = command(
        dir.path(),
        program,
        vec![("FAKE_PORT".into(), "41234".into())],
    );
    let mut session = login::start(&cmd).unwrap();
    // CLI output and the browser hand-off can arrive in either order.
    let prompt = prompt_until(&mut session, |p| {
        p.callback.is_some() && p.fallback_link.is_some()
    })
    .await;
    assert_eq!(
        prompt.fallback_link.as_deref(),
        Some("https://claude.invalid/oauth/authorize?paste")
    );
    let callback = prompt.callback.unwrap();
    assert_eq!(
        (callback.port, callback.path.as_str()),
        (41234, "/callback")
    );
    assert_eq!(callback.state, "st4te");
    session.paste("good").await.unwrap();
    assert!(exit(&mut session).await);
    assert!(!cmd.scratch.exists(), "the hand-off folder is removed");
}

#[tokio::test]
async fn a_wrong_code_fails_and_bad_pastes_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let program = fake(dir.path(), FAKE_CLAUDE);
    let cmd = command(
        dir.path(),
        program,
        vec![("FAKE_PORT".into(), "41235".into())],
    );
    let mut session = login::start(&cmd).unwrap();
    prompt_until(&mut session, |p| p.callback.is_some()).await;
    assert!(session.paste("").await.is_err());
    assert!(session.paste("a\u{7}b").await.is_err());
    session.paste("bad").await.unwrap();
    assert!(!exit(&mut session).await);
}

#[tokio::test]
async fn cancel_ends_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let program = fake(
        dir.path(),
        "#!/bin/sh\necho https://x.invalid/device\nsleep 60\n",
    );
    let mut cmd = command(dir.path(), program, vec![]);
    cmd.cli = LoginCli::Codex;
    let mut session = login::start(&cmd).unwrap();
    let Some(LoginEvent::Prompt(p)) = session.next().await else {
        panic!("no prompt")
    };
    assert_eq!(p.link.as_deref(), Some("https://x.invalid/device"));
    session.cancel();
    assert!(!exit(&mut session).await);
}

#[tokio::test]
async fn a_relayed_callback_reaches_the_cli_port_with_its_query() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 2048];
        let n = stream.read(&mut buf).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 302 Found\r\nLocation: https://claude.invalid/ok\r\n\r\n")
            .await
            .unwrap();
        String::from_utf8_lossy(&buf[..n]).into_owned()
    });
    let reply = login::relay_callback(port, "/callback?code=c0de&state=st4te")
        .await
        .unwrap();
    assert_eq!(reply.status, 302);
    let request = server.await.unwrap();
    assert!(request.starts_with("GET /callback?code=c0de&state=st4te HTTP/1.1\r\n"));

    assert!(
        login::relay_callback(port, "http://elsewhere.invalid/")
            .await
            .is_err()
    );
    assert!(login::relay_callback(port, "/a b").await.is_err());
    assert!(
        login::relay_callback(port, "/x\r\nHost: evil")
            .await
            .is_err()
    );
}

/// A signal Aitvaras ignores works in the CLI and what it runs (#378).
#[tokio::test]
async fn an_ignored_signal_works_in_the_login() {
    aitvaras_sandbox::spawn::ignore_signals();
    let dir = tempfile::tempdir().unwrap();
    let ignored = aitvaras_sandbox::spawn::IGNORED_SCRIPT;
    let program = fake(dir.path(), &format!("#!/bin/sh\n[ -z \"$({ignored})\" ]\n"));
    let mut session = login::start(&command(dir.path(), program, vec![])).unwrap();
    assert!(exit(&mut session).await, "signals are still ignored");
}

/// Attack: the CLI, or what it starts, acts as Aitvaras, microphone included.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_login_has_none_of_aitvarass_grants() {
    use aitvaras_sandbox::spawn::{WAITING_SCRIPT, waiting_shares_our_grants};
    let dir = tempfile::tempdir().unwrap();
    let program = fake(dir.path(), &format!("#!/bin/sh\n{WAITING_SCRIPT}"));
    let at = program.clone();
    let look = std::thread::spawn(move || waiting_shares_our_grants(&at));
    let mut session = login::start(&command(dir.path(), program, vec![])).unwrap();
    assert!(exit(&mut session).await);
    assert!(!look.join().unwrap());
}
