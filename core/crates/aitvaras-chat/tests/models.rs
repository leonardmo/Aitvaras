//! The model and effort a chat runs with (#282).

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::transcript::Row;
use aitvaras_agents::{AgentKind, ModelInfo};
use aitvaras_chat::{ChatError, ModelState, StartOptions};
use aitvaras_model::ProjectId;
use common::{FakeLauncher, setup};

const CLAUDE: AgentKind = AgentKind::Claude;

fn model(id: &str, default: bool, efforts: &[&str]) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        efforts: efforts.iter().map(|e| (*e).to_owned()).collect(),
        default_effort: efforts.first().map(|e| (*e).to_owned()),
        default,
        more: false,
    }
}

fn launcher() -> Arc<FakeLauncher> {
    let launcher = Arc::new(FakeLauncher::default());
    *launcher.models.lock().unwrap() = vec![
        model("big-1", true, &["low", "high"]),
        model("small-1", false, &[]),
    ];
    *launcher.version.lock().unwrap() = Some("1.0.0".into());
    launcher
}

fn with(model: &str, effort: &str) -> StartOptions {
    StartOptions {
        model: Some(model.into()),
        effort: Some(effort.into()),
        ..StartOptions::default()
    }
}

#[tokio::test]
async fn the_list_is_read_again_only_when_the_cli_changed() {
    let launcher = launcher();
    let s = setup(launcher.clone()).await;
    assert!(s.service.agent_models(CLAUDE).await.unwrap().is_empty());
    let models = s.service.refresh_models(CLAUDE, false).await.unwrap();
    assert_eq!(models.len(), 2);
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    assert_eq!(
        launcher.model_reads.load(Ordering::SeqCst),
        1,
        "same version"
    );
    *launcher.version.lock().unwrap() = Some("1.1.0".into());
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    assert_eq!(
        launcher.model_reads.load(Ordering::SeqCst),
        2,
        "a new version"
    );
    assert_eq!(s.service.agent_models(CLAUDE).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_new_chat_runs_with_the_chosen_model_and_the_project_remembers_it() {
    let launcher = launcher();
    let s = setup(launcher.clone()).await;
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hello", with("big-1", "high"))
        .await
        .unwrap();
    s.wait_until("the launch", |_| (launcher.launched() > 0).then_some(()))
        .await;
    assert_eq!(
        launcher.chat_models.lock().unwrap().clone(),
        [("big-1".to_owned(), "high".to_owned())]
    );
    let record = s.chat(chat);
    assert_eq!(
        (record.model.as_str(), record.effort.as_str()),
        ("big-1", "high")
    );

    // The next chat in the project starts with the same choice.
    launcher.latest().end_turn();
    s.finish_turn(chat, None).await;
    let next = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Again", StartOptions::default())
        .await
        .unwrap();
    assert_eq!(s.chat(next).model, "big-1");
    assert_eq!(s.chat(next).effort, "high");
}

#[tokio::test]
async fn without_a_choice_the_default_model_is_pinned() {
    let launcher = launcher();
    let s = setup(launcher.clone()).await;
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hello", StartOptions::default())
        .await
        .unwrap();
    assert_eq!(s.chat(chat).model, "big-1");
    assert_eq!(s.chat(chat).effort, "low");
}

#[tokio::test]
async fn refuses_options_and_models_the_cli_doesnt_offer() {
    let launcher = launcher();
    let s = setup(launcher.clone()).await;
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    for (model, effort) in [("--model", ""), ("big-1", "-x"), ("elsewhere-1", "")] {
        let refused = s
            .service
            .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hello", with(model, effort))
            .await;
        assert!(
            matches!(refused, Err(ChatError::Invalid(_))),
            "{model} {effort}: {refused:?}"
        );
    }
    assert_eq!(launcher.launched(), 0, "nothing started");
}

#[tokio::test]
async fn a_cli_without_a_list_runs_its_default() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hello", StartOptions::default())
        .await
        .unwrap();
    assert_eq!(s.chat(chat).model, "");
    let refused = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hello", with("big-1", ""))
        .await;
    assert!(matches!(refused, Err(ChatError::Invalid(_))));
}

#[tokio::test]
async fn a_change_mid_chat_applies_from_the_next_turn() {
    let launcher = launcher();
    let s = setup(launcher.clone()).await;
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hello", with("big-1", "high"))
        .await
        .unwrap();
    s.wait_until("the launch", |_| (launcher.launched() > 0).then_some(()))
        .await;
    // While the turn runs: stored, but the running agent keeps its model.
    s.service.set_model(chat, "small-1", "high").await.unwrap();
    assert_eq!(s.chat(chat).model, "small-1");
    assert_eq!(s.chat(chat).effort, "", "small-1 has no effort levels");
    assert_eq!(launcher.launched(), 1);

    launcher.latest().end_turn();
    s.finish_turn(chat, None).await;
    s.service.send(chat, "Next").await.unwrap();
    s.wait_until("a new launch", |_| (launcher.launched() == 2).then_some(()))
        .await;
    assert_eq!(
        launcher.chat_models.lock().unwrap().last().cloned(),
        Some(("small-1".to_owned(), String::new()))
    );
    assert!(matches!(
        launcher.starts.lock().unwrap().last(),
        Some(aitvaras_agents::SessionStart::Resume { .. } | aitvaras_agents::SessionStart::New)
    ));
    // The same choice again doesn't restart the agent.
    launcher.latest().end_turn();
    s.finish_turn(chat, None).await;
    s.service.set_model(chat, "small-1", "").await.unwrap();
    s.service.send(chat, "Third").await.unwrap();
    s.wait_until("the third message", |s| {
        s.rows(chat)
            .iter()
            .any(|row| matches!(row, Row::User { text, .. } if text == "Third"))
            .then_some(())
    })
    .await;
    assert_eq!(launcher.launched(), 2);
}

#[tokio::test]
async fn a_retired_model_holds_send_until_another_is_picked() {
    let launcher = launcher();
    let s = setup(launcher.clone()).await;
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hello", with("small-1", ""))
        .await
        .unwrap();
    s.wait_until("the launch", |_| (launcher.launched() > 0).then_some(()))
        .await;
    launcher.latest().end_turn();
    s.finish_turn(chat, None).await;

    // The CLI updates and drops the model.
    *launcher.models.lock().unwrap() = vec![model("big-2", true, &["low"])];
    *launcher.version.lock().unwrap() = Some("2.0.0".into());
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    assert_eq!(
        s.service.model_state(chat).await.unwrap(),
        ModelState::Retired {
            model: "small-1".into()
        }
    );
    let refused = s.service.send(chat, "Still there?").await;
    assert!(matches!(refused, Err(ChatError::Invalid(_))), "{refused:?}");
    assert!(s.service.set_model(chat, "small-1", "").await.is_err());

    s.service.set_model(chat, "big-2", "").await.unwrap();
    assert_eq!(s.service.model_state(chat).await.unwrap(), ModelState::Ok);
    s.service.send(chat, "Still there?").await.unwrap();
}

#[tokio::test]
async fn continue_with_another_agent_takes_that_agents_model() {
    let launcher = launcher();
    let s = setup(launcher.clone()).await;
    s.service.refresh_models(CLAUDE, false).await.unwrap();
    *launcher.models.lock().unwrap() = vec![model("gpt-big", true, &["medium"])];
    s.service
        .refresh_models(AgentKind::Codex, false)
        .await
        .unwrap();
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hello", with("small-1", ""))
        .await
        .unwrap();
    s.wait_until("the launch", |_| (launcher.launched() > 0).then_some(()))
        .await;
    launcher
        .latest()
        .emit(aitvaras_agents::AgentEvent::TurnEnded {
            inputs: Vec::new(),
            outcome: aitvaras_agents::TurnOutcome::UsageLimit { resets_at: None },
            without_answer: false,
            fork_point: None,
        });
    s.finish_turn(chat, None).await;

    let seq = s.chat(chat).rows;
    s.service
        .continue_with(chat, seq, AgentKind::Codex)
        .await
        .unwrap();
    s.wait_until("Codex", |_| (launcher.launched() == 2).then_some(()))
        .await;
    assert_eq!(
        launcher.chat_models.lock().unwrap().last().cloned(),
        Some(("gpt-big".to_owned(), "medium".to_owned())),
        "Codex never gets Claude's model"
    );
    launcher.latest().end_turn();
    s.finish_turn(chat, None).await;
    s.service.send(chat, "And now?").await.unwrap();
}
