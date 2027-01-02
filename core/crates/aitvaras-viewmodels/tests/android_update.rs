//! The Android app's update through the core (D32), attacked: whatever is
//! wrong with a release, the app's installer never gets a file.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use aitvaras_model::{ActivityEntry, Outcome};
use aitvaras_store::activity;
use aitvaras_updates::{SIGNING_CONTEXT, current_target};
use aitvaras_viewmodels::{AppReleases, CoreError, PackageInstaller};
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::{Harness, open};
use sha2::{Digest as _, Sha256};
use tokio::sync::oneshot;

const RUNNING: &str = "1.0.0";
const NEWER: &str = "1.1.0";
const MANIFEST: &str = "aitvaras-android-update.json";
const APK: &[u8] = b"a signed package";

struct Key(Ed25519KeyPair);

impl Key {
    fn new() -> Self {
        let random = aws_lc_rs::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&random).unwrap();
        Self(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap())
    }

    fn public(&self) -> String {
        STANDARD.encode(self.0.public_key().as_ref())
    }

    fn sign(&self, manifest: &str) -> Vec<u8> {
        let message = [SIGNING_CONTEXT, manifest.as_bytes()].concat();
        STANDARD.encode(self.0.sign(&message).as_ref()).into()
    }
}

/// Stands in for GitHub's releases.
struct Feed {
    address: String,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl Feed {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let served = files.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().and_then(Result::ok).unwrap_or_default();
                while lines
                    .next()
                    .and_then(Result::ok)
                    .is_some_and(|l| !l.is_empty())
                {}
                let path = first.split(' ').nth(1).unwrap_or("/")[1..].to_owned();
                let file = served.lock().unwrap().get(&path).cloned();
                let status = if file.is_some() {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let body = file.unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&[head.as_bytes(), &body].concat());
            }
        });
        Self { address, files }
    }

    fn put(&self, path: &str, bytes: impl Into<Vec<u8>>) {
        self.files.lock().unwrap().insert(path.into(), bytes.into());
    }

    /// The newest release's manifest as written, signed by `key`.
    fn announce(&self, key: &Key, manifest: &str) {
        self.put(&format!("latest/download/{MANIFEST}"), manifest);
        self.put(
            &format!("latest/download/{MANIFEST}.sig"),
            key.sign(manifest),
        );
    }

    /// A whole release.
    fn publish(&self, key: &Key, version: &str) {
        self.announce(
            key,
            &manifest("aitvaras-android", version, &current_target()),
        );
        self.put(&format!("download/v{version}/app.apk"), APK);
    }
}

fn manifest(product: &str, version: &str, target: &str) -> String {
    let sha: String = Sha256::digest(APK)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!(
        r#"{{"product":"{product}","version":"{version}","assets":[{{"target":"{target}","file":"app.apk","sha256":"{sha}"}}]}}"#
    )
}

/// Keeps what it was given; refuses with `refuse` if set.
#[derive(Default)]
struct Installer {
    got: Mutex<Vec<(Vec<u8>, String)>>,
    refuse: Option<String>,
}

impl PackageInstaller for Installer {
    fn install(&self, path: String, version: String) -> Option<String> {
        let bytes = std::fs::read(path).unwrap();
        self.got.lock().unwrap().push((bytes, version));
        self.refuse.clone()
    }
}

struct Phone {
    h: Harness,
    feed: Feed,
    key: Key,
    folder: tempfile::TempDir,
}

impl Phone {
    async fn new() -> Self {
        Self {
            h: open().await,
            feed: Feed::new(),
            key: Key::new(),
            folder: tempfile::tempdir().unwrap(),
        }
    }

    fn releases(&self) -> AppReleases {
        AppReleases::new(&self.key.public(), Some(self.feed.address.clone())).unwrap()
    }

    async fn check(&self) -> Result<Option<String>, CoreError> {
        self.releases().check(RUNNING).await
    }

    /// Presses Update to `offered`; `meanwhile` happens while the card is up.
    async fn update(
        &self,
        offered: &str,
        installer: Arc<Installer>,
        meanwhile: impl FnOnce(),
    ) -> Result<bool, CoreError> {
        let (send, receive) = oneshot::channel();
        let (core, releases) = (self.h.core.clone(), self.releases());
        let (offered, folder) = (offered.to_owned(), self.folder.path().to_owned());
        let update = tokio::spawn(async move {
            core.update_android_app(
                "Aitvaras".into(),
                RUNNING.into(),
                offered,
                releases,
                folder,
                installer,
                |card, summary| {
                    let _ = send.send((card, summary));
                },
            )
            .await
        });
        let (card, summary) = receive.await.unwrap();
        assert_eq!(
            summary,
            "Update Aitvaras from 1.0.0 to 1.1.0. Android asks once more and closes the app. \
             Open it again afterwards."
        );
        meanwhile();
        self.h.core.approve(&card, false).await.unwrap();
        update.await.unwrap()
    }

    /// An approved update that must not reach the installer.
    async fn refused(&self, why: &str, meanwhile: impl FnOnce()) {
        let installer = Arc::new(Installer::default());
        let error = self
            .update(NEWER, installer.clone(), meanwhile)
            .await
            .unwrap_err();
        assert!(error.to_string().contains(why), "{error}");
        assert!(installer.got.lock().unwrap().is_empty(), "{why}");
        assert!(empty(self.folder.path()), "{why}: a file is left");
        let last = log(&self.h).pop().unwrap();
        assert_eq!(last.tool, "device.update");
        assert!(matches!(last.outcome, Outcome::Failed { .. }));
    }
}

fn empty(folder: &Path) -> bool {
    std::fs::read_dir(folder).unwrap().next().is_none()
}

fn log(h: &Harness) -> Vec<ActivityEntry> {
    let conn = rusqlite::Connection::open_with_flags(
        h.dir.path().join("core.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    activity::range(&conn, 1, 100).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_newer_release_reaches_the_installer_whole() {
    let phone = Phone::new().await;
    phone.feed.publish(&phone.key, NEWER);
    assert_eq!(phone.check().await.unwrap().as_deref(), Some(NEWER));
    let installer = Arc::new(Installer::default());
    assert!(phone.update(NEWER, installer.clone(), || {}).await.unwrap());
    assert_eq!(
        *installer.got.lock().unwrap(),
        [(APK.to_vec(), NEWER.to_owned())]
    );
    assert!(empty(phone.folder.path()));
    let last = log(&phone.h).pop().unwrap();
    assert!(matches!(last.outcome, Outcome::Succeeded { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_app_refuses_is_gone_and_in_the_log() {
    let phone = Phone::new().await;
    phone.feed.publish(&phone.key, NEWER);
    let installer = Arc::new(Installer {
        refuse: Some("It is signed by someone else.".into()),
        ..Installer::default()
    });
    let error = phone.update(NEWER, installer, || {}).await.unwrap_err();
    assert!(error.to_string().contains("signed by someone else"));
    assert!(empty(phone.folder.path()));
    let last = log(&phone.h).pop().unwrap();
    assert!(matches!(last.outcome, Outcome::Failed { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_offers_nothing_it_cant_trust() {
    let phone = Phone::new().await;
    let target = current_target();
    let good = manifest("aitvaras-android", NEWER, &target);
    assert!(
        phone.check().await.is_err(),
        "a release without Android's files"
    );

    for (what, key, manifest) in [
        ("another update key", &Key::new(), good.clone()),
        (
            "the server's manifest",
            &phone.key,
            manifest("aitvarasd", NEWER, &target),
        ),
        (
            "no build for Android",
            &phone.key,
            manifest("aitvaras-android", NEWER, "linux-none"),
        ),
        (
            "no files at all",
            &phone.key,
            r#"{"product":"aitvaras-android","version":"1.1.0","assets":[]}"#.into(),
        ),
        (
            "a file elsewhere",
            &phone.key,
            good.replace("app.apk", "../../evil.apk"),
        ),
        ("garbage", &phone.key, "{}".into()),
    ] {
        phone.feed.announce(key, &manifest);
        assert!(phone.check().await.is_err(), "{what}");
    }

    // Changed after it was signed, and no signature at all.
    phone.feed.announce(&phone.key, &good);
    phone.feed.put(
        &format!("latest/download/{MANIFEST}"),
        good.replace(NEWER, "9.9.9"),
    );
    assert!(phone.check().await.is_err());
    phone.feed.announce(&phone.key, &good);
    phone
        .feed
        .put(&format!("latest/download/{MANIFEST}.sig"), "");
    assert!(phone.check().await.is_err());

    // Signed and well formed, but older, the same, or not a release.
    for version in ["0.9.0", RUNNING, "1.1.0-beta.1", "1.0.0+7"] {
        phone.feed.publish(&phone.key, version);
        assert_eq!(phone.check().await.unwrap(), None, "{version}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_package_never_reaches_the_installer() {
    let phone = Phone::new().await;
    phone.feed.publish(&phone.key, NEWER);
    phone
        .feed
        .put("download/v1.1.0/app.apk", "another package!");
    phone.refused("signed checksum", || {}).await;
    phone
        .feed
        .put("download/v1.1.0/app.apk", &APK[..APK.len() - 1]);
    phone.refused("signed checksum", || {}).await;
}

/// What the user said yes to has to be what gets installed.
#[tokio::test(flavor = "multi_thread")]
async fn a_release_swapped_while_the_card_is_up_isnt_installed() {
    let phone = Phone::new().await;
    for (version, why) in [
        ("1.2.0", "no longer the newest"),
        ("0.9.0", "no longer the newest"),
    ] {
        phone.feed.publish(&phone.key, NEWER);
        phone
            .refused(why, || phone.feed.publish(&phone.key, version))
            .await;
    }
    phone.feed.publish(&phone.key, NEWER);
    let other = Key::new();
    phone
        .refused("signature is not valid", || {
            phone.feed.publish(&other, NEWER)
        })
        .await;
}

#[test]
fn a_build_without_a_key_or_with_a_feed_elsewhere_checks_nothing() {
    let key = Key::new().public();
    for bad in ["", "AAAA", "not a key"] {
        let error = AppReleases::new(bad, None).unwrap_err();
        assert!(error.to_string().contains("no update key"), "{bad}");
    }
    assert!(AppReleases::new(&key, None).is_ok());
    for feed in [
        "http://example.org",
        "https://example.org",
        "http://127.0.0.1.example.org:80",
        "http://127.0.0.1@example.org",
        "http://127.0.0.1:80@example.org",
        "",
    ] {
        assert!(AppReleases::new(&key, Some(feed.into())).is_err(), "{feed}");
    }
}
