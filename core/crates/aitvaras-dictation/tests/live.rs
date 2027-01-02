//! The real engine with the real model on this device. By hand only
//! (docs/TESTING.md, "Dictation with the real model"):
//!
//! ```sh
//! AITVARAS_LIVE_DICTATE=<program> AITVARAS_LIVE_MODEL=<model file> \
//! AITVARAS_LIVE_SOUND=<raw 16 kHz mono 16-bit files, with ":" between> \
//!   cargo test -p aitvaras-dictation --test live -- --ignored --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aitvaras_dictation::engine::Engine;
use aitvaras_dictation::{BYTES_PER_SECOND, model};
use aitvaras_models::installed::Sha256Hex;

#[tokio::test]
#[ignore = "needs the engine, the model and recordings"]
async fn the_real_engine_understands() {
    let path = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
    let file = path("AITVARAS_LIVE_MODEL");
    let engine = Engine {
        program: path("AITVARAS_LIVE_DICTATE"),
        args: vec![],
        private: vec![std::env::home_dir().unwrap()],
        loading: Duration::from_secs(60),
    };
    let at = Instant::now();
    assert_eq!(
        Sha256Hex::of_file(&file).unwrap(),
        model::shipped().unwrap().sha256
    );
    println!("model checked in {:.1?}", at.elapsed());
    for sound in path("AITVARAS_LIVE_SOUND").to_str().unwrap().split(':') {
        let sound = Path::new(sound);
        let at = Instant::now();
        let loaded = engine.load(&file).await.unwrap();
        let ready = at.elapsed();
        let at = Instant::now();
        let text = loaded
            .transcribe(sound, Duration::from_secs(300))
            .await
            .unwrap()
            .text;
        let seconds = std::fs::metadata(sound).unwrap().len() / BYTES_PER_SECOND;
        println!(
            "{}: {seconds} s of sound, ready after {ready:.1?}, text after {:.1?}\n{text}\n",
            sound.file_name().unwrap().to_string_lossy(),
            at.elapsed()
        );
    }
}

/// Writes what the engine heard, as it is and with the terms of a chat, for
/// each case in `AITVARAS_LIVE_TERMS`: a JSON list of
/// `{"sound": file, "chat": text, "own": [terms]}`. Prints a JSON list.
#[tokio::test]
#[ignore = "needs the engine, the model and recordings"]
async fn terms_are_written_as_they_are() {
    use aitvaras_dictation::terms::{self, Kind, Term};

    #[derive(serde::Deserialize)]
    struct Case {
        sound: PathBuf,
        chat: String,
        own: Vec<String>,
    }
    let path = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
    let engine = Engine {
        program: path("AITVARAS_LIVE_DICTATE"),
        args: vec![],
        private: vec![],
        loading: Duration::from_secs(60),
    };
    let cases = std::fs::read(path("AITVARAS_LIVE_TERMS")).unwrap();
    let cases: Vec<Case> = serde_json::from_slice(&cases).unwrap();
    let mut results = Vec::new();
    for case in cases {
        let loaded = engine.load(&path("AITVARAS_LIVE_MODEL")).await.unwrap();
        let limit = Duration::from_secs(60);
        let heard = loaded.transcribe(&case.sound, limit).await.unwrap();
        let mut all: Vec<Term> = case
            .own
            .into_iter()
            .map(|text| Term::new(text, Kind::Own))
            .collect();
        all.extend(terms::of_texts([case.chat.as_str()]));
        let written = terms::write(&heard, &all);
        let changes: Vec<&str> = written
            .changes
            .iter()
            .map(|one| one.heard.as_str())
            .collect();
        results.push(serde_json::json!({
            "heard": heard.text, "parts": heard.parts.len(), "written": written.text, "changes": changes,
            "terms": all.iter().map(|term| term.text.as_str()).collect::<Vec<_>>(),
        }));
    }
    println!("RESULT {}", serde_json::to_string(&results).unwrap());
}
