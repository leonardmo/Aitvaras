//! Settings → MCP servers: patches keep an app's copy equal to a fresh
//! load, and the screen never carries a secret value.

mod common;

use aitvaras_viewmodels::{
    CoreError, McpServerInput, McpServerKind, McpServersPatch, McpSettingInput,
};
use common::{Harness, McpServersMirror, open};
use proptest::prelude::*;

fn input(name: &str, kind: McpServerKind, all_projects: bool) -> McpServerInput {
    let (target, args) = match kind {
        McpServerKind::Http => ("http://192.168.1.20:8080/mcp".to_owned(), vec![]),
        McpServerKind::Stdio => ("npx".to_owned(), vec!["-y".into(), "notes-mcp".into()]),
    };
    McpServerInput {
        name: name.into(),
        kind,
        target,
        args,
        settings: vec![
            McpSettingInput {
                name: "API_TOKEN".into(),
                value: None,
            },
            McpSettingInput {
                name: "REGION".into(),
                value: Some("eu".into()),
            },
        ],
        runs_locally_only: false,
        all_projects,
    }
}

/// A fresh subscription's first batch: the screen as a new app sees it.
async fn fresh(h: &Harness) -> Vec<aitvaras_viewmodels::McpServerRow> {
    let mirror = McpServersMirror::new();
    let _sub = h.core.subscribe_mcp_servers(mirror.clone());
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;
    mirror.rows()
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_as_json() {
    let h = open().await;
    let mirror = McpServersMirror::new();
    let _sub = h.core.subscribe_mcp_servers(mirror.clone());
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;
    let notes = h
        .core
        .add_mcp_server(input("notes", McpServerKind::Stdio, false))
        .await
        .unwrap();
    let project = h.core.create_project("Thesis").await.unwrap();
    h.core
        .set_mcp_server_on(&notes, &project.id, true)
        .await
        .unwrap();
    h.core
        .add_mcp_server(input("lan", McpServerKind::Http, true))
        .await
        .unwrap();
    mirror.deliveries.until(|| mirror.rows().len() == 2).await;
    let rows = fresh(&h).await;
    mirror.deliveries.until(|| mirror.rows() == rows).await;
    insta::assert_json_snapshot!("mcp_servers", rows);
    let json = serde_json::to_string(&rows).unwrap();
    assert!(json.contains("API_TOKEN") && !json.contains("\"eu\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_input_and_unknown_ids_are_reported() {
    let h = open().await;
    let bad = h
        .core
        .add_mcp_server(input("Not Valid", McpServerKind::Http, true))
        .await;
    assert!(matches!(bad, Err(CoreError::Invalid { .. })));
    let mut public = input("public", McpServerKind::Http, true);
    public.target = "http://mcp.example.com/mcp".into();
    assert!(matches!(
        h.core.add_mcp_server(public).await,
        Err(CoreError::Invalid { .. })
    ));
    h.core
        .add_mcp_server(input("lan", McpServerKind::Http, true))
        .await
        .unwrap();
    assert!(matches!(
        h.core
            .add_mcp_server(input("lan", McpServerKind::Stdio, true))
            .await,
        Err(CoreError::Invalid { .. })
    ));
    assert!(matches!(
        h.core.delete_mcp_server("nope").await,
        Err(CoreError::NotFound { .. })
    ));
}

#[derive(Clone, Debug)]
enum Step {
    Add(u8, bool),
    Delete(u8),
    Switch(u8, u8, bool),
    Project,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (0u8..4, any::<bool>()).prop_map(|(n, all)| Step::Add(n, all)),
        1 => (0u8..4).prop_map(Step::Delete),
        3 => (0u8..4, 0u8..3, any::<bool>()).prop_map(|(s, p, on)| Step::Switch(s, p, on)),
        1 => Just(Step::Project),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

    #[test]
    fn the_mirror_equals_a_fresh_load(steps in prop::collection::vec(step(), 1..12)) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let h = open().await;
            let mirror = McpServersMirror::new();
            let _sub = h.core.subscribe_mcp_servers(mirror.clone());
            mirror.deliveries.until(|| mirror.deliveries.count() >= 1).await;
            let mut servers: Vec<Option<String>> = vec![None; 4];
            let mut projects = vec![h.core.create_project("A").await.unwrap().id];
            for step in steps {
                match step {
                    Step::Add(n, all) => {
                        let kind = if n % 2 == 0 { McpServerKind::Http } else { McpServerKind::Stdio };
                        if let Ok(id) = h.core.add_mcp_server(input(&format!("s{n}"), kind, all)).await {
                            servers[n as usize] = Some(id);
                        }
                    }
                    Step::Delete(n) => {
                        if let Some(id) = servers[n as usize].take() {
                            h.core.delete_mcp_server(&id).await.unwrap();
                        }
                    }
                    Step::Switch(n, p, on) => {
                        if let (Some(id), Some(project)) = (&servers[n as usize], projects.get(p as usize)) {
                            h.core.set_mcp_server_on(id, project, on).await.unwrap();
                        }
                    }
                    Step::Project => {
                        let name = format!("P{}", projects.len());
                        projects.push(h.core.create_project(&name).await.unwrap().id);
                    }
                }
                let expected = fresh(&h).await;
                mirror.deliveries.until(|| mirror.rows() == expected).await;
            }
            // After the first batch, only small patches: never a second reset.
            let batches = mirror.batches.lock().unwrap();
            assert!(batches.iter().skip(1).flatten().all(|p| !matches!(p, McpServersPatch::Reset { .. })));
        });
    }
}
