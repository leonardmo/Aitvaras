//! The model servers on a device's page (#508): changes pass the policy and
//! are logged, and an agent can't vouch for a server.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_testkit::RecordingNotifier;
use aitvaras_testkit::model_server::{FakeModelServer, ollama_model};
use aitvaras_viewmodels::{
    AgentSource, Core, CoreConfig, CoreError, LocalModelState, ModelFit, ModelServerKind,
    ModelServerRow, ModelServerTrust, ModelServersListener, local_model,
};
use common::open;
use serde_json::json;
use tokio::sync::Notify;

#[derive(Default)]
struct Screen {
    rows: Mutex<Vec<ModelServerRow>>,
    changed: Notify,
}

impl ModelServersListener for Screen {
    fn on_model_servers(&self, servers: Vec<ModelServerRow>) {
        *self.rows.lock().unwrap() = servers;
        self.changed.notify_one();
    }
}

impl Screen {
    async fn until(&self, done: impl Fn(&[ModelServerRow]) -> bool) -> Vec<ModelServerRow> {
        let waiting = async {
            loop {
                let rows = self.rows.lock().unwrap().clone();
                if done(&rows) {
                    return rows;
                }
                self.changed.notified().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), waiting)
            .await
            .expect("the list changes")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_warning_shows_until_it_is_read() {
    let h = open().await;
    for _ in 0..2 {
        assert!(h.core.local_model_warning_unread().await.unwrap());
    }
    for _ in 0..2 {
        h.core.local_model_warning_read().await.unwrap();
        assert!(!h.core.local_model_warning_unread().await.unwrap());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_is_added_shown_and_removed() {
    let h = open().await;
    let server = FakeModelServer::start().await;
    server.ollama(
        &json!([
            ollama_model("small:4b", 262_144),
            ollama_model("big:cloud", 262_144)
        ]),
        &json!([{"name": "small:4b", "context_length": 32_768}]),
    );
    let screen = Arc::new(Screen::default());
    let sub = h.core.subscribe_model_servers(screen.clone());
    h.core
        .add_model_server("Mine", &format!("{}/v1/", server.address()), None)
        .await
        .unwrap();
    let rows = screen
        .until(|rows| rows.first().is_some_and(|row| !row.models.is_empty()))
        .await;
    let row = &rows[0];
    assert_eq!(
        (row.name.as_str(), &row.address),
        ("Mine", &server.address())
    );
    assert_eq!(row.kind, Some(ModelServerKind::Ollama));
    assert_eq!(row.trust, Some(ModelServerTrust::ThisDevice));
    assert!(row.confirmable.is_none() && !row.checking && row.problem.is_none());
    assert_eq!((row.models[0].local, row.models[1].local), (true, false));
    assert_eq!(row.models[0].context_tokens, Some(32_768));
    assert_eq!(row.models[0].coding, ModelFit::Yes);
    assert_eq!(row.models[1].coding, ModelFit::KnownWhenRunning);

    // The same server twice, or something that isn't an address. A key or a
    // login typed into one reaches neither the log nor the database.
    for address in [
        server.address(),
        "nope://x".into(),
        "https://alex:S3CR3T@box.example".into(),
        "https://box.example/v1?key=S3CR3T".into(),
        "https://box.example/S3CR3T/v1".into(),
    ] {
        let refused = h.core.add_model_server("Other", &address, None).await;
        assert!(
            matches!(refused, Err(CoreError::Invalid { .. })),
            "{refused:?}"
        );
    }

    h.core.remove_model_server(&row.id, None).await.unwrap();
    screen.until(<[_]>::is_empty).await;
    sub.close().await;
    assert!(matches!(
        h.core.remove_model_server(&row.id, None).await,
        Err(CoreError::NotFound { .. })
    ));
    let leaked = h.core.search_activity("S3CR3T".into(), 10).await;
    assert!(leaked.unwrap().hits.is_empty());
    for file in std::fs::read_dir(h.dir.path()).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes.windows(6).any(|w| w == b"S3CR3T"), "{path:?}");
        }
    }
    let log = h.core.search_activity("model server".into(), 10).await;
    let log: Vec<_> = log.unwrap().hits.into_iter().map(|h| h.summary).collect();
    assert!(
        log.contains(&format!("Add the model server {}", server.address())),
        "{log:?}"
    );
    assert!(
        log.contains(&"Remove the model server Mine".to_owned()),
        "{log:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_server_is_cloud_until_the_user_says_it_is_theirs() {
    let h = open().await;
    let server = FakeModelServer::start().await;
    server.plain(&["x"]);
    let screen = Arc::new(Screen::default());
    let _sub = h.core.subscribe_model_servers(screen.clone());
    h.core
        .add_model_server("", &server.address(), None)
        .await
        .unwrap();
    let trusted = |trust| {
        move |rows: &[ModelServerRow]| {
            rows.first()
                .is_some_and(|row| row.trust == Some(trust) && !row.models.is_empty())
        }
    };
    let rows = screen.until(trusted(ModelServerTrust::Unconfirmed)).await;
    let shown = rows[0].confirmable.clone().unwrap();
    assert!(!rows[0].models[0].local);
    let id = &rows[0].id;
    // What the row showed counts, not what the list says by now.
    let another = shown.replacen("other", "ollama", 1);
    assert_ne!(another, shown);
    let refused = h.core.confirm_model_server(id, &another, None).await;
    assert!(
        matches!(refused, Err(CoreError::Invalid { .. })),
        "{refused:?}"
    );
    h.core.confirm_model_server(id, &shown, None).await.unwrap();
    let rows = screen.until(trusted(ModelServerTrust::Confirmed)).await;
    assert!(rows[0].models[0].local && rows[0].confirmable.is_none());
    h.core.unconfirm_model_server(id, None).await.unwrap();
    let rows = screen.until(trusted(ModelServerTrust::Unconfirmed)).await;
    assert!(!rows[0].models[0].local);

    // It can be confirmed only where it is, so it has to answer.
    server.stop().await;
    let refused = h.core.confirm_model_server(id, &shown, None).await;
    assert!(
        matches!(refused, Err(CoreError::Invalid { .. })),
        "{refused:?}"
    );
}

/// An Ollama that runs on this device shows up without any setup, and is in
/// the log. Something else at its address doesn't.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_ollama_is_found_and_logged() {
    let ollama = FakeModelServer::start().await;
    ollama.ollama(&json!([ollama_model("small:4b", 262_144)]), &json!([]));
    let other = FakeModelServer::start().await;
    other.plain(&["x"]);
    let mut cores = Vec::new();
    for server in [&other, &ollama] {
        let dir = tempfile::tempdir().unwrap();
        let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
        config.agents = AgentSource::Disabled;
        config.home = Some(dir.path().join("home"));
        config.ollama = Some(server.address());
        let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
        cores.push((core, dir));
    }
    let screen = Arc::new(Screen::default());
    let mut changes = cores[1].0.store().subscribe();
    let _sub = cores[1].0.subscribe_model_servers(screen.clone());
    let rows = screen.until(|rows| rows.first().is_some_and(|row| !row.models.is_empty()));
    let rows = rows.await;
    assert_eq!((rows.len(), rows[0].name.as_str()), (1, "Ollama"));
    assert_eq!(rows[0].trust, Some(ModelServerTrust::ThisDevice));
    // The entry is written once the change is done.
    let logged = async {
        loop {
            let log = cores[1].0.search_activity("model server".into(), 10).await;
            if let Some(hit) = log.unwrap().hits.first() {
                return hit.summary.clone();
            }
            changes.recv().await.unwrap();
        }
    };
    let logged = tokio::time::timeout(Duration::from_secs(20), logged).await;
    assert_eq!(
        logged.expect("an entry"),
        format!(
            "Add the model server {}, found on this device",
            ollama.address()
        )
    );
    let log = cores[0].0.search_activity("model server".into(), 10).await;
    assert!(log.unwrap().hits.is_empty());
}

/// What the chip says about a chat's model, for every way it can stand.
#[tokio::test(flavor = "multi_thread")]
async fn a_chats_model_is_looked_up_in_the_servers() {
    let h = open().await;
    let server = FakeModelServer::start().await;
    server.ollama(
        &json!([
            ollama_model("warm:4b", 262_144),
            ollama_model("cold:4b", 262_144),
            ollama_model("tiny:1b", 2_048),
            ollama_model("big:cloud", 262_144)
        ]),
        &json!([{"name": "warm:4b", "context_length": 32_768}]),
    );
    let screen = Arc::new(Screen::default());
    let _sub = h.core.subscribe_model_servers(screen.clone());
    let address = server.address();
    h.core
        .add_model_server("Mine", &address, None)
        .await
        .unwrap();
    let rows = screen
        .until(|rows| rows.first().is_some_and(|row| !row.models.is_empty()))
        .await;
    let id = &rows[0].id;
    for (name, state, cloud) in [
        ("warm:4b", LocalModelState::Ready, false),
        ("cold:4b", LocalModelState::NotRunning, false),
        ("tiny:1b", LocalModelState::Gone, false),
        ("removed:4b", LocalModelState::Gone, false),
    ] {
        let found = local_model(format!("{id}/{name}"), Some(rows.clone()));
        assert_eq!((found.state, found.cloud), (state, cloud), "{name}");
        assert_eq!(
            (found.name.as_str(), found.server.as_deref()),
            (name, Some("Mine"))
        );
    }
    assert!(local_model(format!("{id}/big:cloud"), Some(rows.clone())).cloud);
    let choice = rows[0].models[0].choice.clone();
    assert_eq!(choice, format!("{id}/warm:4b"));
    let unasked = local_model(choice.clone(), None);
    assert_eq!(
        (unasked.state, unasked.name.as_str()),
        (LocalModelState::Checking, "warm:4b")
    );
    assert_eq!(
        local_model(choice.clone(), Some(Vec::new())).state,
        LocalModelState::Gone
    );
    for odd in ["", "warm:4b", "x/y"] {
        assert_eq!(local_model(odd.into(), None).name, odd);
    }

    server.stop().await;
    let away = screen.until(|rows| rows[0].problem.is_some()).await;
    let found = local_model(choice, Some(away));
    assert_eq!(found.state, LocalModelState::Unreachable);
}
