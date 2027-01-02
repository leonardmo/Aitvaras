//! Configuration proposals in a chat: a card while it needs the user, then
//! the record on the call that made it (chat.md, "Turns, activity and cards").
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_agents::{AgentEvent, ToolStatus, TurnOrigin, TurnOutcome};
use aitvaras_model::settings::id::APPEARANCE_MODE;
use aitvaras_model::{ChatId, ProjectId, Provenance, Trigger};
use aitvaras_store::StoreError;
use aitvaras_store::proposals::{self, ChangeRequest};
use aitvaras_store::subchats::{self, Ask, AskKind};
use aitvaras_viewmodels::proposals::{ProposalAnswer, ProposalLineView};
use aitvaras_viewmodels::{ChatAgent, ChatState, TranscriptItem, TurnPhase, WindowRequest};
use common::chat::{ChatsMirror, SubchatsMirror, Transcript, TranscriptMirror, open_chats};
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

/// Which calls are among the turn's details.
fn details(window: &Transcript) -> Vec<bool> {
    let calls = window
        .rows
        .iter()
        .filter(|row| matches!(row.item, TranscriptItem::Tool { .. }));
    calls.map(|row| row.details).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_proposal_stays_as_a_line_that_can_allow_it_again() {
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
    // One call that made the proposal, one whose answer names none, one that
    // names another chat's, and one refused because of an earlier no.
    for (call, output) in [
        ("c1", format!("It is in the chat. Proposal ID: {id}")),
        (
            "c2",
            "This turn already has a proposal. Proposal ID: none".into(),
        ),
        ("c3", format!("Proposal ID: {foreign}")),
        ("c4", StoreError::TurnedDown(id).to_string()),
    ] {
        agent.emit(AgentEvent::ToolStarted {
            call: call.into(),
            name: PROPOSE.into(),
            input: json!({"changes": []}),
        });
        agent.emit(AgentEvent::ToolFinished {
            call: call.into(),
            status: if call == "c4" {
                ToolStatus::Failed
            } else {
                ToolStatus::Succeeded
            },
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
        .until(|| answered(ProposalAnswer::Waiting) && lines(&mirror.window()).len() == 4)
        .await;
    let window = mirror.window();
    assert_eq!(window.live.as_ref().unwrap().proposals.len(), 1);
    assert_eq!(lines(&window)[1..3], [None, None]);
    assert_eq!(details(&window), [true, true, true, true]);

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
    assert!(!line.may_repeat && line.turned_down && !line.refused);
    // The refused call says so itself, and both lines stay in the chat.
    let refused = lines(&window)[3].clone().unwrap();
    assert!(refused.refused && refused.turned_down);
    assert_eq!((&refused.id, refused.revision), (&line.id, line.revision));
    assert_eq!(details(&window), [false, true, true, false]);
    // Nor does the panel take them: an app draws no row for those.
    let mut calls = window.rows.iter();
    assert!(!calls.any(|row| {
        matches!(
            &row.item,
            TranscriptItem::Tool {
                proposal: Some(_),
                ..
            }
        ) && row.grouped
    }));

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
                .is_some_and(|line| line.may_repeat && line.turned_down)
        })
        .await;
    // Once it is made again, the lines are details like the rest.
    core.store()
        .write(move |ctx| {
            let provenance = Provenance {
                chat: Some(chat_id),
                input: Some("later".into()),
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
    mirror
        .deliveries
        .until(|| details(&mirror.window()) == [true, true, true, true])
        .await;
    core.shutdown().await;
}

/// The line says whose no it was, and a turn with nothing else to list has no
/// details.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_with_only_a_declined_proposal_has_no_details() {
    for by_parent in [false, true] {
        let c = open_chats().await;
        let core = &c.h.core;
        let project = ProjectId::GENERAL.to_string();
        let chat = core
            .start_chat(&project, ChatAgent::ClaudeCode, "Use dark mode")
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
        let chat: ChatId = chat.parse().unwrap();
        let id = core
            .store()
            .write(move |ctx| {
                let provenance = Provenance {
                    chat: Some(chat),
                    input: Some("turn".into()),
                    trigger: Trigger::Agent,
                    ..Provenance::default()
                };
                let change = ChangeRequest::Setting {
                    setting: APPEARANCE_MODE.into(),
                    value: json!("dark"),
                    project: None,
                };
                proposals::stage(ctx, chat, ProjectId::GENERAL, provenance, vec![change])
            })
            .await
            .unwrap();
        agent.emit(AgentEvent::ToolStarted {
            call: "c1".into(),
            name: PROPOSE.into(),
            input: json!({"changes": []}),
        });
        agent.emit(AgentEvent::ToolFinished {
            call: "c1".into(),
            status: ToolStatus::Succeeded,
            output: format!("Proposal ID: {id}").into(),
        });
        agent.emit(AgentEvent::TurnEnded {
            inputs: Vec::new(),
            outcome: TurnOutcome::Completed,
            without_answer: false,
            fork_point: None,
        });
        // Whether it has details, and something open.
        let shows = || {
            let rows = mirror.window().rows;
            let activity = rows.into_iter().find_map(|row| row.activity);
            activity
                .filter(|activity| activity.phase == TurnPhase::Finished)
                .map(|activity| (activity.has_details, activity.open))
        };
        // While it waits, the call is a detail and the box amber.
        mirror
            .deliveries
            .until(|| shows() == Some((true, true)))
            .await;

        if by_parent {
            let decline = core.store().write(move |ctx| {
                let ask = Ask {
                    ask: id,
                    chat,
                    other: ChatId(uuid::Uuid::from_u128(77)),
                    kind: AskKind::Proposal,
                    until_ms: None,
                };
                subchats::open_ask(ctx, &ask)?;
                proposals::decline(ctx, chat, id)
            });
            assert!(decline.await.unwrap());
        } else {
            core.decide_proposal(&id.to_string(), 1, false, Vec::new())
                .await
                .unwrap();
        }
        mirror
            .deliveries
            .until(|| shows() == Some((false, false)))
            .await;
        let window = mirror.window();
        assert_eq!(details(&window), [false]);
        let line = lines(&window)[0].clone().unwrap();
        assert_eq!((line.turned_down, line.by_parent), (true, by_parent));

        // Allowed and made again, the old line is a detail like the rest.
        core.store()
            .write(move |ctx| {
                proposals::allow_again(ctx, id, 1)?;
                let provenance = Provenance {
                    chat: Some(chat),
                    input: Some("next".into()),
                    trigger: Trigger::Agent,
                    ..Provenance::default()
                };
                let change = ChangeRequest::Setting {
                    setting: APPEARANCE_MODE.into(),
                    value: json!("dark"),
                    project: None,
                };
                proposals::stage(ctx, chat, ProjectId::GENERAL, provenance, vec![change])
            })
            .await
            .unwrap();
        mirror
            .deliveries
            .until(|| shows() == Some((true, true)))
            .await;
    }
}

/// A proposal waits in the bar over other chats until it is decided. One that
/// the chat's parent decides doesn't: the user isn't asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposal_waits_over_other_chats_unless_the_parent_decides_it() {
    let c = open_chats().await;
    let core = &c.h.core;
    let waiting = SubchatsMirror::new();
    let _sub = core.subscribe_waiting(waiting.clone());
    let project = ProjectId::GENERAL.to_string();
    let propose = async |by_parent: bool| {
        let chat = core
            .start_chat(&project, ChatAgent::ClaudeCode, "Use dark mode")
            .await
            .unwrap();
        let id: ChatId = chat.parse().unwrap();
        let stage = core.store().write(move |ctx| {
            let provenance = Provenance {
                chat: Some(id),
                input: Some("turn".into()),
                trigger: Trigger::Agent,
                ..Provenance::default()
            };
            let change = ChangeRequest::Setting {
                setting: APPEARANCE_MODE.into(),
                value: json!("dark"),
                project: None,
            };
            let ask = proposals::stage(ctx, id, ProjectId::GENERAL, provenance, vec![change])?;
            if by_parent {
                let ask = Ask {
                    ask,
                    chat: id,
                    other: ChatId(uuid::Uuid::from_u128(77)),
                    kind: AskKind::Proposal,
                    until_ms: Some(u64::from(u32::MAX) * 1_000),
                };
                subchats::open_ask(ctx, &ask)?;
            }
            Ok::<_, StoreError>(ask)
        });
        (chat, stage.await.unwrap())
    };
    let (held, _) = propose(true).await;
    let (chat, proposal) = propose(false).await;
    waiting
        .deliveries
        .until(|| {
            waiting
                .get(&chat)
                .is_some_and(|row| row.proposals.len() == 1)
        })
        .await;
    assert!(waiting.get(&held).is_none(), "its parent decides");
    core.decide_proposal(&proposal.to_string(), 1, false, Vec::new())
        .await
        .unwrap();
    waiting
        .deliveries
        .until(|| waiting.get(&chat).is_none())
        .await;
    core.shutdown().await;
}
