//! What a command started ends with it (D31).

use std::time::{Duration, Instant};

use super::*;

const TOOLS: [&str; 2] = ["run_outside_sandbox", "run_with_hosts"];

/// The files of what [`leaves`] starts.
#[cfg(target_os = "macos")]
const FILES: [&str; 2] = ["apple", "other"];
#[cfg(target_os = "linux")]
const FILES: [&str; 2] = ["session", "bare"];

/// Two programs in sessions of their own, one without the command's
/// environment. Each keeps adding its number to a file: in the sandbox that is
/// another number than outside.
#[cfg(target_os = "linux")]
fn leaves() -> String {
    let own = |how: &str, file: &str| {
        let script = format!("while sleep 0.01; do echo $$ >>{file}; done");
        format!("( {how} setsid /bin/sh -c '{script}' >/dev/null 2>&1 & ); ")
    };
    format!(
        "{}{}while ! [ -s session ] || ! [ -s bare ]; do sleep 0.05; done; ",
        own("", "session"),
        own("env -i", "bare"),
    )
}

/// Two programs in sessions of their own, one of Apple's and one that isn't.
/// Each writes its number into a file.
#[cfg(target_os = "macos")]
fn leaves() -> String {
    let exe = std::env::current_exe().unwrap();
    let own = |file: &str, then: &str| {
        format!(
            "/usr/bin/perl -MPOSIX -e 'fork and exit; POSIX::setsid(); fork and exit; \
             open(my $f, \">\", \"{file}\"); print $f $$; close $f; {then}' >/dev/null 2>&1; "
        )
    };
    let other = format!(
        "exec \"{}\", \"--exact\", \"ends::a_program_that_stays\", \"--nocapture\"",
        exe.display()
    );
    format!(
        "export STAYS=1; {}{}while ! [ -s apple ] || ! [ -s other ]; do sleep 0.05; done; sleep 0.3; ",
        own("apple", "sleep 60"),
        own("other", &other)
    )
}

/// Not a test: a program that isn't Apple's.
#[cfg(target_os = "macos")]
#[test]
fn a_program_that_stays() {
    if std::env::var_os("STAYS").is_some() {
        std::thread::sleep(Duration::from_secs(60));
    }
}

#[cfg(target_os = "linux")]
fn lives(file: &std::path::Path) -> bool {
    let size = || std::fs::metadata(file).unwrap().len();
    let before = size();
    std::thread::sleep(Duration::from_millis(150));
    size() != before
}

#[cfg(target_os = "macos")]
fn lives(file: &std::path::Path) -> bool {
    let pid = std::fs::read_to_string(file).unwrap();
    let args = ["-o", "stat=", "-p", pid.trim()];
    let state = std::process::Command::new("/bin/ps").args(args).output();
    let state = String::from_utf8(state.unwrap().stdout).unwrap();
    // One that was killed is listed for a moment longer, as exiting.
    !state.trim().is_empty() && !state.contains(['E', 'Z'])
}

async fn runs(file: &std::path::Path) {
    let start = Instant::now();
    while std::fs::read(file).unwrap_or_default().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(10), "{file:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Attack: a detached program outlives its command, on every way that ends.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_outlives_a_command() {
    for tool in TOOLS {
        for end in ["done", "limit", "stop", "quit", "gone"] {
            let s = setup().await;
            let agent = s.connect_commands(Mode::Auto, None, |_| {}).await;
            let then = if end == "done" {
                "echo said"
            } else {
                "sleep 60"
            };
            let input = json!({
                "command": leaves() + then,
                "hosts": ["files.example.invalid"],
                "reason": "the tests",
                "timeout_seconds": if end == "limit" { 4 } else { 60 },
            });
            let pending = spawn_call(&agent.client, tool, input);
            let card = s.pending_card().await;
            (s.engine.approve(card.id, ApprovalScope::Once).await).unwrap();
            let files = FILES.map(|file| s.workdir.path().join(file));
            for file in &files {
                runs(file).await;
            }
            let what = format!("{tool}, {end}");
            let registration = agent.registration.as_ref().unwrap();
            match end {
                "done" => {
                    let said = text(&pending.await.unwrap());
                    assert!(said.contains("said"), "{what}: {said}");
                }
                "limit" => {
                    let said = text(&pending.await.unwrap());
                    assert!(said.contains("was stopped"), "{what}: {said}");
                }
                "stop" => {
                    registration.stop_calls();
                    let _ = pending.await;
                }
                // The app is gone right after.
                "quit" => registration.end().await,
                _ => drop(agent),
            }
            // Without a wait where the caller was told that it is over. A
            // stopped call answers while its processes are being ended.
            let start = Instant::now();
            while ["stop", "gone"].contains(&end) && files.iter().any(|file| lives(file)) {
                assert!(start.elapsed() < Duration::from_secs(5), "{what}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            for file in &files {
                assert!(!lives(file), "{what}");
            }
        }
    }
}
