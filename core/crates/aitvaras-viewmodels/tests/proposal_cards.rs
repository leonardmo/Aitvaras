//! Configuration proposals in a chat: a card while it needs the user, then
//! the record on the call that made it (chat.md, "Turns, activity and cards").
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_agents::{AgentEvent, ToolStatus, TurnOrigin, TurnOutcome};
use aitvaras_model::settings::id::APPEARANCE_MODE;
use aitvaras_model::{ChatId, ProjectId, Provenance, Trigger};
use aitvaras_store::proposals::{self, ChangeRequest};
use aitvaras_viewmodels::proposals::{ProposalAnswer, ProposalLineView};
use aitvaras_viewmodels::{ChatAgent, ChatState, TranscriptItem, WindowRequest};
use common::chat::{ChatsMirror, Transcript, TranscriptMirror, open_chats};
use serde_json::json;

const PROPOSE: &str = "mcp__aitvaras__aitvaras_propose_configuration";

fn lines(window: &Transcript) -> Vec<Option<ProposalLineView>> {
    window
        .rows
        .iter()
        .filter_map(|row| match &row.item {
            TranscriptItem::Tool { proposal, .. } => Some(proposal.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_proposal_leaves_the_chat_and_stays_in_the_details() {
    let c = open_chats().await;
    let core = &c.h.core;
    let list = ChatsMirror::new();
    let _list = core.subscribe_chats(list.clone());
    let chat = core
        .start_chat(
            &ProjectId::GENERAL.to_string(),
            ChatAgent::ClaudeCode,
            "Use dark mode",
        )
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 50 }, mirror.clone())
        .unwrap();
    let agent = c.launcher.latest().await;
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::User,
    });

    let chat_id: ChatId = chat.parse().unwrap();
    let id = core
        .store()
        .write(move |ctx| {
            let provenance = Provenance {
                chat: Some(chat_id),
                input: Some("turn".into()),
                trigger: Trigger::Agent,
                ..Provenance::default()
            };
            let change = ChangeRequest::Setting {
                setting: APPEARANCE_MODE.into(),
                value: json!("dark"),
                project: None,
            };
            proposals::stage(ctx, chat_id, ProjectId::GENERAL, provenance, vec![change])
        })
        .await
        .unwrap();
    let other = core
        .start_chat(
            &ProjectId::GENERAL.to_string(),
            ChatAgent::ClaudeCode,
            "Another chat",
        )
        .await
        .unwrap();
    let other: ChatId = other.parse().unwrap();
    let foreign = core
        .store()
        .write(move |ctx| {
            let provenance = Provenance {
                chat: Some(other),
                input: Some("turn".into()),
                trigger: Trigger::Agent,
                ..Provenance::default()
            };
            let change = ChangeRequest::Setting {
                setting: APPEARANCE_MODE.into(),
                value: json!("light"),
                project: None,
            };
            proposals::stage(ctx, other, ProjectId::GENERAL, provenance, vec![change])
        })
        .await
        .unwrap();
    // One call that made the proposal, one whose answer names none, and one
    // that names another chat's.
    for (call, output) in [
        ("c1", format!("It is in the chat. Proposal ID: {id}")),
        (
            "c2",
            "This turn already has a proposal. Proposal ID: none".into(),
        ),
        ("c3", format!("Proposal ID: {foreign}")),
    ] {
        agent.emit(AgentEvent::ToolStarted {
            call: call.into(),
            name: PROPOSE.into(),
            input: json!({"changes": []}),
        });
        agent.emit(AgentEvent::ToolFinished {
            call: call.into(),
            status: ToolStatus::Succeeded,
            output: output.into(),
        });
    }
    agent.emit(AgentEvent::TurnEnded {
        inputs: Vec::new(),
        outcome: TurnOutcome::Completed,
        without_answer: false,
        fork_point: None,
    });

    // The turn is over, and the card still waits.
    let waits = || {
        list.get(&chat)
            .is_some_and(|c| c.proposal_waits && c.state != ChatState::Running)
    };
    list.deliveries.until(waits).await;
    let answered = |answer| {
        let line = lines(&mirror.window()).into_iter().next().flatten();
        line.is_some_and(|line| line.answer == answer)
    };
    mirror
        .deliveries
        .until(|| answered(ProposalAnswer::Waiting) && lines(&mirror.window()).len() == 3)
        .await;
    let window = mirror.window();
    assert_eq!(window.live.as_ref().unwrap().proposals.len(), 1);
    assert_eq!(lines(&window)[1..], [None, None]);

    core.decide_proposal(&id.to_string(), 1, false, Vec::new())
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| answered(ProposalAnswer::Rejected))
        .await;
    list.deliveries
        .until(|| list.get(&chat).is_some_and(|c| !c.proposal_waits))
        .await;
    let window = mirror.window();
    assert!(window.live.as_ref().unwrap().proposals.is_empty());
    let line = lines(&window)[0].clone().unwrap();
    assert_eq!(line.changes[0].after, "dark");
    assert!(!line.may_repeat);

    // A screen opened later, as after a restart, doesn't bring it back.
    let later = TranscriptMirror::new();
    let _later = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 50 }, later.clone())
        .unwrap();
    later.deliveries.until(|| later.window().total > 0).await;
    assert!(later.window().live.as_ref().unwrap().proposals.is_empty());

    core.allow_proposal_again(&line.id, line.revision, None)
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| {
            lines(&mirror.window())[0]
                .as_ref()
                .is_some_and(|line| line.may_repeat)
        })
        .await;
    core.shutdown().await;
}
