//! macOS: what a command started ends with it (D31).

use std::time::{Duration, Instant};

use super::*;

const TOOLS: [&str; 2] = ["run_outside_sandbox", "run_with_hosts"];

/// Two programs in sessions of their own, one of Apple's and one that isn't.
/// Each writes its number into a file.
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
#[test]
fn a_program_that_stays() {
    if std::env::var_os("STAYS").is_some() {
        std::thread::sleep(Duration::from_secs(60));
    }
}

fn lives(pid: u32) -> bool {
    let args = ["-o", "stat=", "-p", &pid.to_string()];
    let state = std::process::Command::new("/bin/ps").args(args).output();
    let state = String::from_utf8(state.unwrap().stdout).unwrap();
    // One that was killed is listed for a moment longer, as exiting.
    !state.trim().is_empty() && !state.contains(['E', 'Z'])
}

async fn number(path: &std::path::Path) -> u32 {
    let start = Instant::now();
    loop {
        if let Ok(pid) = std::fs::read_to_string(path)
            .unwrap_or_default()
            .trim()
            .parse()
        {
            return pid;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{path:?}");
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
            let mut pids = Vec::new();
            for file in ["apple", "other"] {
                pids.push(number(&s.workdir.path().join(file)).await);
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
            // Without a wait where the caller was told that it is over.
            let start = Instant::now();
            while end == "gone" && pids.iter().any(|pid| lives(*pid)) {
                assert!(start.elapsed() < Duration::from_secs(5), "{what}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            for pid in pids {
                assert!(!lives(pid), "{what}");
            }
        }
    }
}
