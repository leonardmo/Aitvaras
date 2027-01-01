//! Looking after another device from here: its activity log (D8), its build
//! caches (D31) and the commands chats on Pi may run there (#543). A "Mac"
//! uses a "server", and the attacks on that path fail.
#![allow(clippy::unwrap_used)]

mod approving;
mod common;
mod elsewhere;

use std::sync::Arc;
use std::time::Duration;

use aitvaras_model::{DecidedBy, InvocationId, Outcome, ProjectId, Provenance, Risk};
use aitvaras_store::activity::{self, NewActivity};
use aitvaras_viewmodels::{
    ActivityPatch, CoreError, DeviceRole, RemoteDevice, WindowRequest, WindowSubscription,
};
use common::ActivityMirror;
use elsewhere::{Devices, Peer, devices, peer, raw, send_again};
use serde_json::{Value, json};
use uuid::Uuid;

const TAIL: WindowRequest = WindowRequest::Tail { rows: 200 };

/// Adds entries to the log of `peer`.
async fn log(peer: &Peer, entries: Vec<(String, Option<String>)>) {
    peer.core
        .store()
        .write(move |ctx| {
            for (summary, detail) in entries {
                let entry = NewActivity {
                    invocation: InvocationId(Uuid::new_v4()),
                    project: None,
                    tool: "claude.Bash".into(),
                    risk: Risk::ReversibleWrite,
                    summary,
                    detail,
                    warnings: Vec::new(),
                    outcome: Outcome::Succeeded {
                        decided_by: DecidedBy::Policy,
                    },
                    provenance: Provenance::default(),
                };
                activity::append(ctx, entry)?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

fn short(summary: &str) -> (String, Option<String>) {
    (summary.to_owned(), None)
}

/// The server's log as the Mac's app has it.
fn watch(
    remote: &RemoteDevice,
    window: WindowRequest,
) -> (Arc<ActivityMirror>, WindowSubscription) {
    let seen = ActivityMirror::new();
    let screen = remote.subscribe_activity(window, seen.clone());
    (seen, screen)
}

async fn until_last(seen: &ActivityMirror, summary: &str) {
    seen.deliveries
        .until(|| {
            seen.window()
                .rows
                .last()
                .is_some_and(|row| row.summary == summary)
        })
        .await;
}

fn action(action: Value) -> Value {
    json!({ "type": "action", "action": action })
}

/// Everything here, as a device that skips its own core would send it.
fn requests() -> Vec<Value> {
    let project = ProjectId::GENERAL;
    vec![
        json!({ "type": "subscribe", "sub": 77,
            "screen": { "type": "activity", "window": { "type": "tail", "rows": 10 } } }),
        action(json!({ "type": "searchActivity", "query": "secret", "limit": 5 })),
        action(json!({ "type": "projectCacheSize", "project": project })),
        action(json!({ "type": "clearProjectCaches", "project": project })),
        action(json!({ "type": "allowCommand", "project": project, "command": "npm test" })),
    ]
}

fn fill_caches(peer: &Peer) -> std::path::PathBuf {
    let caches = peer
        .dir
        .path()
        .join("caches")
        .join(ProjectId::GENERAL.to_string());
    std::fs::create_dir_all(&caches).unwrap();
    std::fs::write(caches.join("package"), vec![1; 50_000]).unwrap();
    caches
}

fn grants(peer: &Peer) -> Vec<String> {
    let grants = peer.core.store().read(aitvaras_store::ops::active_grants);
    grants
        .unwrap()
        .into_iter()
        .filter_map(|grant| aitvaras_model::AllowedCommand::from_tool(&grant.tool))
        .map(|entry| format!("{} in {}", entry.command, entry.folder))
        .collect()
}

/// The last entries `tool` made in the log of `peer`, with who asked.
fn asked(peer: &Peer, tool: &str) -> Vec<Option<String>> {
    peer.core
        .store()
        .read(|conn| activity::range(conn, 1, 10_000))
        .unwrap()
        .into_iter()
        .filter(|entry| entry.tool == tool)
        .map(|entry| entry.provenance.input)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_servers_log_shows_follows_and_scrolls_on_the_mac() {
    let d = devices(&[]).await;
    log(&d.mac, vec![short("only here")]).await;
    log(
        &d.server,
        (1..=500).map(|n| short(&format!("step {n}"))).collect(),
    )
    .await;
    let (seen, screen) = watch(&d.remote(), TAIL);
    until_last(&seen, "step 500").await;
    let own = d.server.core.store().read(activity::count).unwrap();
    assert_eq!((seen.window().rows.len(), seen.window().total), (200, own));
    log(&d.server, vec![short("one more")]).await;
    until_last(&seen, "one more").await;

    // Back in the log: what's new only raises the count.
    let old = seen.window().rows[0].seq - 100;
    screen.set_window(WindowRequest::Around {
        seq: old,
        before: 20,
        after: 20,
    });
    seen.deliveries
        .until(|| seen.window().seqs() == (old - 20..=old + 20).collect::<Vec<_>>())
        .await;
    let newer = seen.window().newer;
    log(&d.server, vec![short("meanwhile")]).await;
    seen.deliveries
        .until(|| seen.window().newer == newer + 1)
        .await;

    // A lost connection leaves the user where they were in the log.
    let opened = r#""screen":{"type":"activity""#;
    let asked: Value = serde_json::from_slice(&d.server.wire.with(opened)[0]).unwrap();
    let sub = &asked["body"]["body"]["sub"];
    assert!(sub.is_u64(), "{asked}");
    log(&d.server, vec![short("while away")]).await;
    raw(&d.server, &d.mac, json!({ "type": "ended", "sub": sub })).await;
    seen.deliveries
        .until(|| seen.window().newer == newer + 2 && d.server.wire.with(opened).len() == 2)
        .await;
    assert_eq!(
        seen.window().seqs(),
        (old - 20..=old + 20).collect::<Vec<_>>()
    );

    let hits = d
        .remote()
        .search_activity("meanwhile".into(), 10)
        .await
        .unwrap();
    assert_eq!((hits.total, hits.hits.len()), (1, 1));
    let here = d.remote().search_activity("only".into(), 10).await.unwrap();
    assert_eq!(here.total, 0, "the Mac's own entry isn't in the server's");
}

/// More than one message takes reaches the app at once and in order.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_log_arrives_whole_with_long_texts_cut() {
    let d = devices(&[]).await;
    let detail = "ü\u{1}".repeat(3_000);
    let entry = |n| (format!("step {n}"), Some(detail.clone()));
    log(&d.server, (1..=600).map(entry).collect()).await;
    let (seen, screen) = watch(&d.remote(), WindowRequest::Tail { rows: 300 });
    until_last(&seen, "step 600").await;
    let batches = seen.batches.lock().unwrap().clone();
    assert!(matches!(
        &batches[0].1[..],
        [
            ActivityPatch::Reset { .. },
            ActivityPatch::Append { .. },
            ..
        ]
    ));
    let window = seen.window();
    assert_eq!(window.rows.len(), 300);
    assert!(window.seqs().is_sorted());
    for row in &window.rows {
        let detail = row.detail.as_deref().unwrap();
        assert!(detail.len() < 5_000 && detail.ends_with('…'), "cut");
    }
    // Going back, each part goes before the one that came first.
    let first = window.rows[0].seq;
    screen.set_window(WindowRequest::Around {
        seq: first,
        before: 250,
        after: 100,
    });
    seen.deliveries
        .until(|| seen.window().seqs() == (first - 250..=first + 100).collect::<Vec<_>>())
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_servers_build_caches_are_measured_and_cleared_from_the_mac() {
    let d = devices(&[]).await;
    let project = ProjectId::GENERAL.to_string();
    assert_eq!(d.remote().project_cache_size(&project).await.unwrap(), 0);
    let (there, here) = (fill_caches(&d.server), fill_caches(&d.mac));
    assert!(d.remote().project_cache_size(&project).await.unwrap() >= 50_000);
    d.remote().clear_project_caches(&project).await.unwrap();
    assert!(!there.exists() && here.exists());
    let by = asked(&d.server, "project.clear_caches").pop().unwrap();
    let mac = d.mac.id.to_hex();
    assert_eq!(by.unwrap(), format!("request from device {}", &mac[..12]));
    assert!(d.remote().clear_project_caches("../x").await.is_err());
}

/// The project has a folder on the server only: the command counts there,
/// and the Mac shows it once it synced.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_command_is_allowed_for_a_folder_only_the_server_has() {
    let d = devices(&[]).await;
    let project = d.server.core.create_project("Site").await.unwrap().id;
    let folder = d.server.dir.path().join("only-there");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.to_string_lossy().into_owned();
    let set = d.server.core.set_project_folder(&project, Some(path));
    set.await.unwrap();
    d.remote()
        .allow_command(&project, "npm  test")
        .await
        .unwrap();
    let folder = folder.canonicalize().unwrap();
    let entry = format!("npm test in {}", folder.display());
    assert_eq!(grants(&d.server), std::slice::from_ref(&entry));
    let by = asked(&d.server, "permissions.allow_command").pop().unwrap();
    assert!(by.unwrap().starts_with("request from device "));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while grants(&d.mac) != [entry.clone()] {
        assert!(tokio::time::Instant::now() < deadline, "never synced");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // What can't be on the list is refused there, in the core's words.
    let refused = d.remote().allow_command(&project, "npm test && id").await;
    let Err(CoreError::Invalid { message }) = refused else {
        panic!("{refused:?}");
    };
    assert!(message.contains("one plain command"), "{message}");
    let other = d.mac.core.create_project("Shop").await.unwrap().id;
    assert!(d.remote().allow_command(&other, "npm test").await.is_err());
    assert_eq!(grants(&d.server).len(), 1);
}

async fn nothing_happened(d: &Devices, caches: &std::path::Path) {
    assert!(caches.exists(), "the caches stay");
    assert!(grants(&d.server).is_empty(), "no command is allowed");
    assert!(asked(&d.server, "project.clear_caches").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_without_the_permission_gets_none_of_it() {
    let d = devices(&[]).await;
    log(&d.server, vec![short("a secret step")]).await;
    let caches = fill_caches(&d.server);

    // Never paired: not even an answer.
    let stranger = peer(&d.net, 3, DeviceRole::Screen).await;
    for request in requests() {
        assert_eq!(raw(&stranger, &d.server, request).await, None);
    }
    // Paired, but not allowed to use the server.
    d.allow(&d.mac, false).await;
    for request in requests() {
        let answer = raw(&d.mac, &d.server, request.clone()).await.unwrap();
        assert_eq!(answer["error"]["kind"], "notAllowed", "{request}: {answer}");
        assert!(!answer.to_string().contains("secret"));
    }
    nothing_happened(&d, &caches).await;
}

/// A server that may use this one has no user who looks or types there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_without_a_screen_reads_no_log_and_allows_nothing() {
    let d = devices(&[]).await;
    log(&d.mac, vec![short("a secret step")]).await;
    let caches = fill_caches(&d.mac);
    let entry = d.mac.core.store().read(activity::count).unwrap();
    let explain = json!({ "type": "explain", "target": { "type": "activity", "seq": entry } });
    for request in requests().into_iter().chain([action(explain)]) {
        let answer = raw(&d.server, &d.mac, request).await.unwrap();
        assert_eq!(answer["error"]["kind"], "notAllowed", "{answer}");
        assert!(!answer.to_string().contains("secret"));
    }
    assert!(grants(&d.mac).is_empty() && caches.exists());
}

/// Both ways to take the permission back end the log that is open, and a
/// request sent again gets nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_device_sees_and_changes_nothing_more() {
    for unpair in [false, true] {
        let d = devices(&[]).await;
        let project = ProjectId::GENERAL.to_string();
        log(&d.server, vec![short("before")]).await;
        let (seen, _screen) = watch(&d.remote(), TAIL);
        until_last(&seen, "before").await;
        d.remote().clear_project_caches(&project).await.unwrap();
        let sent = d
            .server
            .wire
            .with(r#""type":"clearProjectCaches""#)
            .remove(0);
        let cleared = asked(&d.server, "project.clear_caches").len();
        let caches = fill_caches(&d.server);
        if unpair {
            d.server.core.unpair(&d.mac.id.to_hex()).await.unwrap();
        } else {
            d.allow(&d.mac, false).await;
        }
        log(&d.server, vec![short("after")]).await;
        // The server's own screen has it, so the Mac's would have, too.
        let own = ActivityMirror::new();
        let _own = d.server.core.subscribe_activity(TAIL, own.clone());
        until_last(&own, "after").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!format!("{:?}", seen.window()).contains("after"));
        let answer = send_again(&d.mac, &d.server, sent).await;
        assert!(answer.is_none_or(|answer| answer["type"] == "failed"));
        assert!(d.remote().search_activity("after".into(), 5).await.is_err());
        assert!(
            d.remote()
                .allow_command(&project, "npm test")
                .await
                .is_err()
        );
        assert!(caches.exists() && grants(&d.server).is_empty());
        assert_eq!(asked(&d.server, "project.clear_caches").len(), cleared);
    }
}

/// An older version says that it needs an update, and one that is offline
/// that it is. Nothing is kept for later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_or_offline_server_says_why() {
    let d = devices(&[]).await;
    let project = ProjectId::GENERAL.to_string();
    *d.server.wire.unknown.lock().unwrap() = vec![
        "projectCacheSize",
        "clearProjectCaches",
        "allowCommand",
        "searchActivity",
    ];
    let remote = d.remote();
    let every = async || {
        [
            remote.project_cache_size(&project).await.map(drop),
            remote.clear_project_caches(&project).await,
            remote.allow_command(&project, "npm test").await,
            remote.search_activity("x".into(), 5).await.map(drop),
        ]
    };
    for answer in every().await {
        let Err(CoreError::Unreachable { message }) = answer else {
            panic!("{answer:?}");
        };
        assert!(message.ends_with("needs an update for this."), "{message}");
    }
    d.server.wire.unknown.lock().unwrap().clear();
    d.net.set_online(d.server.id, false);
    for answer in every().await {
        let Err(CoreError::Unreachable { message }) = answer else {
            panic!("{answer:?}");
        };
        assert!(message.ends_with("is offline."), "{message}");
    }
    d.net.set_online(d.server.id, true);
    assert!(grants(&d.server).is_empty());
}
