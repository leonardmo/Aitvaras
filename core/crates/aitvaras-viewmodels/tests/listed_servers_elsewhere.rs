//! The offer to look at the MCP servers a project lists in its own
//! `.mcp.json`, for a chat on another device (settings-and-proposals.md, "A
//! project's own list"): that device reads its own folder and has the cards.

#![allow(clippy::unwrap_used)]

mod approving;
mod common;
mod elsewhere;

use aitvaras_store::proposals;
use aitvaras_viewmodels::{CoreError, DeviceRole};
use elsewhere::{Devices, devices, peer, raw};
use serde_json::{Value, json};

/// The server's project lists two servers.
async fn listing() -> Devices {
    let d = devices(&[]).await;
    let servers = json!({
        "tracker": { "type": "http", "url": "https://tracker.example.org/mcp" },
        "files": { "command": "example-mcp" },
    });
    let file = json!({ "mcpServers": servers }).to_string();
    std::fs::write(d.server.dir.path().join("site/.mcp.json"), file).unwrap();
    d
}

fn cards(d: &Devices) -> usize {
    let chat = d.chat.parse().unwrap();
    let store = d.server.core.store();
    store.read(|c| proposals::list(c, chat)).unwrap().len()
}

/// Both messages, as a device that skips its own core would send them.
fn requests(d: &Devices) -> [Value; 3] {
    let action = |action: Value| json!({ "type": "action", "action": action });
    [
        action(json!({ "type": "listedServers", "chat": d.chat })),
        action(json!({ "type": "answerListedServers", "chat": d.chat, "review": true })),
        action(json!({ "type": "answerListedServers", "chat": d.chat, "review": false })),
    ]
}

/// The offer stands unanswered, and no card came.
async fn untouched(d: &Devices) {
    assert_eq!(cards(d), 0);
    let listed = d.server.core.listed_servers(&d.chat).await.unwrap();
    assert_eq!(listed, ["files", "tracker"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_list_of_a_project_there_is_offered_once_and_its_cards_stand_there() {
    let d = listing().await;
    let remote = d.remote();
    assert_eq!(
        remote.listed_servers(&d.chat).await.unwrap(),
        ["files", "tracker"]
    );
    untouched(&d).await;
    remote.answer_listed_servers(&d.chat, true).await.unwrap();
    assert_eq!(cards(&d), 2);
    assert!(remote.listed_servers(&d.chat).await.unwrap().is_empty());
    remote.answer_listed_servers(&d.chat, true).await.unwrap();
    assert_eq!(cards(&d), 2, "a second answer adds no cards");
    // Nothing of it is on the device that asked.
    let chat = d.chat.parse().unwrap();
    let here = d.mac.core.store().read(|c| proposals::list(c, chat));
    assert!(here.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn not_now_adds_no_card_and_is_remembered_there() {
    let d = listing().await;
    let remote = d.remote();
    remote.answer_listed_servers(&d.chat, false).await.unwrap();
    assert!(remote.listed_servers(&d.chat).await.unwrap().is_empty());
    let there = d.server.core.listed_servers(&d.chat).await;
    assert!(there.unwrap().is_empty());
    assert_eq!(cards(&d), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_may_not_sees_no_names_and_answers_nothing() {
    let d = listing().await;
    let stranger = peer(&d.net, 3, DeviceRole::Screen).await;
    for request in requests(&d) {
        assert_eq!(raw(&stranger, &d.server, request).await, None);
    }
    d.allow(&d.mac, false).await;
    for request in requests(&d) {
        let answer = raw(&d.mac, &d.server, request).await.unwrap();
        assert_eq!(answer["error"]["kind"], "notAllowed", "{answer}");
        assert!(!answer.to_string().contains("tracker"));
    }
    untouched(&d).await;
    let mac = d.mac.id.to_hex();
    d.server.core.unpair(&mac).await.unwrap();
    for request in requests(&d) {
        let answer = raw(&d.mac, &d.server, request).await;
        assert!(answer.is_none_or(|answer| !answer.to_string().contains("tracker")));
    }
    untouched(&d).await;
}

/// The server may use the Mac too, but has no user who looks or clicks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_without_a_screen_is_refused() {
    let d = listing().await;
    for request in requests(&d) {
        let answer = raw(&d.server, &d.mac, request).await.unwrap();
        assert_eq!(answer["error"]["kind"], "notAllowed", "{answer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_or_offline_device_says_why() {
    let d = listing().await;
    let remote = d.remote();
    *d.server.wire.unknown.lock().unwrap() = vec!["istedServers"];
    for (offline, why) in [(false, "needs an update for this."), (true, "is offline.")] {
        if offline {
            d.server.wire.unknown.lock().unwrap().clear();
            d.net.set_online(d.server.id, false);
        }
        for answer in [
            remote.listed_servers(&d.chat).await.map(drop),
            remote.answer_listed_servers(&d.chat, true).await,
        ] {
            let Err(CoreError::Unreachable { message }) = answer else {
                panic!("{answer:?}");
            };
            assert!(message.ends_with(why), "{message}");
        }
    }
    d.net.set_online(d.server.id, true);
    untouched(&d).await;
}
