//! The engine Aitvaras installs and its models, against a fake download
//! server and a stub engine: nothing real is ever downloaded here.

// Helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

mod downloads;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod engine;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use aitvaras_models::installed::{Downloader, Library, ModelFile, ModelState, Sha256Hex, System};
use aitvaras_testkit::file_server::FakeFileServer;
use sha2::{Digest, Sha256};

pub const GB: u64 = 1_000_000_000;

/// A device with as much room as a test says.
#[derive(Debug)]
pub struct Room {
    pub disk: AtomicU64,
    pub memory: u64,
}

impl Room {
    pub fn new(disk: u64, memory: u64) -> Arc<Self> {
        Arc::new(Self {
            disk: disk.into(),
            memory,
        })
    }
}

impl System for Room {
    fn free_disk(&self, _folder: &Path) -> std::io::Result<u64> {
        Ok(self.disk.load(Ordering::Relaxed))
    }

    fn memory(&self) -> Option<u64> {
        Some(self.memory)
    }
}

pub fn hash(bytes: &[u8]) -> Sha256Hex {
    let digest = Sha256::digest(bytes);
    let text: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    text.try_into().unwrap()
}

/// The model whose file is `bytes`.
pub fn model(id: &str, bytes: &[u8]) -> ModelFile {
    ModelFile {
        id: id.into(),
        name: id.to_uppercase(),
        repository: "example/model-GGUF".into(),
        revision: "0123456789abcdef0123456789abcdef01234567".into(),
        file: format!("{id}.gguf"),
        size: bytes.len() as u64,
        sha256: hash(bytes),
        license: "Apache-2.0".into(),
        memory: 8 * GB,
        context_tokens: 32_768,
    }
}

pub fn library(folder: &Path, server: &FakeFileServer, room: Arc<Room>) -> Arc<Library> {
    let downloader = Downloader::from_test_server(server.address());
    Library::new(folder.join("models"), downloader, room)
}

/// The one model's state, once `wanted` is true for it.
pub async fn state(library: &Library, wanted: impl Fn(&ModelState) -> bool) -> ModelState {
    let waiting = async {
        let mut news = library.watch();
        loop {
            news.mark_unchanged();
            let list = library.list().await.unwrap();
            if let Some(one) = list.into_iter().find(|one| wanted(&one.state)) {
                return one.state;
            }
            // Bytes that arrive aren't news.
            let _ = tokio::time::timeout(Duration::from_millis(20), news.changed()).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), waiting)
        .await
        .expect("the state never came")
}

pub fn ended(state: &ModelState) -> bool {
    !matches!(state, ModelState::Downloading { .. })
}
