//! Settings → Permissions (#232, #123): every "Always allow" per project,
//! and Remove passes the policy, is logged, and makes the tool ask again.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{Arc, Mutex};

use aitvaras_viewmodels::permissions::{GrantRow, PermissionsListener, PermissionsPatch};
use aitvaras_viewmodels::{CoreError, DemoAction};
use common::{ApprovalsMirror, Deliveries, Harness, open};

#[derive(Clone)]
struct GrantsMirror {
    rows: Arc<Mutex<Vec<GrantRow>>>,
    deliveries: Deliveries,
}

impl GrantsMirror {
    fn new() -> Arc<Self> {
        Arc::new(GrantsMirror {
            rows: Arc::default(),
            deliveries: Deliveries::new(),
        })
    }

    fn rows(&self) -> Vec<GrantRow> {
        self.rows.lock().expect("rows").clone()
    }
}

impl PermissionsListener for GrantsMirror {
    fn on_patches(&self, patches: Vec<PermissionsPatch>) {
        {
            let mut rows = self.rows.lock().expect("rows");
            for patch in patches {
                match patch {
                    PermissionsPatch::Reset { rows: all } => *rows = all,
                    PermissionsPatch::Insert { index, row } => rows.insert(index as usize, row),
                    PermissionsPatch::Remove { index } => {
                        rows.remove(index as usize);
                    }
                    PermissionsPatch::Update { index, row } => rows[index as usize] = row,
                }
            }
        }
        self.deliveries.bump();
    }
}

/// Approves a demo write with "Always allow in this project".
async fn always_allow(h: &Harness, project: &str) {
    let cards = ApprovalsMirror::new();
    let _c = h.core.subscribe_approvals(cards.clone());
    h.core
        .run_demo(DemoAction::WriteNote, Some(project.to_owned()))
        .unwrap();
    cards.deliveries.until(|| cards.cards().len() == 1).await;
    let card = cards.cards()[0].clone();
    h.core.approve(&card.id, true).await.unwrap();
    cards.deliveries.until(|| cards.cards().is_empty()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grants_are_listed_per_project_and_removed_through_the_policy() {
    let h = open().await;
    let mirror = GrantsMirror::new();
    let _sub = h.core.subscribe_permissions(mirror.clone());
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;
    assert!(mirror.rows().is_empty());

    let notes = h.core.create_project("Notes").await.unwrap();
    let blog = h.core.create_project("Blog").await.unwrap();
    always_allow(&h, &notes.id).await;
    always_allow(&h, &blog.id).await;
    mirror.deliveries.until(|| mirror.rows().len() == 2).await;
    let rows = mirror.rows();
    insta::assert_json_snapshot!("permissions", rows);
    assert_eq!(
        rows.iter()
            .map(|r| r.project_name.as_str())
            .collect::<Vec<_>>(),
        ["Blog", "Notes"],
        "by project name"
    );

    h.core.remove_grant(&rows[1].id).await.unwrap();
    mirror.deliveries.until(|| mirror.rows().len() == 1).await;
    assert_eq!(mirror.rows()[0].project_name, "Blog");
    let log = h.core.search_activity("allowing".into(), 10).await.unwrap();
    assert_eq!(log.hits.len(), 1, "the removal is logged");
    assert_eq!(log.hits[0].summary, "Stop always allowing demo.write_note");

    // Gone: the tool asks again in that project.
    let cards = ApprovalsMirror::new();
    let _c = h.core.subscribe_approvals(cards.clone());
    h.core
        .run_demo(DemoAction::WriteNote, Some(notes.id.clone()))
        .unwrap();
    cards.deliveries.until(|| cards.cards().len() == 1).await;

    // A second removal, a bogus id: refused.
    for bogus in [rows[1].id.as_str(), "nope"] {
        assert!(matches!(
            h.core.remove_grant(bogus).await,
            Err(CoreError::Invalid { .. })
        ));
    }
}

#[derive(Clone, Debug)]
enum Step {
    /// Always allow in the n-th project.
    Grant(usize),
    /// Remove the n-th row.
    Remove(usize),
    /// A new project; its name sorts it among the others.
    Project(&'static str),
}

fn step() -> impl proptest::strategy::Strategy<Value = Step> {
    use proptest::prelude::*;
    prop_oneof![
        3 => (0usize..4).prop_map(Step::Grant),
        2 => (0usize..4).prop_map(Step::Remove),
        1 => prop::sample::select(vec!["A", "M", "Z"]).prop_map(Step::Project),
    ]
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig { cases: 12, ..Default::default() })]

    /// A mirror built from the patches equals a fresh load, through grants,
    /// removals, grants again after removal, and projects that reorder rows.
    #[test]
    fn the_mirror_equals_a_fresh_load(steps in proptest::collection::vec(step(), 1..10)) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let h = open().await;
            let mut projects = vec![h.core.create_project("N").await.unwrap().id];
            let mirror = GrantsMirror::new();
            let _sub = h.core.subscribe_permissions(mirror.clone());
            mirror.deliveries.until(|| mirror.deliveries.count() >= 1).await;
            for step in steps {
                match step {
                    Step::Grant(n) => {
                        let project = projects[n % projects.len()].clone();
                        let rows = fresh(&h).await;
                        if !rows.iter().any(|r| r.project_id == project) {
                            always_allow(&h, &project).await;
                            mirror.deliveries.until(|| mirror.rows().len() == rows.len() + 1).await;
                        }
                    }
                    Step::Remove(n) => {
                        let rows = fresh(&h).await;
                        if !rows.is_empty() {
                            h.core.remove_grant(&rows[n % rows.len()].id).await.unwrap();
                        }
                    }
                    Step::Project(name) => {
                        projects.push(h.core.create_project(name).await.unwrap().id);
                    }
                }
            }
            let truth = fresh(&h).await;
            mirror.deliveries.until(|| mirror.rows() == truth).await;
        });
    }
}

async fn fresh(h: &Harness) -> Vec<GrantRow> {
    let mirror = GrantsMirror::new();
    let _sub = h.core.subscribe_permissions(mirror.clone());
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;
    mirror.rows()
}
