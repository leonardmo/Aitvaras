//! Test-only: a stand-in for the speech engine. Its first argument says what
//! goes wrong. It "hears" how many samples it got.
#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::io::{Read, Write};
use std::time::Duration;

fn main() {
    let what = std::env::args().nth(1).unwrap_or_default();
    let forever = || std::thread::sleep(Duration::from_secs(20));
    match what.as_str() {
        "dies-loading" => std::process::abort(),
        "never-ready" => forever(),
        "not-ready" => println!("something else"),
        _ => println!("{}", aitvaras_dictation::engine::READY),
    }
    while hear(&what) {}
}

/// One piece; false when there is none any more.
fn hear(what: &str) -> bool {
    let forever = || std::thread::sleep(Duration::from_secs(20));
    let mut size = [0; 8];
    if std::io::stdin().read_exact(&mut size).is_err() {
        return false;
    }
    let mut sound = Vec::new();
    let size = u64::from_le_bytes(size);
    std::io::stdin().take(size).read_to_end(&mut sound).unwrap();
    assert_eq!(sound.len() as u64, size);
    let answer = |text: String| {
        let answer = aitvaras_dictation::engine::Answer {
            text,
            parts: Vec::new(),
        };
        println!("{}", serde_json::to_string(&answer).unwrap());
        std::io::stdout().flush().unwrap();
    };
    match what {
        "crashes" => std::process::abort(),
        "never-answers" => forever(),
        "garbage" => println!("\u{1}not json"),
        // As long as the file named after it isn't there.
        "waits" => {
            let gate = std::env::args().nth(2).unwrap();
            for _ in 0..2000 {
                if std::path::Path::new(&gate).exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            answer(format!("{} samples", sound.len() / 2));
        }
        "silence" => answer("  ".into()),
        _ => answer(format!("{} samples", sound.len() / 2)),
    }
    true
}
