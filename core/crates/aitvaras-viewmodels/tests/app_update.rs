//! The Update button's path through the core (D32, #148): the card, the
//! installer, and the activity log, including when the app can't install.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_model::{ActivityEntry, Outcome};
use aitvaras_store::activity;
use aitvaras_viewmodels::{AppInstaller, Core, CoreError};
use common::{Harness, open};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// Records what it was told to install; refuses with `refuse` if set.
struct Installer {
    asked: Mutex<Vec<String>>,
    refuse: Option<String>,
}

impl Installer {
    fn new(refuse: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::new(Vec::new()),
            refuse: refuse.map(str::to_owned),
        })
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl AppInstaller for Installer {
    fn install(&self, version: String) -> Option<String> {
        self.asked.lock().unwrap().push(version);
        self.refuse.clone()
    }
}

/// Starts an update and returns its card and summary once it's shown.
async fn request(
    core: &Arc<Core>,
    offered: &str,
    installer: Arc<Installer>,
) -> (String, String, JoinHandle<Result<bool, CoreError>>) {
    let core = core.clone();
    let offered = offered.to_owned();
    let (send, receive) = oneshot::channel();
    let update = tokio::spawn(async move {
        core.update_app(
            "Aitvaras".into(),
            "1.0.0".into(),
            offered,
            installer,
            |card, summary| {
                let _ = send.send((card, summary));
            },
        )
        .await
    });
    let (card, summary) = tokio::time::timeout(Duration::from_secs(5), receive)
        .await
        .unwrap()
        .unwrap();
    (card, summary, update)
}

fn log(h: &Harness) -> Vec<ActivityEntry> {
    let conn = rusqlite::Connection::open_with_flags(
        h.dir.path().join("core.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    activity::range(&conn, 1, 100).unwrap()
}

#[tokio::test]
async fn an_approved_update_installs_that_version_and_is_logged() {
    let h = open().await;
    let installer = Installer::new(None);
    let (card, summary, update) = request(&h.core, "1.1.0", installer.clone()).await;
    assert!(
        summary.contains("1.0.0") && summary.contains("1.1.0"),
        "{summary}"
    );
    assert!(installer.asked().is_empty(), "installed before the OK");
    h.core.approve(&card, false).await.unwrap();
    assert!(update.await.unwrap().unwrap());
    assert_eq!(installer.asked(), ["1.1.0"]);
    let entries = log(&h);
    let entry = entries.last().unwrap();
    assert_eq!(entry.tool, "device.update");
    assert!(
        matches!(entry.outcome, Outcome::Succeeded { .. }),
        "{:?}",
        entry.outcome
    );
}

#[tokio::test]
async fn a_denied_update_installs_nothing_and_is_logged() {
    let h = open().await;
    let installer = Installer::new(None);
    let (card, _, update) = request(&h.core, "1.1.0", installer.clone()).await;
    h.core.deny(&card, None).await.unwrap();
    assert!(!update.await.unwrap().unwrap());
    assert!(installer.asked().is_empty());
    let entries = log(&h);
    let entry = entries.last().unwrap();
    assert_eq!(entry.tool, "device.update");
    assert!(
        matches!(entry.outcome, Outcome::Denied { .. }),
        "{:?}",
        entry.outcome
    );
}

#[tokio::test]
async fn an_installer_that_refuses_is_an_error_in_the_log() {
    let h = open().await;
    let installer = Installer::new(Some("This Mac is kept at its version."));
    let (card, _, update) = request(&h.core, "1.1.0", installer.clone()).await;
    h.core.approve(&card, false).await.unwrap();
    let error = update.await.unwrap().unwrap_err();
    assert!(error.to_string().contains("kept at its version"), "{error}");
    let entries = log(&h);
    let entry = entries.last().unwrap();
    assert_eq!(entry.tool, "device.update");
    match &entry.outcome {
        Outcome::Failed { error, .. } => assert!(error.contains("kept at its version")),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn no_card_for_a_version_that_isnt_newer() {
    let h = open().await;
    let before = log(&h).len();
    for offered in ["1.0.0", "0.9.0", "garbage", "1.1.0-beta"] {
        let installer = Installer::new(None);
        let result = h
            .core
            .update_app(
                "Aitvaras".into(),
                "1.0.0".into(),
                offered.into(),
                installer.clone(),
                move |_, _| panic!("a card for {offered}"),
            )
            .await;
        assert!(
            matches!(result, Err(CoreError::Invalid { .. })),
            "{offered}: {result:?}"
        );
        assert!(installer.asked().is_empty());
    }
    assert_eq!(log(&h).len(), before);
}
