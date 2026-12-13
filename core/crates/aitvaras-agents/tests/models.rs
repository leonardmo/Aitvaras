//! The models a CLI reports (#282), read from recorded starts.

mod common;

use aitvaras_agents::{AgentKind, PermissionPolicy, SessionStart};
use aitvaras_testkit::fixture::Fixture;

#[tokio::test(start_paused = true)]
async fn claude_reports_its_models_at_start() {
    let fixture = Fixture::named("claude", "plain");
    let (agent, _replay) = common::adapter(AgentKind::Claude, &fixture, PermissionPolicy::Ask, &[]);
    assert!(agent.models().await.is_empty(), "nothing before the start");
    agent.start(SessionStart::New).await.expect("start");
    let models = agent.models().await;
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
