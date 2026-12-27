//! `aitvaras-replay <fixture.jsonl> [--exit-after N] [--exit-code C] [--garbage]`
//!
//! Plays the CLI's side of a fixture as a real child process: writes each
//! `recv` line, and before that reads and checks each `send` line from stdin.
//! A frame that doesn't match exits with code 3 and the diff on stderr.
//! `--exit-after N` exits with `--exit-code` (default 1) after N lines, to
//! simulate a crash; `--garbage` writes a non-JSON line first. After the last
//! line it waits for stdin to close, at most 10 seconds, so it never outlives
//! a test.

use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use aitvaras_testkit::fixture::{Entry, Fixture, is_aside, matches};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        let _ = writeln!(
            std::io::stderr(),
            "usage: aitvaras-replay <fixture.jsonl> [--exit-after N] [--exit-code C] [--garbage]"
        );
        return ExitCode::from(2);
    };
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .and_then(|v| v.parse::<u32>().ok())
    };
    let exit_after = flag("--exit-after");
    let exit_code = flag("--exit-code").unwrap_or(1);
    let fixture = match Fixture::load(std::path::Path::new(path)) {
        Ok(fixture) => fixture,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{error}");
            return ExitCode::from(2);
        }
    };
    // stdin on its own thread, so the final wait can time out.
    let (lines_tx, lines) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if lines_tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut stdout = std::io::stdout().lock();
    if args.iter().any(|a| a == "--garbage") {
        let _ = writeln!(stdout, "this is not json");
        let _ = stdout.flush();
    }
    let mut written = 0;
    for entry in &fixture.entries {
        match entry {
            Entry::Recv(frame) => {
                if exit_after == Some(written) {
                    return ExitCode::from(u8::try_from(exit_code).unwrap_or(1));
                }
                if writeln!(stdout, "{frame}")
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    return ExitCode::SUCCESS;
                }
                written += 1;
            }
            Entry::Send(expected) => {
                let actual = loop {
                    let Ok(line) = lines.recv() else {
                        return ExitCode::SUCCESS;
                    };
                    let actual = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
                    if !is_aside(&actual, Some(expected)) {
                        break actual;
                    }
                };
                if let Err(diff) = matches(expected, &actual) {
                    let _ = writeln!(std::io::stderr(), "unexpected frame: {diff}");
                    return ExitCode::from(3);
                }
            }
        }
    }
    let _ = lines.recv_timeout(Duration::from_secs(10));
    ExitCode::SUCCESS
}
