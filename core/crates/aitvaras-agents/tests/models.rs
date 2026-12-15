//! The models a CLI reports (#282), read from recorded starts.

mod common;

use aitvaras_agents::{Agent, AgentKind, PermissionPolicy, SessionStart};
use aitvaras_testkit::fixture::Fixture;

#[tokio::test(start_paused = true)]
async fn claude_reports_its_models_at_start() {
    let fixture = Fixture::named("claude", "plain");
    let (agent, _replay) = common::adapter(AgentKind::Claude, &fixture, PermissionPolicy::Ask, &[]);
    assert!(
        agent.models().await.unwrap().is_empty(),
        "nothing before the start"
    );
    agent.start(SessionStart::New).await.expect("start");
    let models = agent.models().await.unwrap();
    assert!(models.len() > 1, "the recorded start lists several models");
    assert_eq!(
        models.iter().filter(|m| m.default).count(),
        1,
        "one default"
    );
    assert!(
        models
            .iter()
            .all(|m| !m.id.starts_with('-') && m.id != "default"),
        "only concrete model ids: {models:?}"
    );
}

/// A Codex that answers `model/list` in two pages; the second may fail.
fn paged(second_fails: bool) -> aitvaras_agents::codex::CodexAdapter {
    use serde_json::json;
    let sink = aitvaras_testkit::sink::Sink::new(move |frame| {
        let Some(id) = frame.get("id") else {
            return vec![];
        };
        let result = match (frame["method"].as_str(), frame["params"]["cursor"].as_str()) {
            (Some("account/read"), _) => json!({ "account": { "type": "chatgpt" } }),
            (Some("thread/start"), _) => json!({ "thread": { "id": "test-thread" } }),
            (Some("model/list"), None) => {
                json!({ "data": [{ "model": "gpt-a", "isDefault": true }], "nextCursor": "2" })
            }
            (Some("model/list"), Some("2")) if second_fails => {
                return vec![json!({ "id": id, "error": { "code": -1, "message": "no" } })];
            }
            (Some("model/list"), Some("2")) => {
                json!({ "data": [{ "model": "gpt-b" }], "nextCursor": null })
            }
            _ => json!({}),
        };
        vec![json!({ "id": id, "result": result })]
    });
    aitvaras_agents::codex::CodexAdapter::new(
        std::sync::Arc::new(sink),
        common::codex_spec(PermissionPolicy::Ask),
    )
}

#[tokio::test(start_paused = true)]
async fn codex_reads_every_page() {
    let agent = paged(false);
    agent.start(SessionStart::New).await.expect("start");
    let models = agent.models().await.unwrap();
    let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["gpt-a", "gpt-b"]);
}

/// Half a list would retire the models on the missing page.
#[tokio::test(start_paused = true)]
async fn a_failed_page_fails_the_read() {
    let agent = paged(true);
    agent.start(SessionStart::New).await.expect("start");
    assert!(agent.models().await.is_err());
}
