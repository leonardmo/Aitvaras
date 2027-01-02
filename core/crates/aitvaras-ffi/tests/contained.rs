//! A panic in the core stays an error of the one call it happened in: it
//! never crosses into the app, which it would end (#576).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use aitvaras_ffi::{AitvarasCore, CoreOptions, NotificationRequest, NotificationSink};
use aitvaras_viewmodels::{
    CoreError, DeviceKeyStore, DevicesListener, DevicesPatch, KeyStoreError, ProjectsListener,
    ProjectsPatch,
};

const QUOTED: &str = "quoted chat text";

fn wait<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

struct Silent;
impl NotificationSink for Silent {
    fn take_down(&self, _: String) {}
    fn post(&self, _: NotificationRequest) {}
}

struct Broken;
impl DeviceKeyStore for Broken {
    fn load(&self, _: String) -> Result<Option<Vec<u8>>, KeyStoreError> {
        panic!("{QUOTED}")
    }
    fn store(&self, _: String, _: Vec<u8>) -> Result<(), KeyStoreError> {
        panic!("{QUOTED}")
    }
}
impl DevicesListener for Broken {
    fn on_patches(&self, _: Vec<DevicesPatch>) {
        panic!("{QUOTED}")
    }
}

/// Breaks once, in a core thread, and then works.
struct BreaksOnce(AtomicBool, std::sync::Mutex<Sender<Vec<ProjectsPatch>>>);
impl ProjectsListener for BreaksOnce {
    fn on_patches(&self, patches: Vec<ProjectsPatch>) {
        assert!(self.0.swap(true, Ordering::SeqCst), "{QUOTED}");
        self.1.lock().unwrap().send(patches).unwrap();
    }
}

fn open(dir: &tempfile::TempDir) -> Arc<AitvarasCore> {
    AitvarasCore::open(
        CoreOptions {
            db_path: dir.path().join("core.sqlite").display().to_string(),
            frame_ms: Some(1),
            agents_enabled: false,
            speech_engine: None,
        },
        Arc::new(Silent),
    )
    .unwrap()
}

#[test]
fn a_panic_in_a_call_is_its_error_and_the_core_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(&dir);
    let peers = dir.path().join("peers.json").display().to_string();
    let failed =
        wait(core.connect_devices(Arc::new(Broken), peers, "Mac".into(), "1".into())).unwrap_err();
    let CoreError::Storage { message } = &failed else {
        panic!("{failed:?}");
    };
    assert!(
        message.starts_with("Something went wrong inside Aitvaras"),
        "{message}"
    );
    assert!(!message.contains(QUOTED), "{message}");

    // A call that answers at once, on the app's own thread.
    let subscription = core.subscribe_devices(Arc::new(Broken));
    wait(subscription.close());

    // And a background task: the screen comes back by itself.
    let (sender, shown) = channel();
    let listener = BreaksOnce(AtomicBool::new(false), std::sync::Mutex::new(sender));
    let subscription = core.subscribe_projects(Arc::new(listener));
    let patches = shown.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        matches!(patches[..], [ProjectsPatch::Reset { .. }]),
        "{patches:?}"
    );
    let project = wait(core.create_project("Still works".into())).unwrap();
    assert_eq!(project.name, "Still works");
    wait(subscription.close());
    wait(core.shutdown());

    // Its data is free, and the next start works.
    let core = open(&dir);
    wait(core.shutdown());
}
