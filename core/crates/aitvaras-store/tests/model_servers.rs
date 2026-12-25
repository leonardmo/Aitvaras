//! The stored list of model servers (#508).

#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::model_server::ServerAddress;
use aitvaras_store::model_servers::{self, MAX_NAME, MAX_SERVERS, ModelServer};
use aitvaras_store::{Change, Store, StoreError};
use uuid::Uuid;

fn add(store: &Store, name: &str, address: &str) -> Result<ModelServer, StoreError> {
    let (name, address) = (name.to_owned(), ServerAddress::parse(address).unwrap());
    store.write_blocking(move |ctx| model_servers::add(ctx, &name, &address))
}

#[test]
fn servers_are_kept_with_the_users_word_until_they_are_removed() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let mut changes = store.subscribe();
    let first = add(&store, " Mine ", "localhost:11434/v1").unwrap();
    assert_eq!(first.name, "Mine");
    assert_eq!(changes.try_recv().unwrap(), Change::ModelServers);
    let second = add(&store, "", "https://box.example").unwrap();
    assert_eq!(second.name, "box.example");
    let id = second.id;
    store
        .write_blocking(move |ctx| model_servers::set_confirmed(ctx, id, Some("card a")))
        .unwrap();

    drop(store);
    let store = common::open(dir.path(), 1).store;
    let kept = store.read(model_servers::list).unwrap();
    assert_eq!(kept[0], first);
    assert_eq!(kept[1].confirmed.as_deref(), Some("card a"));

    store
        .write_blocking(move |ctx| model_servers::remove(ctx, id))
        .unwrap();
    // Added again, it starts without the user's word.
    let again = add(&store, "", "https://box.example").unwrap();
    assert_eq!(again.confirmed, None);
    for gone in [id, Uuid::nil()] {
        let refused = store.write_blocking(move |ctx| model_servers::remove(ctx, gone));
        assert!(matches!(refused, Err(StoreError::NotFound(_))));
        let refused =
            store.write_blocking(move |ctx| model_servers::set_confirmed(ctx, gone, Some("x")));
        assert!(matches!(refused, Err(StoreError::NotFound(_))));
    }
}

#[test]
fn the_same_server_or_name_twice_and_too_many_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    add(&store, "Mine", "http://localhost:1").unwrap();
    for (name, address) in [
        ("Other", "HTTP://LOCALHOST:1/v1/"),
        ("mine", "http://localhost:2"),
        ("a\nb", "http://localhost:2"),
    ] {
        let refused = add(&store, name, address);
        assert!(matches!(refused, Err(StoreError::Refused(_))), "{name}");
    }
    let long = add(&store, &"x".repeat(500), "http://localhost:2").unwrap();
    assert_eq!(long.name.chars().count(), MAX_NAME);
    for port in 3..=MAX_SERVERS {
        add(
            &store,
            &format!("s{port}"),
            &format!("http://localhost:{port}"),
        )
        .unwrap();
    }
    assert!(add(&store, "more", "http://localhost:99").is_err());
}

#[tokio::test]
async fn this_devices_ollama_is_added_by_itself_only_once() {
    for own in ["http://127.0.0.1:11434", "http://localhost:11434"] {
        let dir = tempfile::tempdir().unwrap();
        let store = common::open(dir.path(), 1).store;
        let address = ServerAddress::parse("http://127.0.0.1:11434").unwrap();
        let find = || {
            let address = address.clone();
            store.write(move |ctx| model_servers::add_found(ctx, "Ollama", &address))
        };
        // A server somewhere else changes nothing.
        let other = ServerAddress::parse("https://192.0.2.7:11434").unwrap();
        store
            .write(move |ctx| model_servers::add(ctx, "Other", &other))
            .await
            .unwrap();
        assert!(store.read(model_servers::seeks_ollama).unwrap());
        // Added by the user first, or found.
        let id = if own.contains("localhost") {
            let own = ServerAddress::parse(own).unwrap();
            let added = store.write(move |ctx| model_servers::add(ctx, "Mine", &own));
            added.await.unwrap().id
        } else {
            find().await.unwrap().unwrap().id
        };
        assert!(!store.read(model_servers::seeks_ollama).unwrap());
        assert!(find().await.unwrap().is_none());
        store
            .write(move |ctx| model_servers::remove(ctx, id))
            .await
            .unwrap();
        assert!(!store.read(model_servers::seeks_ollama).unwrap());
        assert!(find().await.unwrap().is_none(), "removed is removed");
        assert_eq!(store.read(model_servers::list).unwrap().len(), 1);
    }
}

/// Another server that has the name, or a full list, doesn't make it look
/// and log again at every start.
#[test]
fn a_found_ollama_gets_past_a_taken_name_but_not_a_full_list() {
    let address = ServerAddress::parse("http://127.0.0.1:11434").unwrap();
    let find = |store: &Store| {
        let at = address.clone();
        store.write_blocking(move |ctx| model_servers::add_found(ctx, "Ollama", &at))
    };
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    add(&store, "Ollama", "https://192.0.2.7:11434").unwrap();
    let found = find(&store).unwrap().unwrap();
    assert_eq!(found.name, "127.0.0.1:11434");
    assert!(!store.read(model_servers::seeks_ollama).unwrap());

    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    for port in 1..=MAX_SERVERS {
        add(&store, "", &format!("https://192.0.2.7:{port}")).unwrap();
    }
    assert!(!store.read(model_servers::seeks_ollama).unwrap());
    assert!(find(&store).unwrap().is_none());
}
