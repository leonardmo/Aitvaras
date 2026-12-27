use std::sync::atomic::Ordering;

use aitvaras_models::installed::{DownloadError, LibraryError, ModelState};
use aitvaras_testkit::file_server::{Answer, FakeFileServer};

use super::{GB, Room, ended, library, model, state};

/// More than is written at once, so that a cut leaves something.
fn file() -> Vec<u8> {
    (0..3_000_000u32).map(|i| (i % 251) as u8).collect()
}

fn plenty() -> std::sync::Arc<Room> {
    Room::new(100 * GB, 32 * GB)
}

fn paused(why: DownloadError) -> impl Fn(&ModelState) -> bool {
    move |state| matches!(state, ModelState::Paused { why: Some(w), .. } if *w == why)
}

/// Everything in the models' folder, by name.
fn files(dir: &tempfile::TempDir) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir.path().join("models")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_model_comes_from_its_revision_and_is_ready_once_checked() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    let library = library(dir.path(), &server, plenty());
    let model = model("small", &file);
    library.download(model.clone()).await.unwrap();
    assert_eq!(state(&library, ended).await, ModelState::Ready);
    assert_eq!(std::fs::read(library.path(&model)).unwrap(), file);
    assert_eq!(
        server.requests(),
        [
            "get /example/model-gguf/resolve/0123456789abcdef0123456789abcdef01234567/small.gguf http/1.1"
        ]
    );
    assert_eq!(library.ready("small").await.unwrap(), Some(model.clone()));
    // Again is nothing to do.
    library.download(model).await.unwrap();
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn an_interrupted_download_goes_on_where_it_stopped() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    server.next([Answer::Cut(2_000_000), Answer::Status(503)]);
    let library = library(dir.path(), &server, plenty());
    library.download(model("small", &file)).await.unwrap();
    assert_eq!(state(&library, ended).await, ModelState::Ready);
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].ends_with(" 2000000-"), "{requests:?}");
}

#[tokio::test]
async fn a_download_that_keeps_breaking_stops_and_can_be_resumed_after_a_restart() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    server.next([Answer::Cut(1_500_000)]);
    server.next(vec![Answer::Cut(0); 4]);
    let first = library(dir.path(), &server, plenty());
    let model = model("small", &file);
    first.download(model.clone()).await.unwrap();
    let stopped = state(&first, paused(DownloadError::Interrupted)).await;
    assert!(matches!(
        stopped,
        ModelState::Paused {
            done: 1_500_000,
            ..
        }
    ));
    assert_eq!(first.ready("small").await.unwrap(), None);
    drop(first);

    let again = library(dir.path(), &server, plenty());
    let left = state(&again, ended).await;
    assert_eq!(
        left,
        ModelState::Paused {
            done: 1_500_000,
            why: None
        }
    );
    again.download(model).await.unwrap();
    assert_eq!(state(&again, ended).await, ModelState::Ready);
}

#[tokio::test]
async fn pausing_keeps_what_is_there() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    server.next([Answer::Hang(1_200_000)]);
    let library = library(dir.path(), &server, plenty());
    let model = model("small", &file);
    library.download(model.clone()).await.unwrap();
    let some = |state: &ModelState| matches!(state, ModelState::Downloading { done } if *done > 0);
    state(&library, some).await;
    library.pause(&model.sha256).await;
    let there = state(&library, ended).await;
    assert_eq!(
        there,
        ModelState::Paused {
            done: 1_200_000,
            why: None
        }
    );
    library.download(model).await.unwrap();
    assert_eq!(state(&library, ended).await, ModelState::Ready);
    assert!(server.requests()[1].ends_with(" 1200000-"));
}

#[tokio::test]
async fn one_that_waits_for_another_can_be_paused_too() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    server.next([Answer::Hang(0)]);
    let library = library(dir.path(), &server, plenty());
    let (first, second) = (model("first", &file), model("second", b"another"));
    library.download(first.clone()).await.unwrap();
    while server.requests().is_empty() {
        tokio::task::yield_now().await;
    }
    library.download(second.clone()).await.unwrap();
    library.pause(&second.sha256).await;
    assert_eq!(server.requests().len(), 1);
    library.pause(&first.sha256).await;
    let list = library.list().await.unwrap();
    assert!(list.len() == 2 && list.iter().all(|one| ended(&one.state)));
}

#[tokio::test]
async fn a_file_with_another_hash_is_deleted() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let mut other = file.clone();
    other[2_999_999] ^= 1;
    let server = FakeFileServer::start(other).await;
    let library = library(dir.path(), &server, plenty());
    let model = model("small", &file);
    library.download(model.clone()).await.unwrap();
    let stopped = state(&library, paused(DownloadError::WrongFile)).await;
    assert!(matches!(stopped, ModelState::Paused { done: 0, .. }));
    assert_eq!(files(&dir), [format!("{}.json", model.sha256.as_str())]);
    assert_eq!(library.ready("small").await.unwrap(), None);
}

#[tokio::test]
async fn what_was_changed_on_the_disk_meanwhile_is_noticed() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    let library = library(dir.path(), &server, plenty());
    let model = model("small", &file);
    std::fs::create_dir_all(dir.path().join("models")).unwrap();
    let part = format!("{}.gguf.part", model.sha256.as_str());
    std::fs::write(dir.path().join("models").join(part), vec![7u8; 1000]).unwrap();
    library.download(model).await.unwrap();
    state(&library, paused(DownloadError::WrongFile)).await;
}

#[tokio::test]
async fn a_server_that_lies_never_fills_the_disk_or_mixes_files() {
    let file = file();
    let mut longer = file.clone();
    longer.extend_from_slice(b"more");
    let cases: Vec<(Vec<u8>, Vec<Answer>, DownloadError)> = vec![
        // Another length is refused before a byte is saved.
        (longer, vec![], DownloadError::WrongFile),
        (
            file.clone(),
            vec![Answer::Endless],
            DownloadError::WrongFile,
        ),
        (
            file.clone(),
            vec![Answer::Cut(1_500_000), Answer::WrongRange],
            DownloadError::Refused(206),
        ),
        (
            file.clone(),
            vec![Answer::Status(404)],
            DownloadError::Refused(404),
        ),
    ];
    for (served, answers, why) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = FakeFileServer::start(served).await;
        server.next(answers);
        let library = library(dir.path(), &server, plenty());
        library.download(model("small", &file)).await.unwrap();
        state(&library, paused(why)).await;
        assert!(!files(&dir).iter().any(|name| name.ends_with(".gguf")));
    }
}

#[tokio::test]
async fn a_server_without_ranges_starts_again() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    server.next([Answer::Cut(1_500_000), Answer::NoRange]);
    let library = library(dir.path(), &server, plenty());
    library.download(model("small", &file)).await.unwrap();
    assert_eq!(state(&library, ended).await, ModelState::Ready);
}

#[tokio::test]
async fn a_redirect_leads_to_the_file_or_nowhere() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let storage = FakeFileServer::start(file.clone()).await;
    let server = FakeFileServer::start("not this").await;
    let model = model("small", &file);
    server.next([Answer::Redirect(format!("{}/x", storage.address()))]);
    let library = library(dir.path(), &server, plenty());
    library.download(model.clone()).await.unwrap();
    assert_eq!(state(&library, ended).await, ModelState::Ready);

    library.delete(&model.sha256).await.unwrap();
    server.next(vec![Answer::Redirect(format!("{}/x", server.address())); 9]);
    library.download(model).await.unwrap();
    state(&library, paused(DownloadError::Refused(0))).await;
}

/// The real client, which tests otherwise replace: nothing without TLS.
#[tokio::test]
async fn the_shipped_client_refuses_http() {
    use aitvaras_models::installed::{Downloader, ThisSystem, download::Remote};
    let server = FakeFileServer::start("x").await;
    let dir = tempfile::tempdir().unwrap();
    let remote = Remote {
        url: format!("{}/x", server.address()),
        size: 1,
        sha256: super::hash(b"x"),
    };
    let (done, _) = tokio::sync::watch::channel(0);
    let (_stop, stopping) = tokio::sync::watch::channel(false);
    let result = Downloader::new()
        .unwrap()
        .fetch(&remote, &dir.path().join("x"), &ThisSystem, &done, stopping)
        .await;
    assert_eq!(result, Err(DownloadError::Refused(0)));
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_full_disk_is_told_before_the_first_byte_and_on_the_way() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    let room = Room::new(2 * GB, 32 * GB);
    let library = library(dir.path(), &server, room.clone());
    let model = model("small", &file);
    let refused = library.download(model.clone()).await;
    assert!(matches!(refused, Err(LibraryError::DiskFull { .. })));
    assert!(server.requests().is_empty() && files(&dir).is_empty());

    // Something else takes the space during the download.
    room.disk.store(100 * GB, Ordering::Relaxed);
    server.next([Answer::Hang(1_500_000)]);
    library.download(model.clone()).await.unwrap();
    let some = |state: &ModelState| matches!(state, ModelState::Downloading { done } if *done > 0);
    state(&library, some).await;
    library.pause(&model.sha256).await;
    room.disk.store(GB, Ordering::Relaxed);
    let refused = library.download(model.clone()).await;
    assert!(matches!(refused, Err(LibraryError::DiskFull { .. })));

    // What was there is still there.
    room.disk.store(100 * GB, Ordering::Relaxed);
    library.download(model).await.unwrap();
    assert_eq!(state(&library, ended).await, ModelState::Ready);
    assert!(server.requests()[1].ends_with(" 1500000-"));
}

#[tokio::test]
async fn a_model_too_large_for_the_memory_isnt_downloaded() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    let library = library(dir.path(), &server, Room::new(100 * GB, 10 * GB));
    let refused = library.download(model("small", &file)).await;
    let (needs, has) = (8 * GB, 7_500_000_000);
    assert_eq!(refused, Err(LibraryError::TooLarge { needs, has }));
    assert!(server.requests().is_empty() && files(&dir).is_empty());
}

#[tokio::test]
async fn deleting_leaves_nothing_also_during_a_download() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    let library = library(dir.path(), &server, plenty());
    let model = model("small", &file);
    library.download(model.clone()).await.unwrap();
    state(&library, ended).await;
    library.delete(&model.sha256).await.unwrap();
    assert!(files(&dir).is_empty() && library.list().await.unwrap().is_empty());

    server.next([Answer::Hang(1_500_000)]);
    library.download(model.clone()).await.unwrap();
    state(&library, |state| !ended(state)).await;
    library.delete(&model.sha256).await.unwrap();
    assert!(files(&dir).is_empty() && library.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_description_that_leads_elsewhere_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let server = FakeFileServer::start("x").await;
    let library = library(dir.path(), &server, plenty());
    let good = model("small", b"x");
    let mut bad = vec![good.clone(), good.clone(), good.clone(), good.clone()];
    bad[0].revision = "main".into();
    bad[1].repository = "example/../other/x".into();
    bad[2].file = "../x.gguf".into();
    bad[3].id = "a,b".into();
    for model in bad {
        assert_eq!(library.download(model).await, Err(LibraryError::Invalid));
    }
    assert!(server.requests().is_empty());

    // A record that isn't the file's own is no model.
    library.download(good.clone()).await.unwrap();
    state(&library, ended).await;
    let models = dir.path().join("models");
    std::fs::write(
        models.join("other.json"),
        serde_json::to_vec(&good).unwrap(),
    )
    .unwrap();
    std::fs::write(models.join("broken.json"), "{").unwrap();
    assert_eq!(library.list().await.unwrap().len(), 1);
}

#[tokio::test]
async fn resuming_right_after_pausing_goes_on() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    server.next([Answer::Hang(1_200_000)]);
    let library = library(dir.path(), &server, plenty());
    let model = model("small", &file);
    library.download(model.clone()).await.unwrap();
    let some = |state: &ModelState| matches!(state, ModelState::Downloading { done } if *done > 0);
    state(&library, some).await;
    let (_, resumed) = tokio::join!(
        library.pause(&model.sha256),
        library.download(model.clone())
    );
    resumed.unwrap();
    assert_eq!(state(&library, ended).await, ModelState::Ready);
}

#[tokio::test]
async fn a_whole_file_without_its_record_gets_one_again() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    let library = library(dir.path(), &server, plenty());
    let mut model = model("small", &file);
    library.download(model.clone()).await.unwrap();
    state(&library, ended).await;
    let record = format!("models/{}.json", model.sha256.as_str());
    std::fs::write(dir.path().join(record), "{").unwrap();
    assert_eq!(library.ready("small").await.unwrap(), None);
    // Also under a new name.
    for id in ["small", "renamed"] {
        model.id = id.into();
        library.download(model.clone()).await.unwrap();
        assert_eq!(library.ready(id).await.unwrap(), Some(model.clone()));
    }
    assert_eq!(server.requests().len(), 1);
}

/// A model is ready as soon as its file has its name, a moment before its
/// download has ended. Asking for it then isn't lost either.
#[tokio::test]
async fn a_record_is_written_again_while_its_download_ends() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    server.next([Answer::Hang(1_200_000)]);
    let library = library(dir.path(), &server, plenty());
    let mut model = model("small", &file);
    library.download(model.clone()).await.unwrap();
    let some = |state: &ModelState| matches!(state, ModelState::Downloading { done } if *done > 0);
    state(&library, some).await;
    // The download still runs, but the file is whole.
    std::fs::write(library.path(&model), &file).unwrap();
    let record = format!("models/{}.json", model.sha256.as_str());
    std::fs::write(dir.path().join(record), "{").unwrap();
    for id in ["small", "renamed"] {
        model.id = id.into();
        library.download(model.clone()).await.unwrap();
        assert_eq!(library.ready(id).await.unwrap(), Some(model.clone()));
    }
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_download_that_runs_isnt_started_again() {
    let (dir, file) = (tempfile::tempdir().unwrap(), file());
    let server = FakeFileServer::start(file.clone()).await;
    server.next([Answer::Hang(1_200_000)]);
    let library = library(dir.path(), &server, plenty());
    let model = model("small", &file);
    library.download(model.clone()).await.unwrap();
    let some = |state: &ModelState| matches!(state, ModelState::Downloading { done } if *done > 0);
    state(&library, some).await;
    library.download(model.clone()).await.unwrap();
    // A second one would get all of the file at once.
    let ready = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        state(&library, ended),
    );
    assert!(ready.await.is_err());
    assert_eq!(server.requests().len(), 1);
}
