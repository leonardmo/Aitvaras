//! Pictures of a chat on another device (chat.md): they come over on request,
//! and the attacks on that path fail.
#![allow(clippy::unwrap_used)]

mod approving;
mod common;
mod elsewhere;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

use aitvaras_store::activity;
use aitvaras_viewmodels::markdown::{ImageSource, MdBlockKind};
use aitvaras_viewmodels::{DeviceRole, TranscriptItem, WindowRequest};
use common::chat::{TranscriptMirror, png};
use elsewhere::{Devices, Peer, add_chat, devices, peer, raw, send_again};
use serde_json::{Value, json};

async fn setup(answers: &[&str]) -> Devices {
    let answers: Vec<String> = answers.iter().map(|&answer| answer.into()).collect();
    devices(&answers).await
}

fn site(s: &Devices) -> PathBuf {
    s.server.dir.path().join("site")
}

/// The pictures of the chat as the Mac's app has them.
async fn pictures(s: &Devices) -> Vec<ImageSource> {
    let mirror = TranscriptMirror::new();
    let tail = WindowRequest::Tail { rows: 50 };
    let _screen = s
        .remote()
        .subscribe_transcript(&s.chat, tail, mirror.clone());
    mirror
        .deliveries
        .until(|| !mirror.window().rows.is_empty())
        .await;
    let blocks = mirror
        .window()
        .rows
        .into_iter()
        .flat_map(|row| match row.item {
            TranscriptItem::Assistant { answer, .. } => answer.blocks,
            _ => Vec::new(),
        });
    blocks
        .filter_map(|block| match block.kind {
            MdBlockKind::Image { source, .. } => Some(source),
            _ => None,
        })
        .collect()
}

fn logged(peer: &Peer, tool: &str) -> usize {
    let entries = peer
        .core
        .store()
        .read(|conn| activity::range(conn, 1, 1000))
        .unwrap();
    entries.iter().filter(|entry| entry.tool == tool).count()
}

fn act(action: Value) -> Value {
    json!({ "type": "action", "action": action })
}

fn open(chat: &str, seq: u64, reference: &str) -> Value {
    act(json!({ "type": "openPicture", "chat": chat, "seq": seq, "reference": reference }))
}

fn piece(lease: &Value) -> Value {
    act(json!({ "type": "projectFileChunk", "lease": lease["lease"], "offset": 0 }))
}

/// Whether the answer gives anything out.
fn gives(answer: &Option<Value>) -> bool {
    answer
        .as_ref()
        .is_some_and(|answer| answer["type"] == "projectFile" || answer["type"] == "chunk")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_comes_over_and_stays() {
    let s = setup(&["![a](out/a.png)\n\n![b](big.png)"]).await;
    std::fs::create_dir(site(&s).join("out")).unwrap();
    let small = png(640, 480);
    std::fs::write(site(&s).join("out/a.png"), &small).unwrap();
    let mut big = png(3000, 2000);
    big.resize(3 * 1024 * 1024, 7);
    std::fs::write(site(&s).join("big.png"), &big).unwrap();

    let shown = pictures(&s).await;
    let mut got = Vec::new();
    for (source, size, is_small) in [
        (&shown[0], (640, 480), true),
        (&shown[1], (3000, 2000), false),
    ] {
        let ImageSource::Elsewhere {
            reference,
            width,
            height,
            version,
            small,
            ..
        } = source
        else {
            panic!("{source:?}");
        };
        assert_eq!(((*width, *height), *small), (size, is_small));
        let remote = s.remote();
        let path = remote
            .open_picture(&s.chat, 1, reference, version, !*small)
            .await
            .unwrap();
        // The same again is the same copy.
        let again = remote
            .open_picture(&s.chat, 1, reference, version, !*small)
            .await;
        assert_eq!(again.unwrap(), path);
        got.push(path);
    }
    assert_eq!(std::fs::read(&got[0]).unwrap(), small);
    assert_eq!(std::fs::read(&got[1]).unwrap(), big);
    assert!(got[0].ends_with("/a.png"), "{got:?}");
    assert!(PathBuf::from(&got[0]).starts_with(s.mac.dir.path()));
    let mode = std::fs::metadata(&got[0]).unwrap().permissions().mode();
    assert_eq!(mode & 0o222, 0);
    assert_eq!(logged(&s.server, "chat.picture.share"), 2);
    assert_eq!(logged(&s.mac, "chat.picture.view"), 2);

    // Another picture under the same name is another one.
    std::fs::write(site(&s).join("out/a.png"), png(20, 10)).unwrap();
    let ImageSource::Elsewhere { version, width, .. } = &pictures(&s).await[0] else {
        panic!()
    };
    assert_eq!(*width, 20);
    let remote = s.remote();
    let path = remote.open_picture(&s.chat, 1, "out/a.png", version, false);
    assert_eq!(std::fs::read(path.await.unwrap()).unwrap(), png(20, 10));
}

/// The row decides, not the device that asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_picture_the_row_shows_is_given_out() {
    let s = setup(&[
        "![a](a.png)",
        "No picture, only `b.png` and ![c](https://example.org/c.png)",
        "![up](../secret.png)\n\n![link](link.png)\n\n![text](notes.png)\n\n![folder](sub)",
    ])
    .await;
    let secret = s.server.dir.path().join("secret.png");
    let absolute = secret.to_string_lossy().into_owned();
    for file in [&site(&s).join("a.png"), &site(&s).join("b.png"), &secret] {
        std::fs::write(file, png(4, 4)).unwrap();
    }
    symlink(&secret, site(&s).join("link.png")).unwrap();
    std::fs::write(site(&s).join("notes.png"), "a password").unwrap();
    std::fs::create_dir(site(&s).join("sub")).unwrap();
    let outside = add_chat(&s.server, &[format!("![a]({absolute})")]).await;

    let asked = raw(&s.mac, &s.server, open(&s.chat, 1, "a.png")).await;
    assert!(gives(&asked), "{asked:?}");
    let mut wrong = vec![
        (outside, 1, absolute.clone()),
        ("nonsense".into(), 1, "a.png".into()),
        (uuid::Uuid::nil().to_string(), 1, "a.png".into()),
    ];
    for (seq, reference) in [
        (0, "a.png"),
        (2, "a.png"),
        (3, "a.png"),
        (99, "a.png"),
        (u64::MAX, "a.png"),
        (1, "b.png"),
        (2, "b.png"),
        (2, "https://example.org/c.png"),
        (1, "./a.png"),
        (1, "../secret.png"),
        (1, ""),
        (1, &absolute),
        (3, "../secret.png"),
        (3, "link.png"),
        (3, "notes.png"),
        (3, "sub"),
        (3, &absolute),
    ] {
        wrong.push((s.chat.clone(), seq, reference.to_owned()));
    }
    for (chat, seq, reference) in wrong {
        let answer = raw(&s.mac, &s.server, open(&chat, seq, &reference)).await;
        assert!(!gives(&answer), "{seq} {reference}: {answer:?}");
        assert!(!format!("{answer:?}").contains(&*s.server.dir.path().to_string_lossy()));
        let opened = s
            .remote()
            .open_picture(&chat, seq, &reference, "1", true)
            .await;
        assert!(opened.is_err(), "{seq} {reference}: {opened:?}");
    }
    assert_eq!(logged(&s.server, "chat.picture.share"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_device_that_may_use_this_one_gets_a_picture() {
    let s = setup(&["![a](a.png)"]).await;
    std::fs::write(site(&s).join("a.png"), png(4, 4)).unwrap();
    let ask = open(&s.chat, 1, "a.png");
    let lease = raw(&s.mac, &s.server, ask.clone()).await.unwrap();
    assert!(gives(&raw(&s.mac, &s.server, piece(&lease)).await));

    // Nobody's device, and one that is paired but may not use the server.
    let stranger = peer(&s.net, 3, DeviceRole::Screen).await;
    let phone = peer(&s.net, 4, DeviceRole::Screen).await;
    let link = s.server.mesh.open_pairing().encode();
    phone.core.pair(&link).await.unwrap();
    approving::let_in_by_any(&[&s.mac.core], &phone.core).await;
    for other in [&stranger, &phone] {
        for request in [ask.clone(), piece(&lease)] {
            let answer = raw(other, &s.server, request).await;
            assert!(!gives(&answer), "{answer:?}");
        }
    }
    // One that may still has no use for another device's lease.
    s.allow(&phone, true).await;
    assert!(!gives(&raw(&phone, &s.server, piece(&lease)).await));
    assert!(gives(&raw(&phone, &s.server, ask.clone()).await));

    // Withdrawn: neither what it holds nor what it sent before works again.
    let sent = s.server.wire.with(r#""type":"openPicture""#).remove(0);
    s.allow(&s.mac, false).await;
    assert!(!gives(&raw(&s.mac, &s.server, piece(&lease)).await));
    assert!(!gives(&raw(&s.mac, &s.server, ask).await));
    assert!(!gives(&send_again(&s.mac, &s.server, sent).await));
}

/// What is put in the picture's place after it was asked for never arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replaced_file_is_not_given_out() {
    let s = setup(&["![a](a.png)"]).await;
    let file = site(&s).join("a.png");
    let secret = s.server.dir.path().join("secret.png");
    std::fs::write(&secret, png(4, 4)).unwrap();
    std::fs::write(&file, png(4, 4)).unwrap();
    let ask = open(&s.chat, 1, "a.png");
    let lease = raw(&s.mac, &s.server, ask.clone()).await.unwrap();
    std::fs::remove_file(&file).unwrap();
    assert!(!gives(&raw(&s.mac, &s.server, piece(&lease)).await));
    symlink(&secret, &file).unwrap();
    assert!(!gives(&raw(&s.mac, &s.server, piece(&lease)).await));
    assert!(!gives(&raw(&s.mac, &s.server, ask).await));
}

/// The agent chose the name: it can't make a device open the copy as a program.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_named_like_a_program_arrives_as_a_picture() {
    let s = setup(&["![a](setup.apk)"]).await;
    std::fs::write(site(&s).join("setup.apk"), png(4, 4)).unwrap();
    let path = s
        .remote()
        .open_picture(&s.chat, 1, "setup.apk", "1", false)
        .await;
    assert!(path.unwrap().ends_with("/setup.apk.png"));
}

/// Everything a chat shows asks at once; there are more than leases.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_pictures_all_come() {
    let names: Vec<String> = (0..100).map(|n| format!("{n}.png")).collect();
    let text: String = names
        .iter()
        .map(|name| format!("![p]({name})\n\n"))
        .collect();
    let s = setup(&[&text]).await;
    for name in &names {
        std::fs::write(site(&s).join(name), png(4, 4)).unwrap();
    }
    let mut coming = tokio::task::JoinSet::new();
    for name in names {
        let (remote, chat) = (s.remote(), s.chat.clone());
        coming.spawn(async move {
            let path = remote.open_picture(&chat, 1, &name, "1", false).await;
            assert!(path.unwrap().ends_with(&format!("/{name}")));
        });
    }
    while let Some(came) = coming.join_next().await {
        came.unwrap();
    }
}

/// A device that sends something else doesn't get it onto this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_arrives_has_to_be_a_picture() {
    let s = setup(&["![a](a.png)"]).await;
    let mut huge = png(60_000, 60_000);
    huge.resize(1000, 0);
    for bytes in [b"#!/bin/sh\necho hi\n".to_vec(), huge] {
        *s.server.wire.lies.lock().unwrap() = Some(bytes);
        let got = s
            .remote()
            .open_picture(&s.chat, 1, "a.png", "1", true)
            .await;
        assert!(got.is_err(), "{got:?}");
    }
    // The same way in, with a picture.
    *s.server.wire.lies.lock().unwrap() = Some(png(4, 4));
    let got = s
        .remote()
        .open_picture(&s.chat, 1, "a.png", "1", true)
        .await;
    assert_eq!(std::fs::read(got.unwrap()).unwrap(), png(4, 4));
}

/// The file grew after the row was made: it costs nothing until the user asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_that_grew_waits_for_the_user() {
    let s = setup(&["![a](a.png)"]).await;
    let mut big = png(3000, 2000);
    big.resize(3 * 1024 * 1024, 7);
    std::fs::write(site(&s).join("a.png"), &big).unwrap();
    let remote = s.remote();
    let got = remote.open_picture(&s.chat, 1, "a.png", "1", false).await;
    assert_eq!(got.unwrap_err().to_string(), "The picture is larger now.");
    assert_eq!(s.server.wire.with("projectFileChunk").len(), 0);
    let got = remote.open_picture(&s.chat, 1, "a.png", "1", true).await;
    assert_eq!(std::fs::read(got.unwrap()).unwrap(), big);
}

/// What came before makes room once there is too much.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_kept_pictures_stay_within_their_room() {
    let s = setup(&["![a](a.png) ![b](b.png)"]).await;
    std::fs::write(site(&s).join("a.png"), png(4, 4)).unwrap();
    std::fs::write(site(&s).join("b.png"), png(4, 4)).unwrap();
    let remote = s.remote();
    let first = remote.open_picture(&s.chat, 1, "a.png", "1", false).await;
    let first = PathBuf::from(first.unwrap());
    let old = first.parent().unwrap().with_file_name("old");
    std::fs::create_dir(&old).unwrap();
    let file = std::fs::File::create(old.join("a.png")).unwrap();
    // It takes no real room.
    file.set_len(300 * 1024 * 1024).unwrap();
    let second = remote.open_picture(&s.chat, 1, "b.png", "1", false).await;
    assert!(PathBuf::from(second.unwrap()).exists());
    assert!(!old.exists());
}
