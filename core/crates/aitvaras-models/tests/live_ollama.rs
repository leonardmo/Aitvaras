//! The user's own Ollama. It downloads and changes no model:
//!
//!     AITVARAS_LIVE_MODEL=<an installed model> \
//!         cargo test -p aitvaras-models --test live_ollama -- --ignored --nocapture

#![allow(clippy::unwrap_used)]

use std::net::UdpSocket;
use std::sync::Arc;

use aitvaras_model::RandomIds;
use aitvaras_model::model_server::ServerAddress;
use aitvaras_models::{
    Model, ModelServers, Network, Priority, ServerKind, SystemNetwork, Trust, Wanted,
};
use aitvaras_sandbox::proxy::{HostList, Proxy};
use aitvaras_store::{Store, StoreConfig, model_servers};
use aitvaras_testkit::ManualClock;
use serde_json::json;

const OLLAMA: &str = "http://127.0.0.1:11434";

async fn model(servers: &ModelServers, id: &str) -> Model {
    servers.refresh(true).await.unwrap();
    let listed = servers.list().await.unwrap().remove(0);
    assert_eq!(listed.trust(), Some(Trust::ThisDevice));
    let found = listed.state.unwrap().found.unwrap();
    assert_eq!(found.kind, ServerKind::Ollama);
    let model = found.models.into_iter().find(|model| model.id == id);
    model.expect("the model is installed")
}

async fn keep(model: &str, keep_alive: serde_json::Value) {
    let body = json!({"model": model, "keep_alive": keep_alive, "stream": false});
    let request = reqwest::Client::new()
        .post(format!("{OLLAMA}/api/generate"))
        .body(body.to_string());
    assert!(request.send().await.unwrap().status().is_success());
}

/// A list of its own with the user's Ollama.
async fn servers() -> (Arc<ModelServers>, uuid::Uuid, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(StoreConfig {
        path: dir.path().join("core.sqlite"),
        clock: ManualClock::new(),
        ids: Arc::new(RandomIds),
        readers: 1,
    })
    .unwrap();
    let address = ServerAddress::parse(OLLAMA).unwrap();
    let added = store.write(move |ctx| model_servers::add(ctx, "", &address));
    let id = added.await.unwrap().id;
    (ModelServers::new(store, Arc::new(SystemNetwork)), id, dir)
}

#[tokio::test]
#[ignore = "live: loads a model in the user's Ollama and unloads it again"]
async fn the_users_ollama_reports_its_context() {
    let id = std::env::var("AITVARAS_LIVE_MODEL").expect("AITVARAS_LIVE_MODEL");
    let (servers, _, _dir) = servers().await;
    let before = model(&servers, &id).await;
    println!("not loaded: {before:?}, {:?}", before.coding());
    assert_eq!(before.running, Some(false), "in use: not touched");
    assert_eq!(before.context_tokens, None);

    keep(&id, json!("1m")).await;
    let loaded = model(&servers, &id).await;
    keep(&id, json!(0)).await;
    println!("loaded: {loaded:?}, {:?}", loaded.coding());
    assert_eq!(loaded.running, Some(true));
    assert!(loaded.context_tokens.is_some());
}

/// A launch that finds the model unloaded: it is loaded, answers at the
/// launch's own address, and a stopped answer leaves it free for the next.
#[tokio::test]
#[ignore = "live: loads a model in the user's Ollama and unloads it again"]
async fn a_launch_chats_with_the_users_ollama() {
    let id = std::env::var("AITVARAS_LIVE_MODEL").expect("AITVARAS_LIVE_MODEL");
    let (servers, server, _dir) = servers().await;
    let before = model(&servers, &id).await;
    assert_eq!(before.running, Some(false), "in use: not touched");
    let route = servers.route(Wanted {
        server,
        model: id.clone(),
        min_context_tokens: 32_000,
        priority: Priority::Chat,
    });
    let route = route.await.unwrap();
    println!(
        "context {}, local {}",
        route.context_tokens(),
        route.local()
    );
    let token = route.token().to_owned();
    let proxy = Proxy::with_model(HostList::default(), None, Some(Arc::new(route))).unwrap();
    let ask = |model: &str, words: &str| {
        let body = json!({"model": model, "stream": true, "think": false,
                          "messages": [{"role": "user", "content": words}]});
        reqwest::Client::new()
            .post(format!("{}/v1/chat/completions", proxy.url()))
            .bearer_auth(&token)
            .body(body.to_string())
            .send()
    };
    let mut long = ask(&id, "Count from 1 to 5000.").await.unwrap();
    assert_eq!(long.status(), 200);
    long.chunk().await.unwrap();
    drop(long);
    let started = std::time::Instant::now();
    let short = ask(&id, "Say only: hello").await.unwrap();
    let short = short.text().await.unwrap();
    println!(
        "after a stop: {:?}, {} bytes",
        started.elapsed(),
        short.len()
    );
    let other = ask("another:cloud", "Hi").await.unwrap().status();
    keep(&id, json!(0)).await;
    assert!(short.contains("content") && short.trim_end().ends_with("[DONE]"));
    assert_eq!(other, 400);
}

/// Prints no address or card of this network, only whether they are found.
#[tokio::test]
#[ignore = "live: needs a network"]
async fn this_devices_network_has_an_identity() {
    // Nothing is sent: this only picks the interface.
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    socket.connect("192.0.2.1:9").unwrap();
    let own = socket.local_addr().unwrap().ip();
    let itself = SystemNetwork.identity(own).await;
    assert_eq!(itself.as_deref(), Some("self"));
    let behind = SystemNetwork
        .identity("10.255.255.1".parse().unwrap())
        .await;
    let kind = behind.as_deref().and_then(|key| key.split(' ').next());
    println!("behind the router: {kind:?}");
    assert!(
        matches!(kind, Some("network" | "behind" | "tunnel")),
        "{kind:?}"
    );
}
