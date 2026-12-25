//! Self-update (D32) and the attacks on it: bad or foreign signatures,
//! downgrades and replays of older releases, tampered archives, path
//! traversal and links in the archive, interrupted downloads and installs.
//! In every failure the installed binary stays exactly as it was.

mod common;

use std::sync::Arc;

use aitvaras_model::Tool;
use aitvarasd::install::InstallKind;
use aitvarasd::update::{
    self, ARCHIVE_BINARY, ARCHIVE_HELPER, MANIFEST_NAME, SIGNATURE_NAME, UpdateError, UpdateKey,
    clean_leftovers, verify_offer,
};
use aitvarasd::updater::{Restart, UpdateTool, Updater};
use common::*;

fn offer(key: &TestKey, version: &str) -> (Vec<u8>, Vec<u8>) {
    let manifest = manifest(version, &good_archive(version));
    let signature = key.sign(&manifest);
    (manifest, signature)
}

#[test]
fn a_signed_newer_release_is_offered() {
    let key = TestKey::generate();
    let (manifest, signature) = offer(&key, NEWER);
    let release = verify_offer(&key.public(), &manifest, &signature, RUNNING, &target())
        .expect("valid")
        .expect("newer");
    assert_eq!(release.version, NEWER);
}

#[test]
fn bad_signatures_are_refused() {
    let key = TestKey::generate();
    let other = TestKey::generate();
    let (manifest, signature) = offer(&key, NEWER);

    // Signed by another key.
    let err = verify_offer(&other.public(), &manifest, &signature, RUNNING, &target());
    assert!(matches!(err, Err(UpdateError::BadSignature)));

    // One byte of the manifest changed after signing (a swapped checksum).
    let mut tampered = manifest.clone();
    let at = tampered.len() - 5;
    tampered[at] ^= 1;
    let err = verify_offer(&key.public(), &tampered, &signature, RUNNING, &target());
    assert!(matches!(err, Err(UpdateError::BadSignature)));

    // A signature over the bare manifest, without the update context.
    use aws_lc_rs::signature::KeyPair as _;
    let pkcs8 =
        aws_lc_rs::signature::Ed25519KeyPair::generate_pkcs8(&aws_lc_rs::rand::SystemRandom::new())
            .expect("key");
    let raw = aws_lc_rs::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("key");
    let public = UpdateKey::from_bytes(raw.public_key().as_ref().try_into().expect("32"));
    use base64::Engine as _;
    let bare = base64::engine::general_purpose::STANDARD.encode(raw.sign(&manifest).as_ref());
    let err = verify_offer(&public, &manifest, bare.as_bytes(), RUNNING, &target());
    assert!(matches!(err, Err(UpdateError::BadSignature)));

    // Garbage, empty, truncated.
    for sig in [
        &b""[..],
        b"not base64 !!",
        &signature[..signature.len() / 2],
    ] {
        let err = verify_offer(&key.public(), &manifest, sig, RUNNING, &target());
        assert!(matches!(err, Err(UpdateError::BadSignature)), "{sig:?}");
    }
}

#[test]
fn older_or_equal_signed_releases_are_not_offered() {
    let key = TestKey::generate();
    for version in [OLDER, RUNNING] {
        let (manifest, signature) = offer(&key, version);
        let result = verify_offer(&key.public(), &manifest, &signature, RUNNING, &target());
        assert!(matches!(result, Ok(None)), "{version}: {result:?}");
    }
}

#[test]
fn signed_but_unusable_manifests_are_refused() {
    let key = TestKey::generate();
    let sign = |m: serde_json::Value| {
        let bytes = serde_json::to_vec(&m).expect("json");
        let sig = key.sign(&bytes);
        verify_offer(&key.public(), &bytes, &sig, RUNNING, &target())
    };
    let asset = |file: &str, sha: &str| serde_json::json!([{ "target": target(), "file": file, "sha256": sha }]);
    let sha = "a".repeat(64);
    let r = sign(
        serde_json::json!({"product": "other-app", "version": NEWER, "assets": asset("x.tar.gz", &sha)}),
    );
    assert!(matches!(r, Err(UpdateError::WrongProduct { .. })));
    let r = sign(
        serde_json::json!({"product": "aitvarasd", "version": NEWER, "assets": asset("../../etc/passwd", &sha)}),
    );
    assert!(matches!(r, Err(UpdateError::Manifest(_))));
    let r = sign(
        serde_json::json!({"product": "aitvarasd", "version": NEWER, "assets": asset("x.tar.gz", "short")}),
    );
    assert!(matches!(r, Err(UpdateError::Manifest(_))));
    let r = sign(serde_json::json!({"product": "aitvarasd", "version": NEWER, "assets": []}));
    assert!(matches!(r, Err(UpdateError::NoAsset(_))));
    let r =
        sign(serde_json::json!({"product": "aitvarasd", "version": "not-a-version", "assets": []}));
    assert!(matches!(r, Err(UpdateError::Manifest(_))));
}

#[tokio::test]
async fn a_good_update_replaces_the_binary_and_keeps_the_previous_one() {
    let key = TestKey::generate();
    let feed = FeedServer::start();
    feed.publish(&key, NEWER, good_archive(NEWER));
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let old = std::fs::read(&exe).expect("read");

    let client = update::http_client(&feed.feed()).expect("client");
    let release = update::check(&client, &feed.feed(), &key.public(), RUNNING)
        .await
        .expect("check")
        .expect("newer");
    update::install(&client, &feed.feed(), &release, &exe)
        .await
        .expect("install");
    assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(NEWER));
    assert_eq!(
        std::fs::read(dir.path().join("bin/aitvarasd.previous")).expect("prev"),
        old
    );
    // The sandbox helper agents run in comes with it.
    assert_eq!(
        std::fs::read(dir.path().join("bin/aitvaras-sandbox")).expect("helper"),
        fake_helper(NEWER)
    );
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
}

#[test]
fn an_older_install_without_a_helper_gets_one() {
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    std::fs::remove_file(dir.path().join("bin/aitvaras-sandbox")).expect("rm");
    let path = dir.path().join("a.tar.gz");
    std::fs::write(&path, good_archive(NEWER)).expect("write");
    update::install_archive(&path, NEWER, &exe).expect("install");
    assert_eq!(
        std::fs::read(dir.path().join("bin/aitvaras-sandbox")).expect("helper"),
        fake_helper(NEWER)
    );
}

#[test]
fn if_the_binary_cant_be_swapped_the_old_helper_comes_back() {
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let helper = dir.path().join("bin/aitvaras-sandbox");
    let before = std::fs::read(&helper).expect("read");
    let path = dir.path().join("a.tar.gz");
    // It answers the check and is gone when its turn to be swapped comes.
    let gone = format!("#!/bin/sh\nrm -- \"$0\"\necho {NEWER}\n").into_bytes();
    let entries = vec![
        Entry::File(ARCHIVE_BINARY, gone),
        Entry::File(ARCHIVE_HELPER, fake_helper(NEWER)),
    ];
    std::fs::write(&path, archive(entries)).expect("write");
    update::install_archive(&path, NEWER, &exe).expect_err("nothing to swap in");
    assert_eq!(std::fs::read(&helper).expect("read"), before);
    assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(RUNNING));
}

#[tokio::test]
async fn a_tampered_archive_installs_nothing() {
    let key = TestKey::generate();
    let feed = FeedServer::start();
    feed.publish(&key, NEWER, good_archive(NEWER));
    // The archive is swapped after signing; the manifest still names the
    // original checksum.
    feed.put(
        &format!("download/v{NEWER}/{}", file_name(NEWER)),
        archive(vec![Entry::File(
            ARCHIVE_BINARY,
            fake_binary(NEWER).repeat(2),
        )]),
    );
    assert_untouched_after(&key, &feed, |e| matches!(e, UpdateError::ChecksumMismatch)).await;
}

#[tokio::test]
async fn an_interrupted_download_installs_nothing_and_leaves_no_files() {
    let key = TestKey::generate();
    let feed = FeedServer::start();
    let archive = good_archive(NEWER);
    feed.publish(&key, NEWER, archive.clone());
    feed.put_cut(&format!("download/v{NEWER}/{}", file_name(NEWER)), archive);
    assert_untouched_after(&key, &feed, |e| {
        matches!(e, UpdateError::Download(_) | UpdateError::ChecksumMismatch)
    })
    .await;
}

#[test]
fn files_of_an_install_cut_off_by_a_crash_are_removed_on_the_next_start() {
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let before = std::fs::read(&exe).expect("read");
    std::fs::write(
        dir.path().join("bin/aitvarasd.update-new"),
        b"half a binary",
    )
    .expect("w");
    std::fs::write(dir.path().join("bin/aitvarasd.update-download"), b"half").expect("w");
    assert_eq!(clean_leftovers(&exe), 2);
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    assert_eq!(std::fs::read(&exe).expect("read"), before);
    assert_eq!(clean_leftovers(&exe), 0);
}

#[test]
fn traversal_entries_in_the_archive_write_nothing_outside() {
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let archive_path = dir.path().join("a.tar.gz");
    std::fs::write(
        &archive_path,
        archive(vec![
            Entry::RawName("../../escaped", b"pwned".to_vec()),
            Entry::RawName("/tmp/aitvarasd-test-absolute", b"pwned".to_vec()),
            Entry::RawName("bin/../../escaped2", b"pwned".to_vec()),
            Entry::File(ARCHIVE_BINARY, fake_binary(NEWER)),
            Entry::File(ARCHIVE_HELPER, fake_helper(NEWER)),
        ]),
    )
    .expect("write");
    update::install_archive(&archive_path, NEWER, &exe).expect("install");
    assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(NEWER));
    for p in [
        dir.path().join("../escaped"),
        dir.path().join("escaped"),
        dir.path().join("escaped2"),
        dir.path().join("../escaped2"),
        std::path::PathBuf::from("/tmp/aitvarasd-test-absolute"),
    ] {
        assert!(!p.exists(), "{} was written", p.display());
    }
}

#[test]
fn hostile_or_broken_archives_leave_the_binary_alone() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        // The binary is a link to something else on the system.
        (
            "symlink",
            archive(vec![Entry::Symlink(ARCHIVE_BINARY, "/bin/sh")]),
        ),
        // Two binaries: which one was checked?
        (
            "twice",
            archive(vec![
                Entry::File(ARCHIVE_BINARY, fake_binary(NEWER)),
                Entry::File(ARCHIVE_BINARY, fake_binary(NEWER)),
            ]),
        ),
        (
            "missing",
            archive(vec![Entry::File("bin/other", fake_binary(NEWER))]),
        ),
        // Signed and complete, but the binary isn't the signed version.
        (
            "wrong version",
            archive(vec![
                Entry::File(ARCHIVE_BINARY, fake_binary("1.2.3")),
                Entry::File(ARCHIVE_HELPER, fake_helper(NEWER)),
            ]),
        ),
        // The server without the sandbox its agents need.
        (
            "helper missing",
            archive(vec![Entry::File(ARCHIVE_BINARY, fake_binary(NEWER))]),
        ),
        (
            "helper symlink",
            archive(vec![
                Entry::File(ARCHIVE_BINARY, fake_binary(NEWER)),
                Entry::Symlink(ARCHIVE_HELPER, "/bin/sh"),
            ]),
        ),
        // A helper from another release.
        (
            "helper wrong version",
            archive(vec![
                Entry::File(ARCHIVE_BINARY, fake_binary(NEWER)),
                Entry::File(ARCHIVE_HELPER, fake_helper("1.2.3")),
            ]),
        ),
        ("not gzip", b"definitely not a tarball".to_vec()),
    ];
    for (name, bytes) in cases {
        let dir = tempfile::tempdir().expect("dir");
        let exe = installed(dir.path(), RUNNING);
        let before = std::fs::read(&exe).expect("read");
        let helper = dir.path().join("bin/aitvaras-sandbox");
        let helper_before = std::fs::read(&helper).expect("read");
        let path = dir.path().join("a.tar.gz");
        std::fs::write(&path, bytes).expect("write");
        let err = update::install_archive(&path, NEWER, &exe).expect_err(name);
        // Each case must fail at its own check, not only at a later one.
        let expected = match name {
            "symlink" => {
                matches!(&err, UpdateError::Archive(m) if m.contains("not a regular file"))
            }
            "twice" => matches!(&err, UpdateError::Archive(m) if m.contains("twice")),
            "missing" => matches!(&err, UpdateError::Archive(m) if m.contains("no bin/aitvarasd")),
            "wrong version" | "helper wrong version" => matches!(err, UpdateError::NewBinary(_)),
            "helper missing" => {
                matches!(&err, UpdateError::Archive(m) if m.contains("no bin/aitvaras-sandbox"))
            }
            "helper symlink" => {
                matches!(&err, UpdateError::Archive(m) if m.contains("not a regular file"))
            }
            _ => matches!(err, UpdateError::Archive(_)),
        };
        assert!(expected, "{name}: {err}");
        assert_eq!(std::fs::read(&exe).expect("read"), before, "{name}");
        assert_eq!(
            std::fs::read(&helper).expect("read"),
            helper_before,
            "{name}"
        );
        assert!(
            !dir.path().join("bin/aitvarasd.previous").exists(),
            "{name}"
        );
        assert_eq!(leftovers(dir.path()), Vec::<String>::new(), "{name}");
    }
}

#[tokio::test]
async fn the_update_tool_refuses_a_downgrade_and_without_a_key() {
    let key = TestKey::generate();
    let feed = FeedServer::start();
    feed.publish(&key, OLDER, good_archive(OLDER));
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let before = std::fs::read(&exe).expect("read");

    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let updater = Updater::new(
        InstallKind::Archive,
        Some(key.public()),
        feed.feed(),
        exe.clone(),
        tx,
    );
    let tool = UpdateTool::new(updater);
    let err = tool
        .run(serde_json::json!({}))
        .await
        .expect_err("downgrade");
    assert!(err.to_string().contains("not newer"), "{err}");
    assert!(rx.try_recv().is_err(), "no restart");

    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let keyless = UpdateTool::new(Updater::new(
        InstallKind::Archive,
        None,
        feed.feed(),
        exe.clone(),
        tx,
    ));
    let err = keyless
        .run(serde_json::json!({}))
        .await
        .expect_err("no key");
    assert!(err.to_string().contains("no update key"), "{err}");
    assert_eq!(std::fs::read(&exe).expect("read"), before);
}

#[tokio::test]
async fn packaged_installs_only_report_the_command() {
    let key = TestKey::generate();
    let feed = FeedServer::start();
    feed.publish(&key, NEWER, good_archive(NEWER));
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let before = std::fs::read(&exe).expect("read");
    for kind in [InstallKind::Deb, InstallKind::Container] {
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let updater = Updater::new(kind, Some(key.public()), feed.feed(), exe.clone(), tx);
        updater.check().await.expect("check");
        let status = updater.status();
        assert!(
            matches!(&status, aitvaras_peer::UpdateStatus::AvailableManual { version, .. } if version == NEWER),
            "{status:?}"
        );
        let err = UpdateTool::new(updater.clone())
            .run(serde_json::json!({}))
            .await
            .expect_err("manual");
        assert!(err.to_string().contains("outside Aitvaras"), "{err}");
    }
    assert_eq!(std::fs::read(&exe).expect("read"), before);
    // No archive was ever downloaded.
    assert!(feed.hits().iter().all(|h| !h.starts_with("download/")));
}

#[tokio::test]
async fn the_update_tool_installs_and_asks_for_a_restart() {
    let key = TestKey::generate();
    let feed = FeedServer::start();
    feed.publish(&key, NEWER, good_archive(NEWER));
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let updater = Updater::new(
        InstallKind::Archive,
        Some(key.public()),
        feed.feed(),
        exe.clone(),
        tx,
    );
    let out = UpdateTool::new(Arc::clone(&updater))
        .run(serde_json::json!({}))
        .await
        .expect("update");
    assert!(out.summary.contains(NEWER));
    assert_eq!(rx.try_recv().ok(), Some(Restart::Now), "restart requested");
    assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(NEWER));
}

async fn assert_untouched_after(
    key: &TestKey,
    feed: &FeedServer,
    expected: impl Fn(&UpdateError) -> bool,
) {
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let before = std::fs::read(&exe).expect("read");
    let client = update::http_client(&feed.feed()).expect("client");
    let release = update::check(&client, &feed.feed(), &key.public(), RUNNING)
        .await
        .expect("check")
        .expect("offer");
    let err = update::install(&client, &feed.feed(), &release, &exe)
        .await
        .expect_err("must fail");
    assert!(expected(&err), "{err}");
    assert_eq!(std::fs::read(&exe).expect("read"), before);
    assert!(!dir.path().join("bin/aitvarasd.previous").exists());
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
}

/// Files next to the binary other than itself.
fn leftovers(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("bin"))
        .expect("dir")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            ![
                "aitvarasd",
                "aitvarasd.previous",
                "aitvaras-sandbox",
                "aitvaras-sandbox.previous",
            ]
            .contains(&n.as_str())
        })
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn two_approved_updates_install_once_and_never_clobber_each_other() {
    let key = TestKey::generate();
    let feed = FeedServer::start();
    feed.publish(&key, NEWER, good_archive(NEWER));
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let (tx, _rx) = tokio::sync::mpsc::channel(2);
    let updater = Updater::new(
        InstallKind::Archive,
        Some(key.public()),
        feed.feed(),
        exe.clone(),
        tx,
    );
    let a = UpdateTool::new(Arc::clone(&updater));
    let b = UpdateTool::new(Arc::clone(&updater));
    let (ra, rb) = tokio::join!(a.run(serde_json::json!({})), b.run(serde_json::json!({})));
    assert_eq!(
        [ra.is_ok(), rb.is_ok()].iter().filter(|ok| **ok).count(),
        1,
        "{ra:?} {rb:?}"
    );
    let err = ra.err().or(rb.err()).expect("one failed");
    assert!(err.to_string().contains("already"), "{err}");
    // A later approval before the restart doesn't install again.
    let err = a.run(serde_json::json!({})).await.expect_err("again");
    assert!(err.to_string().contains("already"), "{err}");
    assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(NEWER));
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    let downloads = feed
        .hits()
        .iter()
        .filter(|h| h.starts_with("download/"))
        .count();
    assert_eq!(downloads, 1);
}

/// "Update on its own" (D32): off, a check only looks; on, it installs and
/// asks for a restart once no chat works. A device kept at its version
/// doesn't even look.
#[tokio::test]
async fn the_background_check_does_what_the_user_set() {
    use aitvaras_model::settings::id;
    use aitvaras_viewmodels::{AgentSource, Core, CoreConfig};
    let key = TestKey::generate();
    let feed = FeedServer::start();
    feed.publish(&key, NEWER, good_archive(NEWER));
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let before = std::fs::read(&exe).expect("read");
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.agents = AgentSource::Disabled;
    let core = Core::open(config, aitvaras_testkit::RecordingNotifier::new())
        .await
        .expect("core");
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    // It lacks its Pi, but the newer release brings one: only that is fetched.
    let updater = Updater::of_version(
        InstallKind::Archive,
        Some(key.public()),
        feed.feed(),
        exe.clone(),
        tx,
        OLDER,
    );
    let look = async || {
        let tool = UpdateTool::new(updater.clone());
        aitvarasd::daemon::look_for_update(&updater, &core, tool).await;
    };
    let set = async |setting: &str, on: &str| {
        let done = core.set_setting(setting, None, Some(on), None).await;
        done.expect("set");
    };
    set(id::UPDATES_KEEP_VERSION, "true").await;
    set(id::UPDATES_AUTOMATIC, "true").await;
    look().await;
    assert!(feed.hits().is_empty(), "kept at its version");

    set(id::UPDATES_KEEP_VERSION, "false").await;
    set(id::UPDATES_AUTOMATIC, "false").await;
    look().await;
    assert!(!feed.hits().is_empty(), "it looked");
    assert!(rx.try_recv().is_err());
    assert_eq!(std::fs::read(&exe).expect("read"), before);

    set(id::UPDATES_AUTOMATIC, "true").await;
    look().await;
    assert_eq!(rx.try_recv().ok(), Some(Restart::WhenIdle));
    assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(NEWER));
    core.shutdown().await;
    let db = rusqlite::Connection::open(dir.path().join("core.sqlite")).expect("db");
    let count = "SELECT count(*) FROM activity WHERE tool = 'device.update'";
    let logged: i64 = db.query_row(count, [], |row| row.get(0)).expect("count");
    assert_eq!(logged, 1, "the update alone");
}

/// Files of a stand-in Pi, below its folder in the archive.
fn pi_entries(version: &str) -> Vec<Entry> {
    let path = |file: &str| -> &'static str {
        Box::leak(format!("lib/aitvarasd/pi-{version}/{file}").into_boxed_str())
    };
    vec![
        Entry::File(path("pi"), b"#!/bin/sh\necho pi\n".to_vec()),
        Entry::File(path("package.json"), b"{}".to_vec()),
        Entry::File(path("theme/dark.json"), b"{}".to_vec()),
    ]
}

fn binaries() -> Vec<Entry> {
    vec![
        Entry::File(ARCHIVE_BINARY, fake_binary(NEWER)),
        Entry::File(ARCHIVE_HELPER, fake_helper(NEWER)),
    ]
}

/// What is in the server's library folder.
fn library(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("lib/aitvarasd"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The new version brings its own Pi in a folder of its own, so the old
/// server keeps finding the old one until the restart, which cleans up.
#[test]
fn an_update_brings_its_pi_and_the_next_start_removes_the_old_one() {
    use aitvaras_agents::pi_release::{bundled_with, folder_name, version};
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let own = dir
        .path()
        .join("lib/aitvarasd")
        .join(folder_name(version()));
    std::fs::create_dir_all(&own).expect("dir");
    std::fs::write(own.join("pi"), "old").expect("write");
    let path = dir.path().join("a.tar.gz");
    let mut entries = binaries();
    entries.extend(pi_entries("99.0.0"));
    std::fs::write(&path, archive(entries)).expect("write");
    update::install_archive(&path, NEWER, &exe).expect("install");
    assert_eq!(
        library(dir.path()),
        [folder_name(version()), "pi-99.0.0".into()]
    );
    let new = dir.path().join("lib/aitvarasd/pi-99.0.0");
    assert!(new.join("theme/dark.json").is_file());
    let answer = std::process::Command::new(new.join("pi")).output();
    assert_eq!(answer.expect("it runs").stdout, b"pi\n");

    // This program's own version stays, also as a start after a crash.
    std::fs::create_dir(dir.path().join("lib/aitvarasd/.pi.update-new")).expect("dir");
    assert_eq!(clean_leftovers(&exe), 2);
    assert_eq!(library(dir.path()), [folder_name(version())]);
    assert_eq!(bundled_with(&exe), None, "this one can't be started");
}

#[test]
fn a_pi_that_leads_elsewhere_installs_nothing() {
    let raw = |path: &'static str| Entry::RawName(path, b"pwned".to_vec());
    let cases: Vec<(&str, Vec<Entry>)> = vec![
        ("up", vec![raw("lib/aitvarasd/pi-9.0.0/../../../escaped")]),
        (
            "in the middle",
            vec![raw("lib/aitvarasd/pi-9.0.0/a/../../b")],
        ),
        ("version", vec![raw("lib/aitvarasd/pi-../escaped")]),
        ("no version", vec![raw("lib/aitvarasd/pi-x/pi")]),
        ("absolute", vec![raw("lib/aitvarasd/pi-9.0.0//tmp/escaped")]),
        (
            "link",
            vec![Entry::Symlink("lib/aitvarasd/pi-9.0.0/pi", "/bin/sh")],
        ),
        (
            "linked folder",
            vec![
                Entry::Symlink("lib/aitvarasd/pi-9.0.0/theme", "../../../bin"),
                raw("lib/aitvarasd/pi-9.0.0/theme/aitvarasd"),
            ],
        ),
        ("twice", {
            let mut twice = pi_entries("9.0.0");
            twice.extend(pi_entries("9.0.0"));
            twice
        }),
        ("two", {
            let mut two = pi_entries("9.0.0");
            two.extend(pi_entries("9.0.1"));
            two
        }),
        (
            "no program",
            vec![raw("lib/aitvarasd/pi-9.0.0/package.json")],
        ),
    ];
    for (name, extra) in cases {
        let dir = tempfile::tempdir().expect("dir");
        let exe = installed(dir.path(), RUNNING);
        let path = dir.path().join("a.tar.gz");
        let mut entries = binaries();
        entries.extend(extra);
        std::fs::write(&path, archive(entries)).expect("write");
        let err = update::install_archive(&path, NEWER, &exe).expect_err(name);
        assert!(matches!(err, UpdateError::Archive(_)), "{name}: {err}");
        assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(RUNNING));
        assert_eq!(leftovers(dir.path()), Vec::<String>::new(), "{name}");
        assert_eq!(library(dir.path()), Vec::<String>::new(), "{name}");
        assert!(!dir.path().join("escaped").exists(), "{name}");
    }
}

/// 0.2.0 updates only the two programs. The new version then adds its Pi
/// from its own signed release, and from no other one.
#[tokio::test]
async fn a_server_updated_without_pi_adds_it_from_its_own_release() {
    use aitvaras_agents::pi_release::{bundled_with, version};
    const OWN: &str = NEWER;
    let with_pi = |pi: &str| {
        let mut entries = binaries();
        entries.extend(pi_entries(pi));
        archive(entries)
    };
    // The release of version `says`, offered at the running version's place.
    let publish = |feed: &FeedServer, key: &TestKey, says: &str, archive: Vec<u8>| {
        let manifest = manifest(says, &archive);
        feed.put(
            &format!("download/v{OWN}/{SIGNATURE_NAME}"),
            key.sign(&manifest),
        );
        feed.put(&format!("download/v{OWN}/{MANIFEST_NAME}"), manifest);
        feed.put(&format!("download/v{OWN}/{}", file_name(says)), archive);
    };
    let (key, foreign) = (TestKey::generate(), TestKey::generate());
    let feed = FeedServer::start();
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let updater = |kind, version| {
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        Updater::of_version(
            kind,
            Some(key.public()),
            feed.feed(),
            exe.clone(),
            tx,
            version,
        )
    };
    // A build between releases has none of its own to ask for.
    let unreleased = updater(InstallKind::Archive, "9.0.0+7").complete().await;
    assert!(!unreleased.expect("nothing to do"));
    assert_eq!(feed.hits().len(), 0);
    let archive_install = updater(InstallKind::Archive, OWN);

    publish(&feed, &foreign, OWN, with_pi(version()));
    let err = archive_install.complete().await.expect_err("foreign key");
    assert!(matches!(err, UpdateError::BadSignature), "{err}");
    publish(&feed, &key, OLDER, with_pi(version()));
    let err = archive_install.complete().await.expect_err("replay");
    assert!(matches!(err, UpdateError::Manifest(_)), "{err}");
    publish(&feed, &key, OWN, with_pi("9.0.0"));
    let err = archive_install.complete().await.expect_err("another Pi");
    assert!(matches!(err, UpdateError::Archive(_)), "{err}");
    publish(&feed, &key, OWN, with_pi(version()));
    feed.put(
        &format!("download/v{OWN}/{}", file_name(OWN)),
        with_pi("9.0.0"),
    );
    let err = archive_install.complete().await.expect_err("swapped");
    assert!(matches!(err, UpdateError::ChecksumMismatch), "{err}");
    assert_eq!(library(dir.path()), Vec::<String>::new());

    publish(&feed, &key, OWN, with_pi(version()));
    let packaged = updater(InstallKind::Deb, OWN).complete().await;
    assert!(!packaged.expect("the package manager's business"));
    assert!(archive_install.complete().await.expect("added"));
    assert!(bundled_with(&exe).is_some());
    assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(RUNNING));
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    let asked = feed.hits().len();
    assert!(!archive_install.complete().await.expect("there already"));
    assert_eq!(feed.hits().len(), asked);
}

/// Pi is only added on the user's standing yes, and the activity log says
/// so. A mere check, or a device kept at its version, installs nothing.
#[tokio::test]
async fn a_missing_pi_is_added_only_where_updates_install_on_their_own() {
    use aitvaras_agents::pi_release::{bundled_with, version};
    use aitvaras_model::settings::id;
    use aitvaras_viewmodels::{AgentSource, Core, CoreConfig};
    let key = TestKey::generate();
    let feed = FeedServer::start();
    let mut entries = binaries();
    entries.extend(pi_entries(version()));
    let archive = archive(entries);
    feed.publish(&key, NEWER, archive.clone());
    let own = manifest(NEWER, &archive);
    let at = |name: &str| format!("download/v{NEWER}/{name}");
    feed.put(&at(SIGNATURE_NAME), key.sign(&own));
    feed.put(&at(MANIFEST_NAME), own);
    feed.put(&at(&file_name(NEWER)), archive.clone());
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.agents = AgentSource::Disabled;
    let core = Core::open(config, aitvaras_testkit::RecordingNotifier::new())
        .await
        .expect("core");
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let updater = Updater::of_version(
        InstallKind::Archive,
        Some(key.public()),
        feed.feed(),
        exe.clone(),
        tx,
        NEWER,
    );
    let logged = || {
        let db = rusqlite::Connection::open(dir.path().join("core.sqlite")).expect("db");
        let count = "SELECT count(*) FROM activity WHERE tool = 'device.update'";
        db.query_row(count, [], |row| row.get::<_, i64>(0))
            .expect("count")
    };
    for (automatic, keep) in [("false", "false"), ("true", "true"), ("true", "false")] {
        for (setting, on) in [
            (id::UPDATES_AUTOMATIC, automatic),
            (id::UPDATES_KEEP_VERSION, keep),
        ] {
            let done = core.set_setting(setting, None, Some(on), None).await;
            done.expect("set");
        }
        let tool = UpdateTool::new(updater.clone());
        aitvarasd::daemon::look_for_update(&updater, &core, tool).await;
        let wanted = automatic == "true" && keep == "false";
        assert_eq!(bundled_with(&exe).is_some(), wanted, "{automatic} {keep}");
        assert_eq!(logged(), i64::from(wanted), "{automatic} {keep}");
    }

    // A download that breaks off is tried again at the next check.
    std::fs::remove_dir_all(dir.path().join("lib")).expect("remove");
    feed.put_cut(&at(&file_name(NEWER)), archive.clone());
    let tool = UpdateTool::new(updater.clone());
    aitvarasd::daemon::look_for_update(&updater, &core, tool).await;
    assert_eq!((bundled_with(&exe), logged()), (None, 2));
    feed.put(&at(&file_name(NEWER)), archive);
    let tool = UpdateTool::new(updater.clone());
    aitvarasd::daemon::look_for_update(&updater, &core, tool).await;
    assert!(bundled_with(&exe).is_some());

    // Where Pi can't be put in place, it is tried once, not at every check.
    std::fs::remove_dir_all(dir.path().join("lib")).expect("remove");
    std::fs::write(dir.path().join("lib"), "in the way").expect("write");
    for _ in 0..2 {
        let tool = UpdateTool::new(updater.clone());
        aitvarasd::daemon::look_for_update(&updater, &core, tool).await;
        assert_eq!(logged(), 4);
    }
    core.shutdown().await;
}

/// Pi is the last step that needs room: when the old binary can't be kept,
/// no Pi was put in place that would fill the disk for the next try.
#[test]
fn pi_goes_in_after_the_old_binaries_are_kept() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    let path = dir.path().join("a.tar.gz");
    let mut entries = binaries();
    entries.extend(pi_entries("9.0.0"));
    std::fs::write(&path, archive(entries)).expect("write");
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let result = update::install_archive(&path, NEWER, &exe);
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    result.expect_err("can't be read");
    assert_eq!(library(dir.path()), Vec::<String>::new());
    assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(RUNNING));
}

/// No room for Pi, or something in its way: the server still updates.
#[tokio::test]
async fn an_update_goes_on_when_pi_cant_be_put_in() {
    use aitvaras_viewmodels::{AgentSource, Core, CoreConfig};
    let dir = tempfile::tempdir().expect("dir");
    let exe = installed(dir.path(), RUNNING);
    std::fs::write(dir.path().join("lib"), "in the way").expect("write");
    let path = dir.path().join("a.tar.gz");
    let mut entries = binaries();
    entries.extend(pi_entries("9.0.0"));
    std::fs::write(&path, archive(entries)).expect("write");
    let without_pi = update::install_archive(&path, NEWER, &exe).expect("it updates");
    assert!(without_pi.is_some(), "it says that Pi is missing");
    assert_eq!(std::fs::read(&exe).expect("read"), fake_binary(NEWER));
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());

    // The user finds it in the activity log.
    std::fs::write(&exe, fake_binary(RUNNING)).expect("write");
    let key = TestKey::generate();
    let feed = FeedServer::start();
    let mut entries = binaries();
    entries.extend(pi_entries("9.0.0"));
    feed.publish(&key, NEWER, archive(entries));
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.agents = AgentSource::Disabled;
    let core = Core::open(config, aitvaras_testkit::RecordingNotifier::new())
        .await
        .expect("core");
    let setting = aitvaras_model::settings::id::UPDATES_AUTOMATIC;
    let done = core.set_setting(setting, None, Some("true"), None).await;
    done.expect("set");
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let updater = Updater::new(
        InstallKind::Archive,
        Some(key.public()),
        feed.feed(),
        exe,
        tx,
    );
    let updated = core.update_on_its_own(UpdateTool::new(updater)).await;
    assert!(updated.expect("it updates"));
    core.shutdown().await;
    let db = rusqlite::Connection::open(dir.path().join("core.sqlite")).expect("db");
    let query = "SELECT detail FROM activity WHERE tool = 'device.update'";
    let detail: String = db.query_row(query, [], |row| row.get(0)).expect("logged");
    assert!(detail.contains("Pi for local models"), "{detail}");
}
