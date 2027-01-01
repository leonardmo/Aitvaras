//! Recordings to text, with a stand-in for the engine and a fake download
//! server: no model, no microphone.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_dictation::engine::{Engine, EngineError};
use aitvaras_dictation::terms::{Change, Kind, NoTerms, Term, Terms};
use aitvaras_dictation::*;
use aitvaras_models::installed::{Downloader, ModelFile, Sha256Hex, System};
use aitvaras_testkit::file_server::FakeFileServer;
use uuid::Uuid;

const MODEL: &[u8] = b"a very small model";
const GB: u64 = 1_000_000_000;

#[derive(Debug)]
struct Room {
    disk: u64,
    memory: u64,
}

impl System for Room {
    fn free_disk(&self, _folder: &Path) -> std::io::Result<u64> {
        Ok(self.disk)
    }
    fn memory(&self) -> Option<u64> {
        Some(self.memory)
    }
}

fn as_heard(text: &str, send: bool) -> Stage {
    Stage::Text {
        text: text.to_owned(),
        changes: vec![],
        send,
    }
}

/// Knows one term in the chat "chat", and goes wrong in others.
#[derive(Debug)]
struct OneTerm;

impl Terms for OneTerm {
    fn terms(&self, place: &str) -> Vec<Term> {
        match place {
            "chat" => vec![Term::new("samPles", Kind::Specific)],
            "panics" => panic!("no terms"),
            "hangs" => {
                std::thread::sleep(Duration::from_secs(5));
                vec![Term::new("samPles", Kind::Specific)]
            }
            _ => vec![],
        }
    }
}

struct Device {
    dir: tempfile::TempDir,
    server: FakeFileServer,
    room: (u64, u64),
}

impl Device {
    async fn new() -> Self {
        Device {
            dir: tempfile::tempdir().unwrap(),
            server: FakeFileServer::start(MODEL).await,
            room: (100 * GB, 16 * GB),
        }
    }

    fn model() -> ModelFile {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("model");
        std::fs::write(&file, MODEL).unwrap();
        ModelFile {
            size: MODEL.len() as u64,
            sha256: Sha256Hex::of_file(&file).unwrap(),
            ..model::shipped().unwrap()
        }
    }

    /// The app starts, with an engine that does `what`.
    fn open(&self, what: &[&str]) -> Arc<Dictation> {
        self.open_with(what, Arc::new(NoTerms))
    }

    fn open_with(&self, what: &[&str], terms: Arc<dyn Terms>) -> Arc<Dictation> {
        let model = Self::model();
        Dictation::new(Setup {
            folder: self.dir.path().join("dictation"),
            model,
            engine: Engine {
                program: env!("CARGO_BIN_EXE_aitvaras-dictate-fake").into(),
                args: what.iter().map(|&arg| arg.to_owned()).collect(),
                private: vec![],
                loading: Duration::from_secs(if what == ["never-ready"] { 1 } else { 20 }),
            },
            downloader: Downloader::from_test_server(self.server.address()),
            system: Arc::new(Room {
                disk: self.room.0,
                memory: self.room.1,
            }),
            terms,
        })
    }

    async fn ready(&self, what: &[&str]) -> Arc<Dictation> {
        let dictation = self.open(what);
        dictation.download_model().await.unwrap();
        state(&dictation, |state| state.model == ModelState::Ready).await;
        dictation
    }

    fn files(&self) -> usize {
        std::fs::read_dir(self.dir.path().join("dictation/recordings"))
            .map_or(0, |entries| entries.count())
    }
}

async fn state(dictation: &Dictation, wanted: impl Fn(&State) -> bool) -> State {
    let waiting = async {
        let (mut own, mut model) = dictation.watch();
        loop {
            own.mark_unchanged();
            model.mark_unchanged();
            let state = dictation.state().await.unwrap();
            if wanted(&state) {
                return state;
            }
            tokio::select! {
                _ = own.changed() => {}
                _ = model.changed() => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), waiting)
        .await
        .expect("the state never came")
}

async fn over(dictation: &Dictation, id: Uuid) -> Stage {
    let at = |state: &State| {
        state
            .recordings
            .iter()
            .find(|one| one.id == id)
            .unwrap()
            .stage
            .clone()
    };
    let done = |state: &State| !matches!(at(state), Stage::Recording | Stage::Transcribing { .. });
    at(&state(dictation, done).await)
}

fn second() -> Vec<u8> {
    vec![7; usize::try_from(BYTES_PER_SECOND).unwrap()]
}

async fn said(dictation: &Arc<Dictation>, send: bool) -> Uuid {
    let id = dictation.begin("chat".into()).await.unwrap();
    for _ in 0..2 {
        assert!(dictation.append(id, &second()).unwrap());
    }
    dictation.finish(id, send).unwrap();
    id
}

#[tokio::test]
async fn both_endings_give_the_text_and_the_sound_goes() {
    let device = Device::new().await;
    let dictation = device.ready(&[]).await;
    for send in [false, true] {
        let id = said(&dictation, send).await;
        assert_eq!(over(&dictation, id).await, as_heard("32000 samples", send));
        // Until the app has it.
        assert_eq!(device.files(), 2);
        dictation.discard(id).unwrap();
        assert_eq!(device.files(), 0);
    }
    assert!(dictation.state().await.unwrap().recordings.is_empty());
}

#[tokio::test]
async fn it_needs_the_model_first() {
    let device = Device::new().await;
    let dictation = device.open(&[]);
    assert_eq!(dictation.state().await.unwrap().model, ModelState::Missing);
    let refused = dictation.begin("chat".into()).await;
    assert_eq!(refused, Err(DictationError::NoModel));
    assert_eq!(device.files(), 0);
}

#[tokio::test]
async fn no_room_and_too_little_memory_are_said_before_the_download() {
    for room in [(GB, 16 * GB), (100 * GB, 2 * GB)] {
        let mut device = Device::new().await;
        device.room = room;
        let dictation = device.open(&[]);
        let refused = dictation.download_model().await;
        assert!(
            matches!(refused, Err(DictationError::Model(_))),
            "{refused:?}"
        );
    }
}

/// The model's file without its record, as after a restore: nothing is
/// downloaded again, and whoever watches hears that it is there.
#[tokio::test]
async fn a_model_that_is_there_already_is_told() {
    let device = Device::new().await;
    let dictation = device.ready(&[]).await;
    for entry in std::fs::read_dir(device.dir.path().join("dictation/model")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|kind| kind == "json") {
            std::fs::remove_file(path).unwrap();
        }
    }
    assert_eq!(dictation.state().await.unwrap().model, ModelState::Missing);
    let (_, mut model) = dictation.watch();
    model.mark_unchanged();
    dictation.download_model().await.unwrap();
    assert!(model.has_changed().unwrap());
    assert_eq!(dictation.state().await.unwrap().model, ModelState::Ready);
}

#[tokio::test]
async fn a_changed_model_is_never_loaded() {
    let device = Device::new().await;
    let dictation = device.ready(&[]).await;
    let folder = device.dir.path().join("dictation/model");
    let file = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|kind| kind == "gguf"))
        .unwrap();
    std::fs::write(file, b"a very SMALL model").unwrap();
    let id = said(&dictation, false).await;
    assert_eq!(over(&dictation, id).await, Stage::Failed(Problem::NoModel));
    assert_eq!(device.files(), 2);
    // It goes, so the user can download a good one and try again.
    assert_eq!(dictation.state().await.unwrap().model, ModelState::Missing);
    dictation.download_model().await.unwrap();
    state(&dictation, |state| state.model == ModelState::Ready).await;
    dictation.retry(id).unwrap();
    assert!(matches!(over(&dictation, id).await, Stage::Text { .. }));
}

#[tokio::test]
async fn whatever_the_engine_does_the_recording_stays() {
    for (what, problem) in [
        ("dies-loading", Problem::Failed),
        ("not-ready", Problem::Failed),
        ("never-ready", Problem::Slow),
        ("crashes", Problem::Failed),
        ("garbage", Problem::Failed),
    ] {
        let device = Device::new().await;
        let dictation = device.ready(&[what]).await;
        let id = said(&dictation, true).await;
        assert_eq!(over(&dictation, id).await, Stage::Failed(problem), "{what}");
        assert_eq!(device.files(), 2, "{what}");
        // The next start finds it, and another try works. It isn't sent.
        drop(dictation);
        let dictation = device.open(&[]);
        assert_eq!(over(&dictation, id).await, Stage::Failed(Problem::Closed));
        dictation.retry(id).unwrap();
        let there = as_heard("32000 samples", false);
        assert_eq!(over(&dictation, id).await, there);
    }
}

#[tokio::test]
async fn silence_and_a_click_by_mistake_give_no_text() {
    let device = Device::new().await;
    let dictation = device.ready(&["silence"]).await;
    let nothing = as_heard("", true);
    let id = said(&dictation, true).await;
    assert_eq!(over(&dictation, id).await, nothing);
    let id = dictation.begin("chat".into()).await.unwrap();
    dictation.append(id, &[0; 100]).unwrap();
    dictation.finish(id, true).unwrap();
    assert_eq!(over(&dictation, id).await, nothing);
}

#[tokio::test]
async fn an_interrupted_recording_waits_for_the_user() {
    let device = Device::new().await;
    let dictation = device.ready(&[]).await;
    let id = dictation.begin("chat".into()).await.unwrap();
    dictation.append(id, &second()).unwrap();
    dictation.interrupt(id).unwrap();
    assert_eq!(
        over(&dictation, id).await,
        Stage::Failed(Problem::Interrupted)
    );
    // Its sound is over, and it can't end a second time.
    assert_eq!(dictation.append(id, &second()), Err(DictationError::Gone));
    assert_eq!(dictation.finish(id, true), Err(DictationError::Gone));
    dictation.retry(id).unwrap();
    assert!(matches!(
        over(&dictation, id).await,
        Stage::Text { send: false, .. }
    ));

    // Before a word was said there is nothing to keep.
    let id = dictation.begin("chat".into()).await.unwrap();
    dictation.interrupt(id).unwrap();
    let left = dictation.state().await.unwrap().recordings;
    assert!(left.iter().all(|one| one.id != id));
}

#[tokio::test]
async fn one_records_while_another_becomes_text() {
    let device = Device::new().await;
    let gate = device.dir.path().join("gate");
    let dictation = device.ready(&["waits", gate.to_str().unwrap()]).await;
    let first = said(&dictation, false).await;
    let second = dictation.begin("other".into()).await.unwrap();
    assert_eq!(
        dictation.begin("third".into()).await,
        Err(DictationError::Busy)
    );
    dictation.append(second, &self::second()).unwrap();
    dictation.finish(second, false).unwrap();
    std::fs::write(gate, "").unwrap();
    for (id, samples) in [(first, 32_000), (second, 16_000)] {
        let text = format!("{samples} samples");
        assert_eq!(over(&dictation, id).await, as_heard(&text, false));
    }
    let places = dictation.state().await.unwrap().recordings;
    let places: Vec<_> = places.iter().map(|one| one.place.as_str()).collect();
    assert_eq!(places, ["chat", "other"]);
}

#[tokio::test]
async fn a_discarded_recording_leaves_nothing_and_frees_the_engine() {
    let device = Device::new().await;
    let gate = device.dir.path().join("gate");
    let dictation = device.ready(&["waits", gate.to_str().unwrap()]).await;
    let id = said(&dictation, true).await;
    dictation.discard(id).unwrap();
    assert_eq!(device.files(), 0);
    std::fs::write(gate, "").unwrap();
    let id = said(&dictation, false).await;
    assert!(matches!(over(&dictation, id).await, Stage::Text { .. }));
}

#[tokio::test]
async fn the_longest_recording_ends_and_keeps_what_fits() {
    let device = Device::new().await;
    let dictation = device.ready(&[]).await;
    let id = dictation.begin("chat".into()).await.unwrap();
    let minute = vec![1; usize::try_from(BYTES_PER_SECOND * 60).unwrap()];
    let mut minutes = 1;
    while dictation.append(id, &minute).unwrap() {
        minutes += 1;
    }
    assert_eq!(minutes, MAX_SECONDS / 60);
    assert!(!dictation.append(id, &minute).unwrap());
    dictation.finish(id, false).unwrap();
    // It heard all of it, in pieces.
    let Stage::Text {
        text, send: false, ..
    } = over(&dictation, id).await
    else {
        panic!("no text");
    };
    let heard: Vec<u64> = text
        .split(" samples")
        .filter_map(|piece| piece.trim().parse().ok())
        .collect();
    assert_eq!(
        heard.iter().sum::<u64>(),
        MAX_SECONDS * u64::from(SAMPLE_RATE)
    );
    assert!(heard.len() > 60);
}

#[tokio::test]
async fn a_removed_model_is_gone() {
    let device = Device::new().await;
    let dictation = device.ready(&[]).await;
    dictation.remove_model().await.unwrap();
    assert_eq!(dictation.state().await.unwrap().model, ModelState::Missing);
    let left = std::fs::read_dir(device.dir.path().join("dictation/model")).unwrap();
    assert_eq!(left.count(), 0);
}

#[tokio::test]
async fn an_engine_that_never_answers_is_given_up() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sound");
    std::fs::write(&file, [0; 32]).unwrap();
    let engine = Engine {
        program: env!("CARGO_BIN_EXE_aitvaras-dictate-fake").into(),
        args: vec!["never-answers".to_owned()],
        private: vec![],
        loading: Duration::from_secs(20),
    };
    let loaded = engine.load(&file).await.unwrap();
    let answer = loaded.transcribe(&file, Duration::from_millis(200)).await;
    assert_eq!(answer.unwrap_err(), EngineError::Slow);
}

/// A script in the engine's place tries what a broken into engine would.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_engine_reaches_nothing_but_its_model() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for folder in ["engine", "model", "private"] {
        std::fs::create_dir(root.join(folder)).unwrap();
    }
    std::fs::write(root.join("private/secret"), "secret").unwrap();
    std::fs::write(root.join("model/model"), "model").unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let program = root.join("engine/engine");
    let script = format!(
        r#"#!/bin/sh
t=""
[ "$(cat "$1")" = model ] && t="$t model"
[ -n "$(cat '{root}/private/secret' 2>/dev/null)" ] && t="$t private"
(echo x > '{root}/model/new') 2>/dev/null && t="$t write"
/usr/bin/nc -z -w 1 127.0.0.1 {port} 2>/dev/null && t="$t network"
[ -n "$HOME$USER" ] && t="$t environment"
echo ready
head -c 40 > /dev/null
echo "{{\"text\":\"$t\"}}"
"#,
        root = root.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sound = root.join("private/sound");
    std::fs::write(&sound, [0; 32]).unwrap();
    let engine = Engine {
        program,
        args: vec![],
        private: vec![root.join("private")],
        loading: Duration::from_secs(20),
    };
    let loaded = engine.load(&root.join("model/model")).await.unwrap();
    // Attack: it acts as Aitvaras, whose microphone it could then use.
    let name = engine.program.display().to_string();
    let found = std::process::Command::new("/usr/bin/pgrep")
        .args(["-f", &name])
        .output()
        .unwrap();
    let found = String::from_utf8(found.stdout).unwrap();
    let pids: Vec<u32> = found.lines().map(|pid| pid.parse().unwrap()).collect();
    assert!(!pids.is_empty());
    for pid in pids {
        assert!(!aitvaras_sandbox::spawn::shares_our_grants(pid));
    }
    let reached = loaded
        .transcribe(&sound, Duration::from_secs(20))
        .await
        .unwrap();
    assert_eq!(reached.text, "model");
}

#[tokio::test]
async fn terms_are_written_and_whatever_goes_wrong_the_text_is_there() {
    let device = Device::new().await;
    device.ready(&[]).await;
    let dictation = device.open_with(&[], Arc::new(OneTerm));
    let text = async |place: &str| {
        let id = dictation.begin(place.into()).await.unwrap();
        dictation.append(id, &second()).unwrap();
        dictation.finish(id, false).unwrap();
        over(&dictation, id).await
    };
    let changed = Stage::Text {
        text: "16000 samPles".into(),
        changes: vec![Change {
            start: 6,
            length: 7,
            heard: "samples".into(),
        }],
        send: false,
    };
    assert_eq!(text("chat").await, changed);
    for place in ["other", "panics", "hangs"] {
        assert_eq!(
            text(place).await,
            as_heard("16000 samples", false),
            "{place}"
        );
    }
}
