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
            .unwrap();
        let seconds = std::fs::metadata(sound).unwrap().len() / BYTES_PER_SECOND;
        println!(
            "{}: {seconds} s of sound, ready after {ready:.1?}, text after {:.1?}\n{text}\n",
            sound.file_name().unwrap().to_string_lossy(),
            at.elapsed()
        );
    }
}
