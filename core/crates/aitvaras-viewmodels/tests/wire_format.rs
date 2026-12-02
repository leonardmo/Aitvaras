//! The serialized patches, pinned. This JSON is what the remote path will
//! send (D6), so a change here is a protocol change: review the snapshot
//! diff like an API change.
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_viewmodels::{DemoAction, WindowRequest};
use common::{ActivityMirror, ApprovalsMirror, ProjectsMirror, open};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patches_as_json() {
    let h = open().await;
    let project = h.core.create_project("Garden").await.unwrap();

    let projects = ProjectsMirror::new();
    let cards = ApprovalsMirror::new();
    let log = ActivityMirror::new();
    let _p = h.core.subscribe_projects(projects.clone());
    let _c = h.core.subscribe_approvals(cards.clone());
    let _l = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 10 }, log.clone());
    projects
        .deliveries
        .until(|| projects.deliveries.count() == 1)
        .await;
    log.deliveries.until(|| log.deliveries.count() == 1).await;

    h.core
        .run_demo(DemoAction::WriteNote, Some(project.id.clone()))
        .unwrap();
    cards.deliveries.until(|| cards.cards().len() == 1).await;
    let card = cards.cards()[0].clone();
    h.core
        .deny(&card.id, Some("Not today".into()))
        .await
        .unwrap();
    log.deliveries.until(|| log.window().total == 1).await;
    cards.deliveries.until(|| cards.cards().is_empty()).await;

    insta::assert_json_snapshot!("projects", *projects.batches.lock().unwrap());
    insta::assert_json_snapshot!("approvals", *cards.batches.lock().unwrap());
    insta::assert_json_snapshot!("activity", log.patches());
}
