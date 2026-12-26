//! The search service on a device's page (#515): tried before it is kept,
//! changed through the policy, and its key only in the secret store.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_testkit::RecordingNotifier;
use aitvaras_testkit::search_server::FakeSearchServer;
use aitvaras_tools::{McpSecrets, SecretWriteError};
use aitvaras_viewmodels::{
    AgentSource, Core, CoreConfig, CoreError, SearchServiceKind, WebSearchInput, WebSearchListener,
    WebSearchView, search_service_choices,
};
use tokio::sync::Notify;
use uuid::Uuid;
use zeroize::Zeroizing;

const KEY: &str = "S3CR3T-key";

#[derive(Debug, Default)]
struct Keys(Mutex<HashMap<String, String>>);

impl McpSecrets for Keys {
    fn get(&self, _: Uuid, setting: &str) -> Option<Zeroizing<String>> {
        let value = self.0.lock().unwrap().get(setting).cloned();
        value.map(Zeroizing::new)
    }

    fn save(&self, _: Uuid, setting: &str, value: &str) -> Result<(), SecretWriteError> {
        let mut values = self.0.lock().unwrap();
        values.insert(setting.to_owned(), value.to_owned());
        Ok(())
    }
}

#[derive(Default)]
struct Screen {
    view: Mutex<Option<WebSearchView>>,
    changed: Notify,
}

impl WebSearchListener for Screen {
    fn on_web_search(&self, view: WebSearchView) {
        *self.view.lock().unwrap() = Some(view);
        self.changed.notify_one();
    }
}

impl Screen {
    async fn until(&self, done: impl Fn(&WebSearchView) -> bool) -> WebSearchView {
        let waiting = async {
            loop {
                let view = self.view.lock().unwrap().clone();
                if let Some(view) = view.filter(|view| done(view)) {
                    return view;
                }
                self.changed.notified().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), waiting)
            .await
            .expect("the view changes")
    }
}

fn input(kind: SearchServiceKind, address: &str, key: &str) -> WebSearchInput {
    WebSearchInput {
        kind,
        address: address.to_owned(),
        key: key.to_owned(),
    }
}

async fn open(dir: &tempfile::TempDir, at: &str, keys: &Arc<Keys>) -> Arc<Core> {
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.agents = AgentSource::Disabled;
    config.home = Some(dir.path().join("home"));
    config.mcp_secrets = Some(keys.clone());
    config.search_at = Some(at.to_owned());
    Core::open(config, RecordingNotifier::new()).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_is_tried_kept_and_removed_and_its_key_is_nowhere_else() {
    let dir = tempfile::tempdir().unwrap();
    let server = FakeSearchServer::start().await;
    let keys = Arc::new(Keys::default());
    let core = open(&dir, server.address(), &keys).await;
    let screen = Arc::new(Screen::default());
    let sub = core.subscribe_web_search(screen.clone());
    let view = screen.until(|_| true).await;
    assert!(view.service.is_none() && view.web_access);

    // A wrong key, no key and something else: said there, and not kept.
    server.answer(401, format!("{{\"error\": \"{KEY}\"}}"));
    for key in [KEY, "", "two words"] {
        let refused = core
            .set_web_search(input(SearchServiceKind::Exa, "", key), None)
            .await;
        let Err(CoreError::Invalid { message }) = refused else {
            panic!("{refused:?}");
        };
        assert!(!message.contains(KEY), "{message}");
    }
    assert_eq!(server.requests().len(), 1);
    assert!(keys.0.lock().unwrap().is_empty());

    server.answer(200, r#"{"results": []}"#);
    core.set_web_search(
        input(SearchServiceKind::Exa, "", &format!(" {KEY}\n")),
        None,
    )
    .await
    .unwrap();
    let service = screen.until(|v| v.service.is_some()).await.service.unwrap();
    assert_eq!((service.name.as_str(), service.problem), ("Exa", None));
    assert_eq!(keys.0.lock().unwrap()["search.exa"], KEY);

    // A login typed into an address isn't kept either.
    let refused = core
        .set_web_search(
            input(
                SearchServiceKind::Searxng,
                "https://a:S3CR3T-key@b.example",
                "",
            ),
            None,
        )
        .await;
    assert!(refused.is_err());

    core.remove_web_search(None).await.unwrap();
    screen.until(|view| view.service.is_none()).await;
    assert!(keys.0.lock().unwrap().values().all(String::is_empty));
    sub.close().await;

    let log = core.search_activity("search".into(), 10).await.unwrap();
    let log: Vec<_> = log.hits.into_iter().map(|hit| hit.summary).collect();
    for line in ["Search the web with Exa", "Remove the search service"] {
        assert!(log.contains(&line.to_owned()), "{log:?}");
    }
    let leaked = core.search_activity("S3CR3T".into(), 10).await.unwrap();
    assert!(leaked.hits.is_empty());
    for file in std::fs::read_dir(dir.path()).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes.windows(6).any(|w| w == b"S3CR3T"), "{path:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_searxng_is_kept_with_its_address_and_the_page_follows_web_access() {
    let dir = tempfile::tempdir().unwrap();
    let server = FakeSearchServer::start().await;
    let core = open(&dir, "http://127.0.0.1:1", &Arc::default()).await;
    let screen = Arc::new(Screen::default());
    let _sub = core.subscribe_web_search(screen.clone());
    server.answer(200, r#"{"results": []}"#);
    core.set_web_search(
        input(SearchServiceKind::Searxng, server.address(), "ignored"),
        None,
    )
    .await
    .unwrap();
    let view = screen.until(|view| view.service.is_some()).await;
    let service = view.service.unwrap();
    assert_eq!(service.address.as_deref(), Some(server.address()));
    core.set_setting("chats.webAccess", None, Some("false"), None)
        .await
        .unwrap();
    screen.until(|view| !view.web_access).await;
}

#[test]
fn a_key_is_in_no_debug_text_and_every_service_says_what_it_does_with_searches() {
    let typed = format!("{:?}", input(SearchServiceKind::Exa, "x", KEY));
    assert!(!typed.contains(KEY));
    for choice in search_service_choices() {
        assert!(choice.terms.starts_with("Searches send their words"));
        assert!(choice.terms.len() < 260, "{}", choice.terms);
    }
}
