//! Settings (#232): patches keep an app's copy equal to a fresh load, every
//! change passes the policy and is in the activity log, and search finds
//! every setting.

mod common;

use aitvaras_model::settings::{REGISTRY, id};
use aitvaras_viewmodels::CoreError;
use aitvaras_viewmodels::chats::ChatMode;
use aitvaras_viewmodels::settings::{SettingRow, SettingsPage};
use common::{Harness, SettingsMirror, open};
use proptest::prelude::*;

async fn fresh(h: &Harness, project: Option<&str>) -> Vec<SettingRow> {
    let mirror = SettingsMirror::new();
    let _sub = h
        .core
        .subscribe_settings(project, mirror.clone())
        .expect("subscribe");
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;
    mirror.rows()
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_as_json() {
    let h = open().await;
    let project = h.core.create_project("Thesis").await.unwrap();
    h.core
        .set_setting(id::CHATS_MODE, None, Some("\"ask\""), None)
        .await
        .unwrap();
    h.core
        .set_setting(
            id::PROJECT_AGENT,
            Some(&project.id),
            Some("\"codex\""),
            None,
        )
        .await
        .unwrap();
    let rows = fresh(&h, Some(&project.id)).await;
    assert_eq!(rows.len(), REGISTRY.len());
    insta::assert_json_snapshot!("settings", rows);
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_are_logged_and_reach_the_screen() {
    let h = open().await;
    let mirror = SettingsMirror::new();
    let _sub = h.core.subscribe_settings(None, mirror.clone()).unwrap();
    mirror
        .deliveries
        .until(|| mirror.value(id::CHATS_MODEL).is_some())
        .await;
    assert_eq!(mirror.value(id::CHATS_MODEL).unwrap(), "\"\"");
    // No project: no project rows.
    assert!(mirror.value(id::PROJECT_MODE).is_none());

    h.core
        .set_setting(id::CHATS_MODEL, None, Some("\"opus\""), None)
        .await
        .unwrap();
    h.core
        .set_setting(id::APPEARANCE_ALWAYS_ANIMATE, None, Some("true"), None)
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| {
            mirror.value(id::CHATS_MODEL).as_deref() == Some("\"opus\"")
                && mirror.value(id::APPEARANCE_ALWAYS_ANIMATE).as_deref() == Some("true")
        })
        .await;
    h.core
        .set_setting(id::CHATS_MODEL, None, None, None)
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.value(id::CHATS_MODEL).as_deref() == Some("\"\""))
        .await;
    assert_eq!(mirror.rows(), fresh(&h, None).await);

    let log = h.core.search_activity("Model".into(), 10).await.unwrap();
    let summaries: Vec<_> = log.hits.iter().map(|hit| hit.summary.as_str()).collect();
    assert!(summaries.contains(&"Set Model to opus"), "{summaries:?}");
    assert!(
        summaries.contains(&"Reset Model to its default"),
        "{summaries:?}"
    );
    let log = h
        .core
        .search_activity("animations".into(), 10)
        .await
        .unwrap();
    assert_eq!(
        log.hits[0].summary,
        "Set Play animations even with Reduce Motion to on"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_requests_are_refused_and_logged_as_refused() {
    let h = open().await;
    let invalid = |result: Result<(), CoreError>| {
        assert!(
            matches!(result, Err(CoreError::Invalid { .. })),
            "{result:?}"
        );
    };
    invalid(h.core.set_setting("no.such", None, Some("1"), None).await);
    invalid(
        h.core
            .set_setting(id::CHATS_MODE, None, Some("\"turbo\""), None)
            .await,
    );
    invalid(
        h.core
            .set_setting(id::CHATS_MODE, None, Some("not json"), None)
            .await,
    );
    invalid(
        h.core
            .set_setting(id::ACTIVITY_CLEAR, None, Some("7"), None)
            .await,
    );
    invalid(
        h.core
            .set_setting(id::PROJECT_MODE, None, Some("\"ask\""), None)
            .await,
    );
    let gone = "0190a0b0-0000-7000-8000-000000000000";
    invalid(
        h.core
            .set_setting(id::PROJECT_MODE, Some(gone), Some("\"ask\""), None)
            .await,
    );
    assert!(matches!(
        h.core
            .set_setting(id::PROJECT_MODE, Some("bogus"), Some("\"ask\""), None)
            .await,
        Err(CoreError::NotFound { .. })
    ));
    let rows = fresh(&h, None).await;
    assert!(rows.iter().all(|row| row.is_default), "nothing changed");
}

#[tokio::test(flavor = "multi_thread")]
async fn new_chats_follow_the_settings() {
    let h = open().await;
    let project = h.core.create_project("Site").await.unwrap();
    let defaults = h.core.new_chat_defaults(&project.id).await.unwrap();
    assert_eq!(
        (defaults.agent.as_str(), defaults.mode),
        ("claude", ChatMode::Auto)
    );

    h.core
        .set_setting(id::CHATS_MODE, None, Some("\"ask\""), None)
        .await
        .unwrap();
    h.core
        .remember_chat_choice(&project.id, id::CHATS_EFFORT, "high")
        .await
        .unwrap();
    let defaults = h.core.new_chat_defaults(&project.id).await.unwrap();
    assert_eq!(
        (defaults.effort.as_str(), defaults.mode),
        ("high", ChatMode::Ask)
    );

    h.core
        .set_setting(id::PROJECT_EFFORT, Some(&project.id), Some("\"low\""), None)
        .await
        .unwrap();
    assert_eq!(
        h.core.new_chat_defaults(&project.id).await.unwrap().effort,
        "low"
    );
    assert!(matches!(
        h.core
            .remember_chat_choice(&project.id, id::CHATS_AGENT, "gpt")
            .await,
        Err(CoreError::Invalid { .. })
    ));
}

#[test]
fn search_finds_every_setting_and_says_where() {
    let hits = aitvaras_viewmodels::settings::search("full access");
    let mode = hits
        .iter()
        .find(|hit| hit.setting_id.as_deref() == Some(id::CHATS_MODE))
        .unwrap();
    assert_eq!(mode.place, "Chats › New chats");
    assert_eq!(mode.page, SettingsPage::Chats);
    let project = hits
        .iter()
        .find(|hit| hit.setting_id.as_deref() == Some(id::PROJECT_MODE))
        .unwrap();
    assert_eq!(
        project.page,
        SettingsPage::Project,
        "found off the Settings page too"
    );
    for def in REGISTRY {
        let hits = aitvaras_viewmodels::settings::search(def.name);
        assert!(
            hits.iter()
                .any(|hit| hit.setting_id.as_deref() == Some(def.id)),
            "{}",
            def.id
        );
    }
}

#[derive(Clone, Debug)]
enum Step {
    Set(usize, usize),
    Reset(usize),
    Project,
}

/// Settings with values a step may pick, as JSON.
const CHOICES: &[(&str, &[&str])] = &[
    (id::CHATS_MODE, &["\"ask\"", "\"auto\""]),
    (id::CHATS_MODEL, &["\"\"", "\"opus\""]),
    (id::APPEARANCE_MODE, &["\"dark\"", "\"light\""]),
    (id::APPEARANCE_ALWAYS_ANIMATE, &["true", "false"]),
    (id::PROJECT_MODE, &["\"ask\"", "\"auto\""]),
    (id::PROJECT_AGENT, &["\"codex\""]),
];

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (0..CHOICES.len(), 0usize..3).prop_map(|(s, v)| Step::Set(s, v)),
        2 => (0..CHOICES.len()).prop_map(Step::Reset),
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
            let project = h.core.create_project("A").await.unwrap().id;
            let mirror = SettingsMirror::new();
            let _sub = h.core.subscribe_settings(Some(&project), mirror.clone()).unwrap();
            mirror.deliveries.until(|| mirror.deliveries.count() >= 1).await;
            for step in steps {
                let in_project = |setting: &str| setting.starts_with("project.").then_some(project.as_str());
                // Results don't matter: refused steps change nothing.
                let _ = match step {
                    Step::Set(s, v) => {
                        let (setting, values) = CHOICES[s];
                        let value = values[v % values.len()];
                        h.core.set_setting(setting, in_project(setting), Some(value), None).await
                    }
                    Step::Reset(s) => {
                        let setting = CHOICES[s].0;
                        h.core.set_setting(setting, in_project(setting), None, None).await
                    }
                    Step::Project => h.core.create_project("B").await.map(drop),
                };
            }
            let truth = fresh(&h, Some(&project)).await;
            mirror.deliveries.until(|| mirror.rows() == truth).await;
        });
    }
}

/// The notification switches hold for everything this device posts; a card
/// is still there when its notification isn't.
#[tokio::test(flavor = "multi_thread")]
async fn notifications_follow_the_users_switches() {
    let dir = tempfile::tempdir().unwrap();
    let posted = aitvaras_testkit::RecordingNotifier::new();
    let mut config = aitvaras_viewmodels::CoreConfig::new(dir.path().join("core.sqlite"));
    config.agents = aitvaras_viewmodels::AgentSource::Disabled;
    let core = aitvaras_viewmodels::Core::open(config, posted.clone())
        .await
        .unwrap();
    let project = core.create_project("Thesis").await.unwrap();
    // Posted right after its card is stored, so the count is polled; the
    // one that must not come gets a moment to.
    let card = async |count: usize| {
        core.run_demo(
            aitvaras_viewmodels::DemoAction::WriteNote,
            Some(project.id.clone()),
        )
        .unwrap();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while core
            .store()
            .read(aitvaras_store::approvals::pending)
            .unwrap()
            .len()
            < count
            || posted.posted().len() < count.min(2)
        {
            assert!(tokio::time::Instant::now() < deadline, "no card");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    let set = async |setting: &str| {
        let done = core.set_setting(setting, None, Some("false"), None).await;
        done.unwrap();
    };
    card(1).await;
    set(id::NOTIFICATIONS_SOUND).await;
    card(2).await;
    set(id::NOTIFICATIONS).await;
    card(3).await;
    let silent: Vec<bool> = posted.posted().iter().map(|n| n.silent).collect();
    assert_eq!(silent, [false, true], "and none for the third");
    core.shutdown().await;
}

/// #637: a project's fixed model is kept as the name its CLI offers the
/// newest model of a kind under. The list an app picks from names that
/// kind per model, so the project page finds the setting's model again.
#[tokio::test(flavor = "multi_thread")]
async fn a_default_model_is_found_again_in_the_list() {
    let h = open().await;
    let project = h.core.create_project("Thesis").await.unwrap();
    let models = serde_json::json!([
        { "id": "big-1", "aliases": ["big"], "name": "Big 1", "more": false, "description": "", "efforts": [], "default_effort": null, "default": false },
        { "id": "old-1", "aliases": [], "name": "Old 1", "more": true, "description": "", "efforts": [], "default_effort": null, "default": false },
    ])
    .to_string();
    h.core
        .store()
        .write(move |ctx| aitvaras_store::agent_models::save(ctx, "claude", "", &models))
        .await
        .unwrap();
    let listed = h
        .core
        .agent_models(aitvaras_viewmodels::chats::ChatAgent::ClaudeCode)
        .await
        .unwrap();
    for (picked, kept) in [("big-1", "big"), ("old-1", "old-1")] {
        let value = serde_json::Value::from(picked).to_string();
        h.core
            .set_setting(id::PROJECT_MODEL, Some(&project.id), Some(&value), None)
            .await
            .unwrap();
        let rows = fresh(&h, Some(&project.id)).await;
        let row = rows.iter().find(|row| row.id == id::PROJECT_MODEL).unwrap();
        let stored: String = serde_json::from_str(&row.value_json).unwrap();
        assert_eq!(stored, kept);
        let found: Vec<_> = listed
            .iter()
            .filter(|model| model.id == stored || model.kind.as_deref() == Some(&stored))
            .map(|model| model.id.as_str())
            .collect();
        assert_eq!(found, [picked]);
    }
}
