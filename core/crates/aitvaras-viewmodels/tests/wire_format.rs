//! The serialized patches, pinned. This JSON is what the remote path will
//! send (D6), so a change here is a protocol change: review the snapshot
//! diff like an API change.
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_agents::{AgentEvent, RequestId, RequestKind, ToolStatus};
use aitvaras_model::ProjectId;
use aitvaras_viewmodels::{
    ChatAgent, ChatState, DemoAction, TranscriptItem, TranscriptLive, TranscriptPatch,
    WindowRequest,
};
use common::chat::{ChatsMirror, TranscriptMirror, open_chats};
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

/// A transcript with every kind of row, as a fresh subscription loads it,
/// the chats list, and the patches that only arrive later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_patches_as_json() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(
            &ProjectId::GENERAL.to_string(),
            ChatAgent::ClaudeCode,
            "Fix the build",
        )
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 20 }, mirror.clone())
        .unwrap();

    agent.emit(AgentEvent::Message {
        item: "m1".into(),
        role: aitvaras_agents::Role::Assistant,
        text: "Looking at the logs.".into(),
        input: None,
        commentary: true,
    });
    agent.emit(AgentEvent::ToolStarted {
        call: "c1".into(),
        name: "Read".into(),
        input: serde_json::json!({ "file_path": "/tmp/project/build.log" }),
    });
    agent.emit(AgentEvent::ToolFinished {
        call: "c1".into(),
        status: ToolStatus::Succeeded,
        output: serde_json::json!("error: missing semicolon"),
    });
    agent.request("r1", "Bash");
    let card = |w: &common::chat::Transcript| {
        w.rows.iter().find_map(|row| match &row.item {
            TranscriptItem::Approval {
                card_id: Some(card),
                actionable: true,
                ..
            } => Some(card.clone()),
            _ => None,
        })
    };
    mirror
        .deliveries
        .until(|| card(&mirror.window()).is_some())
        .await;
    core.deny(&card(&mirror.window()).unwrap(), Some("Not that".into()))
        .await
        .unwrap();
    agent.emit(AgentEvent::ToolFinished {
        call: "call-r1".into(),
        status: ToolStatus::Denied {
            reason: "Not that".into(),
        },
        output: serde_json::Value::Null,
    });
    agent.emit(AgentEvent::Request {
        id: RequestId("p1".into()),
        call: None,
        kind: RequestKind::Plan {
            text: "1. Add the semicolon".into(),
        },
    });
    mirror
        .deliveries
        .until(|| {
            mirror.window().rows.iter().any(|row| {
                matches!(
                    &row.item,
                    TranscriptItem::Plan {
                        actionable: true,
                        ..
                    }
                )
            }) && mirror.window().rows.iter().any(|row| {
                matches!(
                    &row.item,
                    TranscriptItem::Tool {
                        state: aitvaras_viewmodels::ToolRowState::Denied,
                        ..
                    }
                )
            }) && mirror.window().rows.iter().any(|row| {
                // The card's row is updated after the denial on its own;
                // the snapshot below must not race it.
                matches!(&row.item, TranscriptItem::Approval { answered: true, .. })
            })
        })
        .await;

    let fresh = TranscriptMirror::new();
    let _fresh = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 20 }, fresh.clone())
        .unwrap();
    fresh
        .deliveries
        .until(|| fresh.deliveries.count() == 1)
        .await;
    insta::assert_json_snapshot!("transcript_reset", fresh.patches());

    let list = ChatsMirror::new();
    let _list = core.subscribe_chats(list.clone());
    list.deliveries.until(|| list.deliveries.count() == 1).await;
    insta::assert_json_snapshot!("chats", list.chats());

    // The patches that only follow a Reset, built by hand so their order
    // doesn't depend on timing.
    let later = vec![
        TranscriptPatch::Update {
            rows: vec![fresh.window().rows[0].clone()],
        },
        TranscriptPatch::TrimFront { count: 2 },
        TranscriptPatch::Counts {
            total: 40,
            newer: 3,
        },
        TranscriptPatch::Live {
            live: TranscriptLive {
                state: ChatState::Running,
                streaming: Some("Adding the".into()),
            },
        },
    ];
    insta::assert_json_snapshot!("transcript_later", later);
    core.shutdown().await;
}
