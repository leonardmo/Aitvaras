use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aitvaras_models::installed::engine::EngineState;
use aitvaras_models::installed::{
    DownloadError, Downloader, Engine, EngineError, EngineRelease, Lease, LibraryError, ModelFile,
};
use aitvaras_testkit::file_server::{Answer, FakeFileServer};
use tokio::sync::watch;

use super::{GB, Room, ended, hash, library, model, state};

const STUB: &str = env!("CARGO_BIN_EXE_aitvaras-models-fake-engine");
const LONG: Duration = Duration::from_secs(60);

/// A release whose `llama-server` is the stub.
fn archive(version: &str) -> Vec<u8> {
    archive_with(version, 0)
}

/// With a further file of so many bytes, so that unpacking takes a while.
fn archive_with(version: &str, filler: usize) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    let mut tar = tar::Builder::new(gz);
    let stub = std::fs::read(STUB).unwrap();
    let mut header = tar::Header::new_gnu();
    header.set_size(stub.len() as u64);
    header.set_mode(0o755);
    let name = format!("llama-{version}/llama-server");
    tar.append_data(&mut header, name, stub.as_slice()).unwrap();
    header.set_size(filler as u64);
    let name = format!("llama-{version}/filler");
    tar.append_data(&mut header, name, vec![7u8; filler].as_slice())
        .unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}

fn release(version: &str, archive: &[u8]) -> EngineRelease {
    let (size, hash) = (archive.len(), hash(archive));
    let file = format!(
        r#"{{"name": "llama-{version}.tar.gz", "size": {size}, "sha256": "{}"}}"#,
        hash.as_str()
    );
    EngineRelease::parse(&format!(
        r#"{{"version": "{version}", "repository": "example/engine", "files": {{
            "macos-aarch64": {file}, "linux-x86_64": {file}, "linux-aarch64": {file}}}}}"#
    ))
    .unwrap()
}

struct Setup {
    dir: tempfile::TempDir,
    server: FakeFileServer,
    engine: Arc<Engine>,
}

impl Setup {
    async fn new() -> Self {
        Self::with(LONG, LONG, 32 * GB).await
    }

    async fn with(loading: Duration, idle: Duration, memory: u64) -> Self {
        Self::of(archive("b1"), loading, idle, memory).await
    }

    async fn of(archive: Vec<u8>, loading: Duration, idle: Duration, memory: u64) -> Self {
        #[cfg(target_os = "linux")]
        aitvaras_sandbox::set_test_helper(Path::new(env!(
            "CARGO_BIN_EXE_aitvaras-models-sandbox-helper"
        )));
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("user")).unwrap();
        std::fs::write(dir.path().join("user/secret"), "secret").unwrap();
        let release = release("b1", &archive);
        let server = FakeFileServer::start(archive).await;
        let engine = make(dir.path(), &server, release, memory).with_limits(loading, idle);
        Self {
            dir,
            server,
            engine,
        }
    }

    async fn install(&self) -> Result<(), EngineError> {
        install(&self.engine).await
    }

    /// A model the stub reads its behavior from ([`STUB`]'s docs).
    async fn model(&self, id: &str, does: &str) -> ModelFile {
        let file = format!("GGUF {does} {id}");
        let model = model(id, file.as_bytes());
        let before = self.server.requests().len();
        self.server.serve(file);
        self.engine.library().download(model.clone()).await.unwrap();
        while self.engine.library().ready(id).await.unwrap().is_none() {
            assert!(self.server.requests().len() <= before + 1);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        model
    }

    /// Whether the engine runs with this model, seen from outside.
    fn runs(&self, id: &str) -> bool {
        let shown = std::process::Command::new("/bin/ps")
            .args(["-A", "-ww", "-o", "command="])
            .output()
            .unwrap();
        let folder = self.dir.path().join("engine/run");
        let (folder, alias) = (folder.display().to_string(), format!("--alias {id} "));
        String::from_utf8_lossy(&shown.stdout)
            .lines()
            .any(|line| line.contains(&folder) && line.contains(&alias))
    }

    async fn gone(&self, id: &str) {
        for _ in 0..200 {
            if !self.runs(id) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the engine still runs");
    }

    fn archive(&self) -> PathBuf {
        self.dir.path().join("engine/archives/llama-b1.tar.gz")
    }
}

fn make(dir: &Path, server: &FakeFileServer, release: EngineRelease, memory: u64) -> Arc<Engine> {
    let room = Room::new(100 * GB, memory);
    let downloader = Downloader::from_test_server(server.address());
    Engine::new(
        dir.join("engine"),
        // As in the apps: the models and the engine are inside.
        vec![dir.to_owned()],
        Some(release),
        downloader,
        room.clone(),
        library(dir, server, room),
    )
}

async fn install(engine: &Engine) -> Result<(), EngineError> {
    let (_stop, stopping) = watch::channel(false);
    engine.install(&watch::channel(0).0, stopping).await
}

async fn ask(lease: &Lease, path: &str, key: Option<&str>) -> reqwest::Result<(u16, String)> {
    let client = reqwest::Client::builder().no_proxy().build()?;
    let mut request = client.get(format!("http://{}{path}", lease.address));
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let answer = request.send().await?;
    Ok((answer.status().as_u16(), answer.text().await?))
}

async fn said(lease: &Lease, path: &str) -> String {
    ask(lease, path, Some(&lease.key)).await.unwrap().1
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_installed_started_used_again_and_stopped() {
    let setup = Setup::new().await;
    let engine = &setup.engine;
    assert_eq!(engine.state().await.unwrap(), EngineState::NotInstalled);
    setup.model("small", "good").await;
    let early = engine.lease("small").await;
    assert!(matches!(early, Err(EngineError::NotInstalled)), "{early:?}");

    setup.server.serve(archive("b1"));
    setup.install().await.unwrap();
    assert_eq!(engine.state().await.unwrap(), EngineState::Installed);
    let asked = setup.server.requests().pop().unwrap();
    assert!(asked.starts_with("get /example/engine/releases/download/b1/llama-b1.tar.gz"));

    let lease = engine.lease("small").await.unwrap();
    assert!(lease.address.ip().is_loopback());
    let pid = said(&lease, "/pid").await;
    drop(lease);
    let again = engine.lease("small").await.unwrap();
    assert_eq!(said(&again, "/pid").await, pid);
    drop(again);
    assert!(setup.runs("small"));
    engine.stop().await;
    setup.gone("small").await;

    let missing = engine.lease("other").await;
    assert!(matches!(missing, Err(EngineError::NoModel)));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_answers_only_with_the_key_of_this_start() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("small", "good").await;
    let lease = setup.engine.lease("small").await.unwrap();
    let old = lease.key.clone();
    assert_eq!(ask(&lease, "/pid", None).await.unwrap().0, 401);
    assert_eq!(ask(&lease, "/pid", Some("other")).await.unwrap().0, 401);
    // Not where every program on this device could read it.
    assert!(!said(&lease, "/args").await.contains(&*old));
    drop(lease);
    setup.engine.stop().await;
    let lease = setup.engine.lease("small").await.unwrap();
    assert_ne!(lease.key, old);
    assert_eq!(ask(&lease, "/pid", Some(&old)).await.unwrap().0, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_can_do_nothing_but_answer() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    let own = setup.model("small", "good").await;
    let lease = setup.engine.lease("small").await.unwrap();
    let root = setup.dir.path().display().to_string();
    let model = setup.engine.library().path(&own).display().to_string();
    let args = said(&lease, "/args").await;
    let program = args.lines().next().unwrap();

    let read = said(&lease, &format!("/read?{model}")).await;
    assert!(read.starts_with("Ok"), "{read}");
    let elsewhere = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = elsewhere.local_addr().unwrap().port();
    for attack in [
        format!("/read?{root}/user/secret"),
        format!("/read?{root}/engine/archives/llama-b1.tar.gz"),
        format!("/write?{root}/user/new"),
        format!("/write?{program}"),
        format!("/write?{model}"),
        format!("/connect?127.0.0.1:{port}"),
    ] {
        let tried = said(&lease, &attack).await;
        assert!(tried.starts_with("Err"), "{attack}: {tried}");
    }

    for flag in ["--offline", "--no-ui", "--no-agent", "--no-slots"] {
        assert!(args.lines().any(|arg| arg == flag), "{flag}");
    }
    assert!(args.contains("--host\n127.0.0.1\n") && args.contains("--ctx-size\n32768\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_or_missing_release_is_never_started() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("small", "good").await;
    // Same size, one bit.
    let mut bytes = std::fs::read(setup.archive()).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(setup.archive(), &bytes).unwrap();
    let refused = setup.engine.lease("small").await;
    assert!(
        matches!(refused, Err(EngineError::WrongFile)),
        "{refused:?}"
    );

    // Installing again repairs it.
    setup.server.serve(archive("b1"));
    setup.install().await.unwrap();
    let lease = setup.engine.lease("small").await.unwrap();
    let args = said(&lease, "/args").await;
    drop(lease);
    setup.engine.stop().await;

    // What was unpacked is never trusted.
    let program = args.lines().next().unwrap();
    // Linux doesn't write to a program that was running just now.
    std::fs::remove_file(program).unwrap();
    std::fs::write(program, "#!/bin/sh\nexit 9\n").unwrap();
    setup.engine.lease("small").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_isnt_the_release_installs_nothing() {
    let setup = Setup::new().await;
    let mut other = archive("b1");
    let last = other.len() - 1;
    other[last] ^= 1;
    setup.server.serve(other);
    let refused = setup.install().await;
    let wrong = EngineError::Download(DownloadError::WrongFile);
    assert_eq!(refused.unwrap_err().to_string(), wrong.to_string());
    let state = setup.engine.state().await.unwrap();
    assert_eq!(state, EngineState::NotInstalled);

    // Nor one that was stopped halfway.
    setup.server.serve(archive("b1"));
    setup.server.next([Answer::Hang(1000)]);
    let (stop, stopping) = watch::channel(false);
    let progress = watch::channel(0).0;
    let (result, ()) = tokio::join!(setup.engine.install(&progress, stopping), async {
        while setup.server.requests().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        stop.send_replace(true);
    });
    assert!(matches!(
        result,
        Err(EngineError::Download(DownloadError::Paused))
    ));
    let state = setup.engine.state().await.unwrap();
    assert_eq!(state, EngineState::NotInstalled);
    setup.install().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_version_replaces_the_old_one_which_isnt_started_any_more() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("small", "good").await;

    let newer = archive("b2");
    let dir = setup.dir.path();
    let engine = make(dir, &setup.server, release("b2", &newer), 32 * GB);
    assert_eq!(engine.state().await.unwrap(), EngineState::Outdated);
    let old = engine.lease("small").await;
    assert!(matches!(old, Err(EngineError::NotInstalled)));
    setup.server.serve(newer);
    install(&engine).await.unwrap();
    assert_eq!(engine.state().await.unwrap(), EngineState::Installed);
    assert!(!setup.archive().exists());
    engine.lease("small").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_crash_it_starts_again_but_not_forever() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("small", "good").await;
    for _ in 0..3 {
        let lease = setup.engine.lease("small").await.unwrap();
        said(&lease, "/refuse").await;
        assert!(ask(&lease, "/crash", Some(&lease.key)).await.is_err());
        setup.gone("small").await;
        // Its last words arrive right after.
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    match setup.engine.lease("small").await {
        // Not the refused request before it.
        Err(EngineError::KeepsCrashing(why)) => assert_eq!(why, "ggml: out of luck"),
        other => panic!("{other:?}"),
    }
    setup.engine.forget_crashes();
    setup.engine.lease("small").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_it_cant_load_says_why() {
    let setup = Setup::with(Duration::from_millis(1500), LONG, 32 * GB).await;
    setup.install().await.unwrap();
    setup.model("broken", "no-load").await;
    setup.model("stuck", "never").await;
    match setup.engine.lease("broken").await {
        Err(EngineError::Stopped(why)) => assert!(why.contains("unknown model architecture")),
        other => panic!("{other:?}"),
    }
    let slow = setup.engine.lease("stuck").await;
    assert!(matches!(slow, Err(EngineError::Slow)), "{slow:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_lets_others_in_is_stopped() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("keyless", "keyless").await;
    let open = setup.engine.lease("keyless").await;
    assert!(matches!(open, Err(EngineError::Open)), "{open:?}");
    // Not on a Mac, where its firewall would ask the user.
    let cards = if_addrs::get_if_addrs().unwrap();
    if cfg!(target_os = "linux") && cards.iter().any(|card| !card.is_loopback()) {
        setup.model("everywhere", "everywhere").await;
        let open = setup.engine.lease("everywhere").await;
        assert!(matches!(open, Err(EngineError::Open)), "{open:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn another_model_waits_for_the_request_before_it() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    let first = setup.model("first", "good").await;
    setup.model("second", "good").await;
    let lease = setup.engine.lease("first").await.unwrap();
    let in_use = setup.engine.delete_model(&first).await;
    assert!(matches!(in_use, Err(EngineError::InUse)));

    let engine = setup.engine.clone();
    let second = tokio::spawn(async move { engine.lease("second").await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!second.is_finished());
    assert!(setup.runs("first"));
    drop(lease);
    let lease = second.await.unwrap().unwrap();
    assert_eq!(lease.model.id, "second");
    setup.gone("first").await;

    setup.engine.delete_model(&first).await.unwrap();
    assert!(!setup.engine.library().path(&first).exists());
    let deleted = setup.engine.lease("first").await;
    assert!(matches!(deleted, Err(EngineError::NoModel)));
    // That didn't disturb the one that runs.
    assert_eq!(ask(&lease, "/pid", Some(&lease.key)).await.unwrap().0, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_gives_its_memory_back_when_nobody_uses_it() {
    let setup = Setup::with(LONG, Duration::from_millis(400), 32 * GB).await;
    setup.install().await.unwrap();
    setup.model("small", "good").await;
    let lease = setup.engine.lease("small").await.unwrap();
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(setup.runs("small"), "a request was still using it");
    drop(lease);
    setup.gone("small").await;
    // That was no crash.
    setup.engine.lease("small").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_that_is_given_up_leaves_nothing_running() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("stuck", "never").await;
    let started = async {
        while !setup.runs("stuck") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        early = setup.engine.lease("stuck") => panic!("{early:?}"),
        () = started => {}
    }
    setup.gone("stuck").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_the_memory_is_too_small_for_isnt_started() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("small", "good").await;
    // The same disk in a smaller device.
    let small = make(
        setup.dir.path(),
        &setup.server,
        release("b1", &archive("b1")),
        10 * GB,
    );
    let refused = small.lease("small").await;
    let large = matches!(
        refused,
        Err(EngineError::Library(LibraryError::TooLarge { .. }))
    );
    assert!(large, "{refused:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_it_keeps_the_models() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("small", "good").await;
    let lease = setup.engine.lease("small").await.unwrap();
    assert!(setup.runs("small"));
    drop(lease);
    setup.engine.remove().await.unwrap();
    setup.gone("small").await;
    assert!(!setup.dir.path().join("engine").exists());
    state(setup.engine.library(), ended).await;
    assert!(
        setup
            .engine
            .library()
            .ready("small")
            .await
            .unwrap()
            .is_some()
    );
}

/// One request runs and one for another model waits; what the user does
/// then happens at once.
async fn while_another_waits(
    setup: &Setup,
) -> (Lease, tokio::task::JoinHandle<Option<EngineError>>) {
    setup.install().await.unwrap();
    setup.model("first", "good").await;
    setup.model("second", "good").await;
    let lease = setup.engine.lease("first").await.unwrap();
    let engine = setup.engine.clone();
    let waits = tokio::spawn(async move { engine.lease("second").await.err() });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!waits.is_finished());
    (lease, waits)
}

async fn at_once<T>(work: impl Future<Output = T>) -> T {
    let limit = Duration::from_secs(5);
    tokio::time::timeout(limit, work).await.expect("it waited")
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_doesnt_wait_for_a_request() {
    let setup = Setup::new().await;
    let (_lease, waits) = while_another_waits(&setup).await;
    at_once(setup.engine.stop()).await;
    setup.gone("first").await;
    let ended = at_once(waits).await.unwrap();
    assert!(matches!(ended, Some(EngineError::Ended)), "{ended:?}");
    assert!(!setup.runs("second"));
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_doesnt_wait_for_a_request() {
    let setup = Setup::new().await;
    let (_lease, waits) = while_another_waits(&setup).await;
    at_once(setup.engine.remove()).await.unwrap();
    setup.gone("first").await;
    assert!(at_once(waits).await.unwrap().is_some());
    assert!(!setup.dir.path().join("engine").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_model_nobody_uses_doesnt_wait_for_a_request() {
    let setup = Setup::new().await;
    let third = setup.model("third", "good").await;
    setup.server.serve(archive("b1"));
    let (lease, waits) = while_another_waits(&setup).await;
    at_once(setup.engine.delete_model(&third)).await.unwrap();
    // The one that is waited for stays.
    let second = setup
        .engine
        .library()
        .ready("second")
        .await
        .unwrap()
        .unwrap();
    let waited_for = setup.engine.delete_model(&second).await;
    assert!(matches!(waited_for, Err(EngineError::InUse)));
    drop(lease);
    assert!(at_once(waits).await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_ends_a_start() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("stuck", "never").await;
    let engine = setup.engine.clone();
    let start = tokio::spawn(async move { engine.lease("stuck").await.err() });
    while !setup.runs("stuck") {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    at_once(setup.engine.stop()).await;
    let ended = at_once(start).await.unwrap();
    assert!(matches!(ended, Some(EngineError::Ended)), "{ended:?}");
    setup.gone("stuck").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_after_one_that_was_given_up_works() {
    let setup = Setup::of(archive_with("b1", 12_000_000), LONG, LONG, 32 * GB).await;
    setup.install().await.unwrap();
    setup.model("small", "good").await;
    for ms in [1, 20, 60, 120] {
        let limit = Duration::from_millis(ms);
        let _ = tokio::time::timeout(limit, setup.engine.lease("small")).await;
        setup.engine.lease("small").await.unwrap();
        setup.engine.stop().await;
    }
}

/// Also when the chat tries again at once.
#[tokio::test(flavor = "multi_thread")]
async fn removing_during_a_start_leaves_nothing() {
    let setup = Setup::of(archive_with("b1", 12_000_000), LONG, LONG, 32 * GB).await;
    setup.model("stuck", "never").await;
    let folder = setup.dir.path().join("engine");
    for ms in [1, 40, 120] {
        setup.server.serve(archive_with("b1", 12_000_000));
        setup.install().await.unwrap();
        let engine = setup.engine.clone();
        let retries = tokio::spawn(async move {
            while !matches!(engine.lease("stuck").await, Err(EngineError::NotInstalled)) {
                tokio::task::yield_now().await;
            }
        });
        tokio::time::sleep(Duration::from_millis(ms)).await;
        at_once(setup.engine.remove()).await.unwrap();
        at_once(retries).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!folder.exists(), "after {ms} ms");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_model_doesnt_stop_another() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("broken", "no-load").await;
    setup.model("small", "good").await;
    for _ in 0..3 {
        assert!(setup.engine.lease("broken").await.is_err());
    }
    let kept_off = setup.engine.lease("broken").await;
    assert!(matches!(kept_off, Err(EngineError::KeepsCrashing(_))));
    setup.engine.lease("small").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_while_a_model_loads_ends_it() {
    let setup = Setup::new().await;
    setup.install().await.unwrap();
    setup.model("stuck", "never").await;
    let engine = setup.engine.clone();
    let start = tokio::spawn(async move { engine.lease("stuck").await.err() });
    while !setup.runs("stuck") {
        assert!(!start.is_finished());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    at_once(setup.engine.remove()).await.unwrap();
    let ended = at_once(start).await.unwrap();
    assert!(matches!(ended, Some(EngineError::Ended)), "{ended:?}");
    setup.gone("stuck").await;
    assert!(!setup.dir.path().join("engine").exists());
}
