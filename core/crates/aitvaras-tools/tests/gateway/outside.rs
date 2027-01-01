//! What comes back from a command outside the sandbox (D31).

use super::*;

/// The answer to `command` once the user approved it, and whether it failed.
async fn run(command: &str, timeout: u64) -> (String, bool) {
    use_sandbox_helper();
    let s = setup().await;
    let agent = s.connect(Mode::Auto).await;
    let input = json!({ "command": command, "reason": "a test", "timeout_seconds": timeout });
    let pending = spawn_call(&agent.client, "run_outside_sandbox", input);
    let card = s.pending_card().await;
    (s.engine.approve(card.id, ApprovalScope::Once).await).unwrap();
    let result = pending.await.unwrap();
    (text(&result), result.is_error == Some(true))
}

#[tokio::test(flavor = "multi_thread")]
async fn output_and_exit_codes_come_back() {
    let (said, failed) = run("echo \"in $PWD\"; echo err >&2", 60).await;
    assert!(!failed && said.contains("exit code 0"), "{said}");
    assert!(said.contains("in /") && said.contains("err"), "{said}");
    let (said, failed) = run("exit 3", 60).await;
    assert!(failed && said.contains("exit code 3"), "{said}");
}

/// `adb`'s key can't be read in the sandbox, so work on a phone goes here:
/// in the user's home, and not with the key folder of a project's cache.
#[tokio::test(flavor = "multi_thread")]
async fn phone_work_uses_the_users_own_adb_folder() {
    let (said, failed) = run("echo \"at $HOME [$ANDROID_USER_HOME]\"", 60).await;
    let home = std::env::var("HOME").unwrap();
    assert!(!failed && said.contains(&format!("at {home} []")), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hung_command_is_stopped() {
    let (said, failed) = run("sleep 30", 1).await;
    assert!(failed && said.contains("was stopped"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn huge_output_is_cut() {
    let (said, failed) = run("head -c 100000 /dev/zero | tr '\\0' a", 60).await;
    assert!(!failed && said.contains("more bytes not shown"), "{said}");
    assert!(said.len() < 80_000, "{}", said.len());
}
