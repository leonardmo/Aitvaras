//! The model servers on a device's page (#508): changes pass the policy and
//! are logged, and an agent can't vouch for a server.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_testkit::model_server::{FakeModelServer, ollama_model};
use aitvaras_viewmodels::{
    CoreError, ModelFit, ModelServerKind, ModelServerRow, ModelServerTrust, ModelServersListener,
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
        .add_model_server("Mine", &format!("{}/v1/", server.address()))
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
        let refused = h.core.add_model_server("Other", &address).await;
        assert!(
            matches!(refused, Err(CoreError::Invalid { .. })),
            "{refused:?}"
        );
    }

    h.core.remove_model_server(&row.id).await.unwrap();
    screen.until(<[_]>::is_empty).await;
    sub.close().await;
    assert!(matches!(
        h.core.remove_model_server(&row.id).await,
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
        .add_model_server("", &server.address())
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
    let refused = h.core.confirm_model_server(id, &another).await;
    assert!(
        matches!(refused, Err(CoreError::Invalid { .. })),
        "{refused:?}"
    );
    h.core.confirm_model_server(id, &shown).await.unwrap();
    let rows = screen.until(trusted(ModelServerTrust::Confirmed)).await;
    assert!(rows[0].models[0].local && rows[0].confirmable.is_none());
    h.core.unconfirm_model_server(id).await.unwrap();
    let rows = screen.until(trusted(ModelServerTrust::Unconfirmed)).await;
    assert!(!rows[0].models[0].local);

    // It can be confirmed only where it is, so it has to answer.
    server.stop().await;
    let refused = h.core.confirm_model_server(id, &shown).await;
    assert!(
        matches!(refused, Err(CoreError::Invalid { .. })),
        "{refused:?}"
    );
}
