//! The search service of a device (#515).

#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::search::{SearchProvider, SearchService};
use aitvaras_store::{Change, web_search};

#[test]
fn the_one_service_is_kept_until_it_is_replaced_or_removed() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let mut changes = store.subscribe();
    assert_eq!(store.read(web_search::get).unwrap(), None);
    let own = SearchService::new(SearchProvider::Searxng, "localhost:8888").unwrap();
    let brave = SearchService::new(SearchProvider::Brave, "").unwrap();
    for service in [own, brave.clone()] {
        let kept = service.clone();
        store
            .write_blocking(move |ctx| web_search::set(ctx, Some(&service)))
            .unwrap();
        assert_eq!(changes.try_recv().unwrap(), Change::WebSearch);
        assert_eq!(store.read(web_search::get).unwrap(), Some(kept));
    }
    drop(store);
    let store = common::open(dir.path(), 1).store;
    assert_eq!(store.read(web_search::get).unwrap(), Some(brave));
    store
        .write_blocking(|ctx| web_search::set(ctx, None))
        .unwrap();
    assert_eq!(store.read(web_search::get).unwrap(), None);
}
