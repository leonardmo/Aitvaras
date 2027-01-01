//! The chats list and transcript screens end to end: a scripted agent, the
//! core's actions, and mirrors built only from patches.
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_agents::{AgentEvent, FailureKind, RequestId, RequestKind, RetryCause, ToolStatus};
use aitvaras_model::ProjectId;
use aitvaras_viewmodels::markdown::{ImageSource, Markdown, MdBlockKind};
use aitvaras_viewmodels::{
    AttachmentKind, ChatAgent, ChatState, CoreError, MarkerTone, QuestionAnswer, StreamChange,
    ToolRowState, TranscriptItem, TranscriptPatch, WindowRequest,
};
use common::chat::{ChatsMirror, TranscriptMirror, message, open_chats};

/// A well-formed ID that names nothing.
const NIL: &str = "00000000-0000-0000-0000-000000000000";

const TAIL: WindowRequest = WindowRequest::Tail { rows: 50 };

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_in_a_long_chat_reads_only_that_row() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::Codex, "Go")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 600 }, mirror.clone())
        .unwrap();
    // A real agent accepts the input before acting. Otherwise a late
    // acknowledgement can land inside the single-row measurement.
    mirror
        .deliveries
        .until(|| {
            matches!(
                mirror.window().rows.first().map(|r| &r.item),
                Some(TranscriptItem::User { accepted: true, .. })
            )
        })
        .await;
    agent.emit(AgentEvent::ToolStarted {
        call: "c1".into(),
        name: "Bash".into(),
        input: serde_json::json!({ "command": "make" }),
    });
    for n in 1..=500 {
        agent.emit(message(&format!("m{n}"), &format!("line {n}")));
    }
    mirror
        .deliveries
        .until(|| mirror.window().total == 502)
        .await;

    let before = core.metrics();
    agent.emit(AgentEvent::ToolOutput {
        call: "c1".into(),
        text: "building\n".into(),
    });
    mirror
        .deliveries
        .until(|| {
            matches!(&mirror.window().rows[1].item,
                TranscriptItem::Tool { output, .. } if output == "building\n")
        })
        .await;
    let spent = core.metrics().since(before);
    // One changed row read and sent, not the 502-row window.
    assert!(spent.rows_read <= 2, "{spent:?}");
    assert!(spent.patches_sent <= 2, "{spent:?}");
    core.shutdown().await;
}

fn general() -> String {
    ProjectId::GENERAL.to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_streams_then_lands_as_rows() {
    let c = open_chats().await;
    let core = &c.h.core;
    let list = ChatsMirror::new();
    let _list = core.subscribe_chats(list.clone());

    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Please tidy the notes")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let agent = c.launcher.latest().await;

    list.deliveries
        .until(|| {
            list.get(&chat)
                .is_some_and(|s| s.state == ChatState::Running)
        })
        .await;
    let summary = list.get(&chat).unwrap();
    assert_eq!(summary.title, "Tidy the notes");
    assert_eq!(summary.agent_title, "Claude Code");
    assert_eq!(summary.project_id, general());

    // The user's row first; accepted once the agent took it.
    mirror
        .deliveries
        .until(|| {
            mirror.window().rows.first().is_some_and(|row| {
                row.item
                    == TranscriptItem::User {
                        text: "Please tidy the notes".into(),
                        accepted: true,
                        attachments: Vec::new(),
                        into_turn: false,
                    }
            })
        })
        .await;

    // Streaming text is live state, not a row.
    agent.emit(AgentEvent::TextDelta {
        item: None,
        text: "Tidying".into(),
    });
    mirror
        .deliveries
        .until(|| mirror.window().streaming_text().as_deref() == Some("Tidying"))
        .await;
    assert_eq!(mirror.window().total, 1);

    // The finished message replaces it, never both at once.
    agent.emit(message("m1", "Tidying done."));
    agent.end_turn();
    mirror
        .deliveries
        .until(|| {
            let w = mirror.window();
            w.live
                .as_ref()
                .is_some_and(|l| l.state == ChatState::Finished)
                && w.total == 2
        })
        .await;
    let w = mirror.window();
    assert_eq!(w.streaming, None);
    assert_eq!(
        w.rows[1].item,
        TranscriptItem::Assistant {
            answer: Markdown::parse("Tidying done."),
            commentary: false
        }
    );

    // Finished and unseen, until the user looks.
    list.deliveries
        .until(|| {
            list.get(&chat)
                .is_some_and(|s| s.state == ChatState::Finished)
        })
        .await;
    core.mark_chat_seen(&chat).await.unwrap();
    list.deliveries
        .until(|| list.get(&chat).is_some_and(|s| s.state == ChatState::Seen))
        .await;
    assert!(!list.get(&chat).unwrap().unseen);
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_rows_change_in_place() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::Codex, "Run the tests")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    // Wait for the first window, so the tool row can't arrive inside it
    // instead of as its own append.
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;

    agent.emit(AgentEvent::ToolStarted {
        call: "c1".into(),
        name: "Bash".into(),
        input: serde_json::json!({ "command": "make   test" }),
    });
    agent.emit(AgentEvent::ToolOutput {
        call: "c1".into(),
        text: "ok 1\n".into(),
    });
    agent.emit(AgentEvent::ToolFinished {
        call: "c1".into(),
        status: ToolStatus::Succeeded,
        output: serde_json::json!("ok 1\nok 2\n"),
    });
    mirror
        .deliveries
        .until(|| {
            mirror.window().rows.get(1).is_some_and(|row| {
                matches!(
                    &row.item,
                    TranscriptItem::Tool { state: ToolRowState::Succeeded, output, .. }
                        if output == "ok 1\nok 2\n"
                )
            })
        })
        .await;
    let TranscriptItem::Tool { summary, name, .. } = &mirror.window().rows[1].item else {
        unreachable!()
    };
    assert_eq!((name.as_str(), summary.as_str()), ("Bash", "make test"));
    // The row arrived once and then only changed in place.
    let appends: usize = mirror
        .patches()
        .iter()
        .map(|p| match p {
            TranscriptPatch::Append { rows } => rows.iter().filter(|r| r.seq == 2).count(),
            _ => 0,
        })
        .sum();
    assert_eq!(appends, 1);
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approval_buttons_follow_the_policy_card() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Run the tests")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();

    agent.request("r1", "Bash");
    let approval = |w: &common::chat::Transcript| {
        w.rows.iter().find_map(|row| match &row.item {
            TranscriptItem::Approval {
                card_id,
                actionable,
                answered,
                ..
            } => Some((card_id.clone(), *actionable, *answered)),
            _ => None,
        })
    };
    mirror
        .deliveries
        .until(|| {
            let w = mirror.window();
            approval(&w).is_some_and(|(_, actionable, _)| actionable)
                && w.live
                    .as_ref()
                    .is_some_and(|live| live.state == ChatState::NeedsYou)
        })
        .await;
    let w = mirror.window();
    let (card, _, _) = approval(&w).unwrap();
    let card = card.unwrap();

    core.approve(&card, false).await.unwrap();
    mirror
        .deliveries
        .until(|| {
            approval(&mirror.window())
                .is_some_and(|(_, actionable, answered)| answered && !actionable)
        })
        .await;
    assert_eq!(agent.answers().len(), 1);
    // Answering again is refused; nothing changes.
    assert!(matches!(
        core.approve(&card, false).await,
        Err(CoreError::AlreadyDecided { .. })
    ));
    assert_eq!(agent.answers().len(), 1);
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .live
                .is_some_and(|l| l.state == ChatState::Running)
        })
        .await;
    // A tool whose name isn't a phrase brings its words, for the card.
    agent.request("r2", "WebSearch");
    let labels = |w: &common::chat::Transcript| -> Vec<Option<String>> {
        w.rows
            .iter()
            .filter_map(|row| match &row.item {
                TranscriptItem::Approval { label, .. } => Some(label.clone()),
                _ => None,
            })
            .collect()
    };
    mirror
        .deliveries
        .until(|| labels(&mirror.window()).len() == 2)
        .await;
    assert_eq!(
        labels(&mirror.window()),
        [None, Some("Search the web".to_owned())]
    );
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plans_and_questions_are_answered_through_the_core() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Plan it")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();

    agent.emit(AgentEvent::Request {
        id: RequestId("plan-1".into()),
        call: None,
        kind: RequestKind::Plan {
            text: "1. Read\n2. Write".into(),
        },
    });
    let actionable_plan = |w: &common::chat::Transcript| {
        w.rows.iter().any(|row| {
            matches!(&row.item, TranscriptItem::Plan { actionable: true, request, .. } if request == "plan-1")
        })
    };
    mirror
        .deliveries
        .until(|| actionable_plan(&mirror.window()))
        .await;
    // A request the agent isn't waiting on is refused.
    assert!(matches!(
        core.answer_plan(&chat, "plan-9", true, None).await,
        Err(CoreError::NotFound { .. })
    ));
    core.answer_plan(&chat, "plan-1", false, Some("  Shorter  ".into()))
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| {
            mirror.window().rows.iter().any(|row| {
                matches!(
                    &row.item,
                    TranscriptItem::Plan {
                        answered: true,
                        actionable: false,
                        ..
                    }
                )
            })
        })
        .await;
    assert!(matches!(
        &agent.answers()[0],
        (id, aitvaras_agents::Answer::RejectPlan { feedback }) if id == "plan-1" && feedback == "Shorter"
    ));

    agent.emit(AgentEvent::Request {
        id: RequestId("q-1".into()),
        call: None,
        kind: RequestKind::Questions {
            questions: vec![aitvaras_agents::Question {
                id: "color".into(),
                prompt: "Which colour?".into(),
                options: vec![aitvaras_agents::QuestionOption {
                    label: "Blue".into(),
                    description: String::new(),
                }],
                multiple: false,
                free_text: true,
            }],
        },
    });
    mirror
        .deliveries
        .until(|| {
            mirror.window().rows.iter().any(|row| {
                matches!(&row.item, TranscriptItem::Questions { actionable: true, questions, .. }
                    if questions[0].prompt == "Which colour?" && questions[0].free_text)
            })
        })
        .await;
    core.answer_questions(
        &chat,
        "q-1",
        vec![QuestionAnswer {
            question: "color".into(),
            values: vec!["Blue".into()],
        }],
    )
    .await
    .unwrap();
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .rows
                .iter()
                .any(|row| matches!(&row.item, TranscriptItem::Questions { answered: true, .. }))
        })
        .await;
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_ids_and_messages_are_refused() {
    let c = open_chats().await;
    let core = &c.h.core;
    let mirror = TranscriptMirror::new();
    assert!(matches!(
        core.search_chats(aitvaras_viewmodels::ChatSearch {
            query: "example".into(),
            chat_id: Some("not-a-chat".into()),
            tool_output: true,
            thinking: false,
            attachment_names: true,
            selected: None,
        })
        .await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.subscribe_transcript("not-a-chat", TAIL, mirror.clone()),
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.start_chat("not-a-project", ChatAgent::Codex, "Hi")
            .await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.start_chat(NIL, ChatAgent::Codex, "Hi").await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.start_chat(&general(), ChatAgent::Codex, "   ").await,
        Err(CoreError::Invalid { .. })
    ));
    assert!(matches!(
        core.send_message("bogus", "Hi").await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.set_project_folder(&general(), Some("relative/path".into()))
            .await,
        Err(CoreError::Invalid { .. })
    ));

    // A well-formed ID of no chat shows an empty transcript.
    let _sub = core
        .subscribe_transcript(NIL, TAIL, mirror.clone())
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() == 1)
        .await;
    let w = mirror.window();
    assert!(w.rows.is_empty());
    assert_eq!(w.live.unwrap().state, ChatState::Seen);

    // While a turn runs, a message queues; an empty one is still refused.
    let chat = core
        .start_chat(&general(), ChatAgent::Codex, "First")
        .await
        .unwrap();
    core.send_message(&chat, "Second").await.unwrap();
    assert!(matches!(
        core.send_message(&chat, "  ").await,
        Err(CoreError::Invalid { .. })
    ));
    core.stop_chat(&chat).await.unwrap();
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_row_shows_a_marker_instead_of_failing() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::Codex, "Hi")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    agent.emit(message("m1", "Hello"));
    agent.end_turn();
    let mirror = TranscriptMirror::new();
    let sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    mirror.deliveries.until(|| mirror.window().total == 2).await;
    sub.close().await;
    core.shutdown().await;

    let conn = rusqlite::Connection::open(c.h.dir.path().join("core.sqlite")).unwrap();
    conn.execute("UPDATE transcript SET row = 'garbage' WHERE seq = 2", [])
        .unwrap();
    drop(conn);

    let fresh = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, fresh.clone())
        .unwrap();
    fresh
        .deliveries
        .until(|| fresh.deliveries.count() == 1)
        .await;
    let w = fresh.window();
    assert_eq!(w.rows.len(), 2);
    assert!(matches!(
        &w.rows[1].item,
        TranscriptItem::Marker {
            tone: MarkerTone::Error,
            ..
        }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scrolled_back_window_stays_put_while_the_agent_writes() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Go")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 10 }, mirror.clone())
        .unwrap();
    // The acknowledgement changes the first row. It has to be stored before
    // the other messages, so that it can't reach the window that shows that
    // row later. A window that opens while it is stored can get it twice.
    mirror
        .deliveries
        .until(|| {
            matches!(
                mirror.window().rows.first().map(|r| &r.item),
                Some(TranscriptItem::User { accepted: true, .. })
            )
        })
        .await;
    for n in 1..=30 {
        agent.emit(message(&format!("m{n}"), &format!("line {n}")));
    }
    mirror
        .deliveries
        .until(|| mirror.window().total == 31)
        .await;
    assert_eq!(mirror.window().seqs(), (22..=31).collect::<Vec<_>>());

    sub.set_window(WindowRequest::Around {
        seq: 5,
        before: 4,
        after: 5,
    });
    mirror
        .deliveries
        .until(|| mirror.window().seqs() == (1..=10).collect::<Vec<_>>())
        .await;
    let seen = mirror.patches().len();
    for n in 31..=35 {
        agent.emit(message(&format!("m{n}"), &format!("line {n}")));
    }
    mirror
        .deliveries
        .until(|| mirror.window().total == 36)
        .await;
    let w = mirror.window();
    assert_eq!(w.seqs(), (1..=10).collect::<Vec<_>>());
    assert_eq!(w.newer, 26);
    // Only counts arrived: nothing moved the rows the user is reading.
    assert!(
        mirror.patches()[seen..].iter().all(|p| matches!(
            p,
            TranscriptPatch::Counts { .. } | TranscriptPatch::Live { .. }
        )),
        "{:?}",
        &mirror.patches()[seen..]
    );
    core.shutdown().await;
}

/// A new CLI process can ask with a request ID an earlier one used (Codex
/// counts from 0). Only the new request's row has working buttons, and they
/// answer its own card.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reused_request_id_gets_buttons_only_on_its_own_row() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::Codex, "Run the tests")
        .await
        .unwrap();
    let first = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let approvals = |w: &common::chat::Transcript| -> Vec<(u64, Option<String>, bool)> {
        w.rows
            .iter()
            .filter_map(|row| match &row.item {
                TranscriptItem::Approval {
                    card_id,
                    actionable,
                    ..
                } => Some((row.seq, card_id.clone(), *actionable)),
                _ => None,
            })
            .collect()
    };

    first.request("0", "shell");
    mirror
        .deliveries
        .until(|| approvals(&mirror.window()).iter().any(|a| a.2))
        .await;
    let old_card = approvals(&mirror.window())[0].1.clone().unwrap();
    // The CLI crashes with the card open; the next message starts another.
    first.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Crashed),
    });
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .live
                .is_some_and(|l| l.state == ChatState::Failed)
        })
        .await;
    core.send_message(&chat, "Again").await.unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while c.launcher.launched() < 2 {
        assert!(tokio::time::Instant::now() < deadline, "no second agent");
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    let second = c.launcher.latest().await;
    second.request("0", "shell");
    mirror
        .deliveries
        .until(|| approvals(&mirror.window()).len() == 2 && approvals(&mirror.window())[1].2)
        .await;
    let rows = approvals(&mirror.window());
    assert!(!rows[0].2, "the old row has no buttons: {rows:?}");
    let new_card = rows[1].1.clone().unwrap();
    assert_ne!(new_card, old_card);

    core.approve(&new_card, false).await.unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while second.answers().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "no answer");
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    assert_eq!(second.answers()[0].0, "0");
    assert!(first.answers().is_empty(), "the gone process gets nothing");
    core.shutdown().await;
}

/// D30: what a command deserves a second look for reaches the app on its
/// row, its card in the transcript, the waiting cards and the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn warnings_reach_the_transcript_cards_and_log() {
    use common::{ActivityMirror, ApprovalsMirror};

    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Clean up")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let cards = ApprovalsMirror::new();
    let log = ActivityMirror::new();
    let _t = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let _c = core.subscribe_approvals(cards.clone());
    let _l = core.subscribe_activity(TAIL, log.clone());

    agent.emit(AgentEvent::Request {
        id: aitvaras_agents::RequestId("r".into()),
        call: Some("c".into()),
        kind: aitvaras_agents::RequestKind::Approval {
            tool: "Bash".into(),
            input: serde_json::json!({ "command": "sudo rm -rf build" }),
        },
    });
    let expected = ["Uses admin rights", "Deletes files"];
    mirror
        .deliveries
        .until(|| {
            let rows = mirror.window().rows;
            let tool = rows.iter().any(
                |row| matches!(&row.item, TranscriptItem::Tool { warnings, .. } if warnings == &expected),
            );
            let card = rows.iter().any(
                |row| matches!(&row.item, TranscriptItem::Approval { warnings, .. } if warnings == &expected),
            );
            tool && card
        })
        .await;
    cards.deliveries.until(|| cards.cards().len() == 1).await;
    let card = cards.cards()[0].clone();
    assert_eq!(card.warnings, expected);
    core.deny(&card.id, None).await.unwrap();
    log.deliveries.until(|| log.window().total == 1).await;
    assert_eq!(log.window().rows[0].warnings, expected);

    // The log says in which chat, also after a rename and without the chat.
    assert_eq!(log.window().rows[0].chat_title.as_deref(), Some("Clean up"));
    core.rename_chat(&chat, "Tidy the build").await.unwrap();
    log.deliveries
        .until(|| log.window().rows[0].chat_title.as_deref() == Some("Tidy the build"))
        .await;
    core.delete_chat_confirmed(&chat, true).await.unwrap();
    log.deliveries
        .until(|| {
            let window = log.window();
            window
                .rows
                .first()
                .is_some_and(|row| row.warnings == expected && row.chat_title.is_none())
        })
        .await;
    core.shutdown().await;
}

/// A device on an older version sends rows without warnings.
#[test]
fn rows_from_older_devices_have_no_warnings() {
    let item: TranscriptItem = serde_json::from_value(serde_json::json!({
        "type": "tool", "name": "Bash", "summary": "rm a", "state": "succeeded",
        "reason": null, "output": "", "outputCut": false,
    }))
    .unwrap();
    assert!(matches!(item, TranscriptItem::Tool { warnings, .. } if warnings.is_empty()));
}

/// An attachment staged through the core goes with the message, and the
/// transcript shows it with its file on this device.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_attachment_goes_with_the_message_and_shows_in_the_transcript() {
    let c = open_chats().await;
    let core = &c.h.core;
    let staged = core
        .stage_attachment_data("notes.txt", b"remember the milk".to_vec())
        .await
        .unwrap();
    assert_eq!(staged.kind, AttachmentKind::File);
    let staged_path = staged.path.clone().unwrap();
    assert_eq!(std::fs::read(&staged_path).unwrap(), b"remember the milk");

    // A bogus ID is refused, and nothing is sent.
    assert!(matches!(
        core.start_chat_with(
            &general(),
            ChatAgent::Codex,
            "Read it",
            None,
            false,
            &["x".into()],
            None,
            None
        )
        .await,
        Err(CoreError::Invalid { .. })
    ));
    assert!(matches!(
        core.discard_attachment("not-an-id").await,
        Err(CoreError::Invalid { .. })
    ));

    let chat = core
        .start_chat_with(
            &general(),
            ChatAgent::Codex,
            "Read it",
            None,
            false,
            std::slice::from_ref(&staged.id),
            None,
            None,
        )
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    mirror
        .deliveries
        .until(|| {
            matches!(mirror.window().rows.first().map(|row| &row.item),
                Some(TranscriptItem::User { attachments, .. }) if attachments.len() == 1)
        })
        .await;
    let TranscriptItem::User { attachments, .. } = mirror.window().rows[0].item.clone() else {
        unreachable!()
    };
    let sent = &attachments[0];
    assert_eq!(sent.id, staged.id);
    assert_eq!(sent.name, "notes.txt");
    let path = sent.path.clone().unwrap();
    assert!(
        path.contains(&chat),
        "kept in the chat's own folder: {path}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"remember the milk");
    assert!(!std::path::Path::new(&staged_path).exists());
    core.stop_chat(&chat).await.unwrap();
    core.shutdown().await;
}

/// A PNG header claiming `width`×`height` pixels.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

/// Pictures in an answer show from the chat's project folder, in stored
/// rows and while the text streams; one outside it never does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pictures_in_answers_come_from_the_chats_folder() {
    let c = open_chats().await;
    let core = &c.h.core;
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(folder.join("out")).unwrap();
    std::fs::write(folder.join("out/chart.png"), png(640, 480)).unwrap();
    std::fs::write(root.path().join("outside.png"), png(10, 10)).unwrap();
    core.set_project_folder(&general(), Some(folder.to_string_lossy().into_owned()))
        .await
        .unwrap();

    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Plot it")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let agent = c.launcher.latest().await;
    let answer = "Here:\n\n![chart](out/chart.png)\n\n![other](../outside.png)";

    let images = |markdown: &Markdown| -> Vec<ImageSource> {
        markdown
            .blocks
            .iter()
            .filter_map(|block| match &block.kind {
                MdBlockKind::Image { source, .. } => Some(source.clone()),
                _ => None,
            })
            .collect()
    };
    let shown = |sources: &[ImageSource]| {
        sources.len() == 2
            && matches!(
                &sources[0],
                ImageSource::File {
                    width: 640,
                    height: 480,
                    ..
                }
            )
            && matches!(&sources[1], ImageSource::Unavailable { .. })
    };

    agent.emit(AgentEvent::TextDelta {
        item: None,
        text: answer.into(),
    });
    mirror
        .deliveries
        .until(|| {
            mirror.window().streaming_blocks().is_some_and(|blocks| {
                shown(&images(&Markdown {
                    text: String::new(),
                    blocks,
                }))
            })
        })
        .await;

    agent.emit(message("m1", answer));
    agent.end_turn();
    mirror
        .deliveries
        .until(|| {
            mirror.window().rows.iter().any(|row| {
                matches!(&row.item, TranscriptItem::Assistant { answer, .. } if shown(&images(answer)))
            })
        })
        .await;
}
/// Review of #403: General has a folder of its own without one being
/// chosen, and its chats' files are there. A Read in such a chat names its
/// file in the row and in the turn panel, and Quick Look finds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_in_general_names_its_files_without_a_chosen_folder() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Look")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    agent.emit(AgentEvent::ToolStarted {
        call: "c1".into(),
        name: "Read".into(),
        input: serde_json::json!({ "file_path": "a.md" }),
    });
    agent.emit(AgentEvent::ToolFinished {
        call: "c1".into(),
        status: ToolStatus::Succeeded,
        output: serde_json::json!("text"),
    });
    let named = |mirror: &TranscriptMirror| {
        let rows = mirror.window().rows;
        let row = rows.iter().any(|row| {
            matches!(&row.item, TranscriptItem::Tool { files, state: ToolRowState::Succeeded, .. }
                if files == &["a.md".to_owned()])
        });
        let panel = rows
            .iter()
            .filter_map(|row| row.activity.as_ref())
            .flat_map(|activity| activity.entries.iter())
            .any(|entry| entry.files == ["a.md".to_owned()]);
        row && panel
    };
    mirror.deliveries.until(|| named(&mirror)).await;

    // Quick Look finds the file in General's own folder.
    let folder = c.h.dir.path().join("projects/general");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.md"), "text").unwrap();
    let file = folder.canonicalize().unwrap().join("a.md");
    assert_eq!(
        core.chat_file(&chat, "a.md").await.unwrap(),
        Some(file.to_string_lossy().into_owned())
    );

    // A rename that failed didn't happen: its row keeps the old name. One
    // that succeeded names the new one.
    let rename = serde_json::json!({
        "changes": [{"path": "old.rs", "kind": {"type": "update", "move_path": "new.rs"}}]
    });
    for (call, status, want, name) in [
        ("c2", ToolStatus::Failed, ToolRowState::Failed, "old.rs"),
        (
            "c3",
            ToolStatus::Succeeded,
            ToolRowState::Succeeded,
            "new.rs",
        ),
    ] {
        agent.emit(AgentEvent::ToolStarted {
            call: call.into(),
            name: "edit".into(),
            input: rename.clone(),
        });
        agent.emit(AgentEvent::ToolFinished {
            call: call.into(),
            status,
            output: serde_json::json!(""),
        });
        mirror
            .deliveries
            .until(|| {
                mirror.window().rows.iter().any(|row| {
                    matches!(&row.item, TranscriptItem::Tool { name: tool, files, state, .. }
                        if tool == "edit" && *state == want && files == &[name.to_owned()])
                })
            })
            .await;
    }
    core.shutdown().await;
}

/// #402: a file's name may hold `#`, `?` or `%`. A path is tried as it is
/// written before it is read as a link target, so such files open; a link
/// with a fragment, a query or `%20` still finds its file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_files_with_marks_in_their_names_are_found() {
    let c = open_chats().await;
    let core = &c.h.core;
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(folder.join("C#")).unwrap();
    for name in [
        "notes #2.md",
        "C#/notes.md",
        "what?.md",
        "50%25.md",
        "a b.md",
        "plain.md",
        "plain.md#top",
    ] {
        std::fs::write(folder.join(name), name).unwrap();
    }
    core.set_project_folder(&general(), Some(folder.to_string_lossy().into_owned()))
        .await
        .unwrap();
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Look")
        .await
        .unwrap();
    let folder = folder.canonicalize().unwrap();
    let full = |name: &str| Some(folder.join(name).to_string_lossy().into_owned());

    for (asked, found) in [
        ("notes #2.md", "notes #2.md"),
        ("C#/notes.md", "C#/notes.md"),
        ("what?.md", "what?.md"),
        ("what?.md:12", "what?.md"),
        ("50%25.md", "50%25.md"),
        // As a link target: decoded, and without a fragment or query.
        ("a%20b.md", "a b.md"),
        ("plain.md?raw=1", "plain.md"),
        ("plain.md#L10", "plain.md"),
        ("notes%20%232.md", "notes #2.md"),
        // The file of that very name wins over the link reading.
        ("plain.md#top", "plain.md#top"),
    ] {
        assert_eq!(
            core.chat_file(&chat, asked).await.unwrap(),
            full(found),
            "{asked}"
        );
    }
    // Outside the folder stays outside, however it is spelled or reached.
    std::fs::write(root.path().join("secret.md"), "x").unwrap();
    std::os::unix::fs::symlink(root.path().join("secret.md"), folder.join("out #1.md")).unwrap();
    for asked in [
        "gone #2.md",
        "C#/../../secret.md",
        "%2e%2e/secret.md",
        "..%2fsecret.md",
        "out #1.md",
        "out%20%231.md",
        "#",
        "?",
    ] {
        assert_eq!(core.chat_file(&chat, asked).await.unwrap(), None, "{asked}");
    }
    core.shutdown().await;
}

/// Quick Look gets a file a chat names only when it is an existing file in
/// the chat's folder; other paths, and unknown chats, get nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_files_come_only_from_the_chats_folder() {
    let c = open_chats().await;
    let core = &c.h.core;
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(folder.join("src/main.rs"), "fn main() {}").unwrap();
    std::fs::write(root.path().join("secret.txt"), "x").unwrap();
    core.set_project_folder(&general(), Some(folder.to_string_lossy().into_owned()))
        .await
        .unwrap();
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Look")
        .await
        .unwrap();
    let main = folder.join("src/main.rs").canonicalize().unwrap();
    let main = main.to_string_lossy().into_owned();

    assert_eq!(
        core.chat_file(&chat, "src/main.rs").await.unwrap(),
        Some(main.clone())
    );
    assert_eq!(
        core.chat_file(&chat, &main).await.unwrap(),
        Some(main.clone())
    );
    assert_eq!(
        core.chat_file(&chat, "src/main.rs:3").await.unwrap(),
        Some(main)
    );
    assert_eq!(core.chat_file(&chat, "src/gone.rs").await.unwrap(), None);
    assert_eq!(core.chat_file(&chat, "../secret.txt").await.unwrap(), None);
    assert_eq!(core.chat_file(&chat, "src").await.unwrap(), None);
    assert!(matches!(
        core.chat_file("bogus", "src/main.rs").await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.chat_file(NIL, "src/main.rs").await,
        Err(CoreError::NotFound { .. })
    ));
    core.stop_chat(&chat).await.unwrap();
    core.shutdown().await;
}

/// The sources of every picture in the chat's answers, in order.
fn pictures(window: &common::chat::Transcript) -> Vec<ImageSource> {
    let answers = window.rows.iter().filter_map(|row| match &row.item {
        TranscriptItem::Assistant { answer, .. } => Some(answer),
        _ => None,
    });
    answers
        .flat_map(|answer| &answer.blocks)
        .filter_map(|block| match &block.kind {
            MdBlockKind::Image { source, .. } => Some(source.clone()),
            _ => None,
        })
        .collect()
}

/// An agent names a picture from the folder its command ran in. That folder
/// counts after the chat's own, and never leads out of it (#490).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pictures_are_also_looked_for_where_the_agent_worked() {
    let c = open_chats().await;
    let core = &c.h.core;
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    for dir in ["project/site/out", "project/out", "other"] {
        std::fs::create_dir_all(root.path().join(dir)).unwrap();
    }
    std::fs::write(folder.join("site/out/page.png"), png(640, 480)).unwrap();
    std::fs::write(folder.join("site/out/both.png"), png(1, 1)).unwrap();
    std::fs::write(folder.join("out/both.png"), png(2, 2)).unwrap();
    std::fs::write(root.path().join("other/secret.png"), png(10, 10)).unwrap();
    std::os::unix::fs::symlink(root.path().join("other"), folder.join("site/link")).unwrap();
    core.set_project_folder(&general(), Some(folder.to_string_lossy().into_owned()))
        .await
        .unwrap();
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Show it")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let agent = c.launcher.latest().await;
    let other = root.path().join("other");
    for (call, command) in [
        ("1", "cd site && make shots && cd ..".to_owned()),
        ("2", format!("cd {}", other.display())),
    ] {
        agent.emit(AgentEvent::ToolStarted {
            call: call.into(),
            name: "Bash".into(),
            input: serde_json::json!({ "command": command }),
        });
        agent.emit(AgentEvent::ToolFinished {
            call: call.into(),
            status: ToolStatus::Succeeded,
            output: serde_json::json!("done"),
        });
    }
    agent.emit(message(
        "m1",
        "![a](out/page.png)\n\n![b](out/both.png)\n\n![c](secret.png)\n\n![d](link/secret.png)\n\n![e](none.png)",
    ));
    mirror
        .deliveries
        .until(|| pictures(&mirror.window()).len() == 5)
        .await;
    let found = pictures(&mirror.window());
    assert!(
        matches!(&found[0], ImageSource::File { width: 640, .. }),
        "{found:?}"
    );
    assert!(
        matches!(&found[1], ImageSource::File { width: 2, .. }),
        "the chat's own folder comes first: {found:?}"
    );
    for (index, why) in [
        (2, "is outside"),
        (3, "is outside"),
        (4, "isn't in this chat's"),
    ] {
        assert!(
            matches!(&found[index], ImageSource::Unavailable { note, .. } if note.starts_with(why)),
            "{index}: {found:?}"
        );
    }

    // The folders are those of the same turn: a window that starts later
    // shows the same.
    agent.end_turn();
    let fresh = TranscriptMirror::new();
    let _fresh = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 1 }, fresh.clone())
        .unwrap();
    fresh
        .deliveries
        .until(|| !pictures(&fresh.window()).is_empty())
        .await;
    assert_eq!(pictures(&fresh.window()), found);
}

/// A picture the agent creates after its answer was stored shows once the
/// chat changes again, without reloading the window.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_created_after_its_answer_shows_up() {
    let c = open_chats().await;
    let core = &c.h.core;
    let folder = tempfile::tempdir().unwrap();
    core.set_project_folder(
        &general(),
        Some(folder.path().to_string_lossy().into_owned()),
    )
    .await
    .unwrap();
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Plot it")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let agent = c.launcher.latest().await;

    let picture = |window: &common::chat::Transcript| -> Option<ImageSource> {
        window.rows.iter().find_map(|row| match &row.item {
            TranscriptItem::Assistant { answer, .. } => {
                answer.blocks.iter().find_map(|block| match &block.kind {
                    MdBlockKind::Image { source, .. } => Some(source.clone()),
                    _ => None,
                })
            }
            _ => None,
        })
    };

    agent.emit(message("m1", "Here it is:\n\n![chart](chart.png)"));
    mirror
        .deliveries
        .until(|| picture(&mirror.window()).is_some())
        .await;
    assert!(matches!(
        picture(&mirror.window()),
        Some(ImageSource::Unavailable { .. })
    ));

    // The agent writes the file afterwards; the next change in the chat
    // (here the end of the turn) checks the picture again.
    std::fs::write(folder.path().join("chart.png"), png(320, 200)).unwrap();
    agent.end_turn();
    mirror
        .deliveries
        .until(|| {
            matches!(
                picture(&mirror.window()),
                Some(ImageSource::File { width: 320, .. })
            )
        })
        .await;
}

/// A long answer streams in at a cost per update that doesn't grow with
/// its length: finished blocks are parsed and sent once (chat.md,
/// "Streaming answers"). The app's copy equals a fresh load.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_streaming_answer_costs_the_same_per_update() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Explain")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let agent = c.launcher.latest().await;

    let before = core.metrics();
    let mut text = String::new();
    let updates: u64 = 120;
    for n in 0..updates {
        // Each delta finishes the previous paragraph and starts the next.
        let delta = format!("Paragraph {n} with **bold** words and `code` in it.\n\n");
        text.push_str(&delta);
        agent.emit(AgentEvent::TextDelta {
            item: None,
            text: delta,
        });
        let words = format!("Paragraph {n} with bold words and code in it.");
        mirror
            .deliveries
            .until(|| {
                mirror
                    .window()
                    .streaming_text()
                    .is_some_and(|t| t.ends_with(&words))
            })
            .await;
    }
    let spent = core.metrics().since(before);
    // Every paragraph is sent about twice (as the tail, then committed),
    // never the whole answer again.
    assert!(
        spent.stream_blocks_sent <= 3 * updates,
        "sent {} blocks for {updates} paragraphs",
        spent.stream_blocks_sent
    );
    assert!(
        spent.stream_bytes_parsed <= 4 * text.len() as u64,
        "parsed {} bytes of a {} byte answer",
        spent.stream_bytes_parsed,
        text.len()
    );

    let fresh = TranscriptMirror::new();
    let _fresh = core
        .subscribe_transcript(&chat, TAIL, fresh.clone())
        .unwrap();
    fresh
        .deliveries
        .until(|| fresh.deliveries.count() >= 1)
        .await;
    assert_eq!(fresh.window().streaming, mirror.window().streaming);
    assert_eq!(
        mirror.window().streaming_blocks().unwrap(),
        aitvaras_viewmodels::markdown::parse(&text)
    );
}

/// A new answer segment after a stored message starts a new stream, even
/// when it begins like the last one, so the app reveals it from the start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_segment_after_a_stored_message_starts_a_new_stream() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Look")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let agent = c.launcher.latest().await;
    let first = "Let me look at the files first.";
    agent.emit(AgentEvent::TextDelta {
        item: None,
        text: first.into(),
    });
    mirror
        .deliveries
        .until(|| mirror.window().streaming_text().as_deref() == Some(first))
        .await;
    // Stored, and the next segment starts with the same words.
    agent.emit(message("m1", first));
    let next = format!("{first} Found it.");
    agent.emit(AgentEvent::TextDelta {
        item: None,
        text: next.clone(),
    });
    mirror
        .deliveries
        .until(|| mirror.window().streaming_text().as_deref() == Some(next.as_str()))
        .await;
    let patches = mirror.patches();
    let stored = patches
        .iter()
        .rposition(|p| matches!(p, TranscriptPatch::Append { .. }))
        .expect("the message was stored");
    let after = patches[stored..]
        .iter()
        .find_map(|p| match p {
            TranscriptPatch::Stream { change } if !matches!(change, StreamChange::End) => {
                Some(change)
            }
            _ => None,
        })
        .expect("the new segment streams");
    assert!(matches!(after, StreamChange::Start { .. }), "{after:?}");
}

/// The chat screen's turn flow (chat.md, #202): the queue above the
/// composer, what the stopped row offers, keep-awake in the sidebar, all
/// from patches.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_queue_and_the_stopped_row_reach_the_screens() {
    use aitvaras_agents::TurnOutcome;
    use aitvaras_testkit::agent::turn_ended;
    use aitvaras_viewmodels::TurnAction;

    let c = open_chats().await;
    let core = &c.h.core;
    let list = ChatsMirror::new();
    let _list = core.subscribe_chats(list.clone());
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Draft the plan")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let agent = c.launcher.latest().await;

    // A message sent while the turn runs is pinned above the composer.
    core.send_message(&chat, "Then estimate it").await.unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.queue.len() == 1))
        .await;
    let live = mirror.window().live.unwrap();
    assert_eq!(live.queue[0].text, "Then estimate it");
    assert!(live.stop.is_none(), "nothing stopped");
    let queued = live.queue[0].id.clone();
    core.turn_action(&chat, TurnAction::HoldQueued { id: queued.clone() })
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.queue[0].held))
        .await;
    core.turn_action(&chat, TurnAction::DeleteQueued { id: queued.clone() })
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.queue.is_empty()))
        .await;

    // A usage limit: the stopped row offers its options.
    let resets_at = 1_796_083_200 + 3600;
    agent.emit(turn_ended(TurnOutcome::UsageLimit {
        resets_at: Some(resets_at),
        limit: Some("Opus limit".into()),
    }));
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .live
                .and_then(|l| l.stop)
                .and_then(|s| s.usage_limit)
                .is_some_and(|u| u.auto_continue)
        })
        .await;
    let stop = mirror.window().live.unwrap().stop.unwrap();
    assert_eq!(stop.after_seq, mirror.window().total);
    assert!(stop.can_retry);
    assert_eq!(stop.reason, "Opus limit reached");
    let limit = stop.usage_limit.unwrap();
    assert_eq!(limit.continues_at_ms, Some(resets_at * 1000 + 30_000));
    assert_eq!(limit.continue_with, [ChatAgent::Codex]);
    assert!(!limit.keep_awake);
    let marker = mirror.window().rows.last().unwrap().item.clone();
    assert!(
        matches!(&marker, TranscriptItem::Marker { text, .. } if text == "Opus limit reached"),
        "{marker:?}"
    );

    // Keep-awake shows in the sidebar until the user cancels.
    let presence = core
        .project_presence(aitvaras_model::ProjectId::GENERAL)
        .await
        .unwrap();
    assert!(
        presence[0]
            .rows
            .iter()
            .any(|r| r.chat.to_string() == chat && r.state.as_deref() == Some("usageLimit"))
    );
    core.turn_action(&chat, TurnAction::KeepAwake { on: true })
        .await
        .unwrap();
    list.deliveries
        .until(|| list.get(&chat).is_some_and(|s| s.keep_awake))
        .await;
    core.turn_action(&chat, TurnAction::AutoContinue { on: false })
        .await
        .unwrap();
    list.deliveries
        .until(|| list.get(&chat).is_some_and(|s| !s.keep_awake))
        .await;

    // Continue: the row's actions go away, and a second click is a no-op.
    let after_seq = stop.after_seq;
    core.turn_action(&chat, TurnAction::Continue { after_seq })
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.stop.is_none()))
        .await;
    core.turn_action(&chat, TurnAction::Continue { after_seq })
        .await
        .unwrap();

    // Bogus input is refused.
    assert!(matches!(
        core.turn_action(&chat, TurnAction::DeleteQueued { id: "nope".into() })
            .await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.turn_action(NIL, TurnAction::Retry { after_seq: 1 })
            .await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.turn_action(&chat, TurnAction::DeleteQueued { id: queued })
            .await,
        Err(CoreError::NotFound { .. })
    ));
    core.stop_chat(&chat).await.unwrap();
    core.shutdown().await;
}

/// Review round 2 of #216: a paused queue shows as paused, also once a
/// turn the agent started itself completed and the chat looks idle; the
/// user's next message resumes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_queue_shows_as_paused_until_the_user_resumes_it() {
    use aitvaras_agents::{TurnOrigin, TurnOutcome, WakeReason};
    use aitvaras_testkit::agent::turn_ended;

    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Draft the plan")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let agent = c.launcher.latest().await;
    let live = || mirror.window().live.unwrap();
    core.send_message(&chat, "Then estimate it").await.unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.queue.len() == 1))
        .await;
    assert!(!live().queue_paused, "waits for the running turn");
    assert!(live().queue[0].fits_turn);
    // A command needs a turn of its own: no "Send in between".
    core.send_message(&chat, "/review").await.unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.queue.len() == 2))
        .await;
    let command = live().queue[1].clone();
    assert!(!command.fits_turn);
    let action = aitvaras_viewmodels::TurnAction::DeleteQueued { id: command.id };
    core.turn_action(&chat, action).await.unwrap();

    agent.emit(turn_ended(TurnOutcome::Interrupted));
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.queue_paused))
        .await;

    // The agent's own turn completes: the chat is idle, the queue still
    // paused.
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    mirror
        .deliveries
        .until(|| {
            mirror.window().live.is_some_and(|l| {
                l.state == aitvaras_viewmodels::ChatState::Running && l.queue_paused
            })
        })
        .await;
    agent.emit(turn_ended(TurnOutcome::Completed));
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .live
                .is_some_and(|l| l.state == aitvaras_viewmodels::ChatState::Finished)
        })
        .await;
    assert!(live().queue_paused);
    assert_eq!(live().queue.len(), 1);

    core.send_message(&chat, "Go on").await.unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| !l.queue_paused))
        .await;
    core.stop_chat(&chat).await.unwrap();
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .live
                .is_some_and(|l| l.automation_paused && l.stop.is_some())
        })
        .await;
    core.turn_action(&chat, aitvaras_viewmodels::TurnAction::Resume)
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| !l.automation_paused))
        .await;
    core.shutdown().await;
}

/// D33: a call the Auto reviewer stopped reaches the app as a card with
/// its reason, in the transcript and among the waiting cards, without
/// "Always allow in this project".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_block_shows_the_reviewers_reason_on_both_cards() {
    use common::ApprovalsMirror;

    let c = open_chats().await;
    let core = &c.h.core;
    // New chats start in Auto, where the fake reviewer blocks every change.
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Run the tests")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let cards = ApprovalsMirror::new();
    let _t = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let _c = core.subscribe_approvals(cards.clone());

    agent.request("r1", "Bash");
    let blocked = |w: &common::chat::Transcript| {
        w.rows.iter().find_map(|row| match &row.item {
            TranscriptItem::Approval {
                blocked: Some(reason),
                actionable: true,
                can_allow_for_project,
                reviewing: None,
                ..
            } => Some((reason.clone(), *can_allow_for_project)),
            _ => None,
        })
    };
    mirror
        .deliveries
        .until(|| blocked(&mirror.window()).is_some())
        .await;
    let (reason, for_project) = blocked(&mirror.window()).unwrap();
    assert!(!reason.is_empty());
    assert!(!for_project, "a block never offers a grant");
    cards.deliveries.until(|| cards.cards().len() == 1).await;
    let card = cards.cards()[0].clone();
    assert_eq!(card.blocked.as_deref(), Some(reason.as_str()));
    assert!(!card.can_allow_for_project);
    assert_eq!(card.unreviewed, None);
    // The transcript has this one with its buttons: not a second time (S1).
    assert_eq!(card.chat, None);
    core.shutdown().await;
}

/// #543: in the chat, a card on Pi names the one command "Always allow"
/// would store, or offers none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_on_pi_names_the_command_it_would_store() {
    use aitvaras_agents::{AgentEvent, RequestId, RequestKind};

    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::Pi, "Run the tests")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _t = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let offers = |request: &str| {
        mirror.window().rows.iter().find_map(|row| match &row.item {
            TranscriptItem::Approval {
                request: id,
                actionable: true,
                can_allow_for_project,
                always_command,
                ..
            } if id == request => Some((*can_allow_for_project, always_command.clone())),
            _ => None,
        })
    };
    for (id, command, expected) in [
        (
            "r1",
            "npm test 2>&1 | tail -5",
            (true, Some("npm test".to_owned())),
        ),
        ("r2", "npm test $(id)", (false, None)),
    ] {
        agent.emit(AgentEvent::Request {
            id: RequestId(id.into()),
            call: Some(format!("call-{id}")),
            kind: RequestKind::Approval {
                tool: "bash".into(),
                input: serde_json::json!({ "command": command }),
            },
        });
        mirror.deliveries.until(|| offers(id).is_some()).await;
        assert_eq!(offers(id), Some(expected));
    }
    core.shutdown().await;
}

/// A call too long for the reviewer: a note instead of "stopped", still
/// without "Always allow", and with the whole call to look at, its end
/// included.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_too_long_to_review_is_a_note_and_shown_whole() {
    too_long_to_review(62_000).await;
}

/// Above 64 KiB a command is on the fixed list too (D30), so no reviewer
/// is even started. The note is the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_past_the_fixed_limit_has_the_note_too() {
    too_long_to_review(70_000).await;
}

async fn too_long_to_review(length: usize) {
    use aitvaras_agents::{AgentEvent, RequestId, RequestKind};
    use common::ApprovalsMirror;

    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Import the data")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let cards = ApprovalsMirror::new();
    let _t = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let _c = core.subscribe_approvals(cards.clone());
    agent.emit(AgentEvent::Request {
        id: RequestId("r1".into()),
        call: Some("call-r1".into()),
        kind: RequestKind::Approval {
            tool: "Bash".into(),
            input: serde_json::json!({
                "command": format!("echo {}; ./last-part.sh", "x".repeat(length)),
            }),
        },
    });
    let waiting = |w: &common::chat::Transcript| {
        w.rows.iter().find_map(|row| match &row.item {
            TranscriptItem::Approval {
                actionable: true,
                blocked,
                unreviewed,
                can_allow_for_project,
                detail,
                ..
            } => Some((
                blocked.clone(),
                unreviewed.clone(),
                *can_allow_for_project,
                detail.clone(),
            )),
            _ => None,
        })
    };
    mirror
        .deliveries
        .until(|| waiting(&mirror.window()).is_some())
        .await;
    let (blocked, unreviewed, for_project, detail) = waiting(&mirror.window()).unwrap();
    assert_eq!(blocked, None);
    let note = aitvaras_model::TOO_LONG_TO_REVIEW;
    assert_eq!(unreviewed.as_deref(), Some(note));
    assert!(!for_project);
    assert!(detail.contains("./last-part.sh"));
    cards.deliveries.until(|| cards.cards().len() == 1).await;
    let card = cards.cards()[0].clone();
    assert_eq!(card.blocked, None);
    assert_eq!(card.unreviewed.as_deref(), Some(note));
    assert!(!card.can_allow_for_project);
    core.shutdown().await;
}

/// A turn that doesn't get on says so in its panel and in the chat list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_in_trouble_shows_in_its_panel_and_the_list() {
    use aitvaras_viewmodels::StuckKind;
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::Codex, "Run the tests")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _t = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let list = ChatsMirror::new();
    let _l = core.subscribe_chats(list.clone());
    let stuck = || {
        let window = mirror.window();
        let mut panels = window.rows.iter().filter_map(|row| row.activity.as_ref());
        panels.find_map(|panel| panel.stuck.clone())
    };
    let listed = || list.get(&chat).and_then(|chat| chat.stuck);
    // The turn has begun once the agent has the message.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while agent.sent().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "never sent");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    agent.emit(AgentEvent::Retrying {
        cause: RetryCause::Provider,
    });
    mirror.deliveries.until(|| stuck().is_some()).await;
    list.deliveries.until(|| listed().is_some()).await;
    let shown = stuck().unwrap();
    assert_eq!(shown.kind, StuckKind::Provider);
    assert_eq!(
        shown.note.as_deref(),
        Some("OpenAI isn't responding, retrying")
    );
    assert_eq!(listed(), Some(StuckKind::Provider));

    // The next turn's agent isn't the one in trouble.
    core.set_chat_agent(&chat, ChatAgent::ClaudeCode, "", "")
        .await
        .unwrap();
    let switched = || {
        list.get(&chat)
            .is_some_and(|c| c.agent_title.contains("Claude"))
    };
    list.deliveries.until(switched).await;
    agent.emit(AgentEvent::Retrying {
        cause: RetryCause::Network,
    });
    let network = || stuck().is_some_and(|s| s.kind == StuckKind::Network);
    mirror.deliveries.until(network).await;
    agent.emit(AgentEvent::Retrying {
        cause: RetryCause::Provider,
    });
    mirror.deliveries.until(|| !network()).await;
    let note = stuck().unwrap().note.unwrap();
    assert!(note.starts_with("OpenAI"), "{note}");

    // A card waits for the user: that is no trouble.
    agent.request("r1", "Bash");
    mirror.deliveries.until(|| stuck().is_none()).await;
    list.deliveries.until(|| listed().is_none()).await;

    // The process ends: the chat says so at once, with Retry.
    agent.emit(AgentEvent::Exited {
        failure: Some(FailureKind::Crashed),
    });
    let stop = || mirror.window().live.and_then(|live| live.stop);
    mirror.deliveries.until(|| stop().is_some()).await;
    let stop = stop().unwrap();
    assert_eq!(stop.reason, "Stopped unexpectedly");
    assert!(stop.can_retry);
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pause_and_resume_preserve_retry_after_a_failed_launch() {
    let c = open_chats().await;
    c.launcher
        .refuse
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::Codex, "Work")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.stop.is_some()))
        .await;
    core.stop_chat(&chat).await.unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.automation_paused))
        .await;
    core.turn_action(&chat, aitvaras_viewmodels::TurnAction::Resume)
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| !l.automation_paused))
        .await;
    assert!(
        mirror
            .window()
            .live
            .unwrap()
            .stop
            .is_some_and(|s| s.can_retry)
    );
    core.shutdown().await;
}

/// Switching the agent mid-chat (#282): the pending catch-up, the Model
/// menu's dot and the Caught up row reach the transcript screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_shows_its_catch_up_and_the_old_session() {
    use aitvaras_agents::{AgentEvent, ModelInfo, Role};

    let c = open_chats().await;
    let core = &c.h.core;
    *c.launcher.models.lock().unwrap() = vec![ModelInfo {
        id: "m-1".into(),
        aliases: Vec::new(),
        name: "m-1".into(),
        description: String::new(),
        efforts: Vec::new(),
        default_effort: None,
        default: true,
        more: false,
    }];
    core.refresh_agent_models(ChatAgent::ClaudeCode)
        .await
        .unwrap();
    core.refresh_agent_models(ChatAgent::Codex).await.unwrap();
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Plan the garden")
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let claude = c.launcher.latest().await;
    claude.emit(AgentEvent::SessionStarted {
        session: "claude-1".into(),
    });
    claude.emit(AgentEvent::Message {
        item: "a1".into(),
        role: Role::Assistant,
        text: "Beds by the fence.".into(),
        input: None,
        commentary: false,
    });
    claude.end_turn();
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .live
                .is_some_and(|l| l.state != ChatState::Running)
        })
        .await;

    core.set_chat_agent(&chat, ChatAgent::Codex, "m-1", "")
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.window().live.is_some_and(|l| l.handover.is_some()))
        .await;
    let handover = mirror.window().live.unwrap().handover.unwrap();
    assert_eq!(
        (handover.from, handover.to),
        (ChatAgent::ClaudeCode, ChatAgent::Codex)
    );
    assert_eq!(handover.messages, 2);
    assert!(!handover.over_budget);
    assert!(handover.card.is_none());

    core.send_message(&chat, "Now the shed").await.unwrap();
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .rows
                .iter()
                .any(|r| matches!(r.item, TranscriptItem::CaughtUp { .. }))
        })
        .await;
    let window = mirror.window();
    let live = window.live.clone().unwrap();
    assert!(live.handover.is_none(), "the switch applied");
    assert_eq!(live.sessions.len(), 1);
    assert_eq!(live.sessions[0].agent, ChatAgent::ClaudeCode);
    let caught = window
        .rows
        .iter()
        .find_map(|r| match &r.item {
            TranscriptItem::CaughtUp {
                text,
                handover,
                file,
            } => Some((text.clone(), handover.clone(), file.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(caught.0, "Caught up on 2 messages");
    assert!(caught.1.contains("Beds by the fence."), "{}", caught.1);
    assert!(caught.2.ends_with("transcript.md"), "{}", caught.2);
    // The user's message follows the note.
    assert!(
        matches!(&window.rows.last().unwrap().item, TranscriptItem::User { text, .. } if text == "Now the shed")
    );
}

/// Cancel on the over-budget card gives the message back with its
/// attachments staged again, so the editor can send them later.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_on_the_card_restages_the_attachments() {
    use aitvaras_agents::{AgentEvent, ModelInfo};
    use aitvaras_viewmodels::HandoverChoice;

    let c = open_chats().await;
    let core = &c.h.core;
    *c.launcher.models.lock().unwrap() = vec![ModelInfo {
        id: "m-1".into(),
        aliases: Vec::new(),
        name: "m-1".into(),
        description: String::new(),
        efforts: Vec::new(),
        default_effort: None,
        default: true,
        more: false,
    }];
    core.refresh_agent_models(ChatAgent::ClaudeCode)
        .await
        .unwrap();
    core.refresh_agent_models(ChatAgent::Codex).await.unwrap();
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, &"x".repeat(4_000))
        .await
        .unwrap();
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, TAIL, mirror.clone())
        .unwrap();
    let claude = c.launcher.latest().await;
    claude.emit(AgentEvent::SessionStarted {
        session: "claude-1".into(),
    });
    claude.end_turn();
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .live
                .is_some_and(|l| l.state != ChatState::Running)
        })
        .await;
    core.store()
        .write(|ctx| aitvaras_store::backends::save_window(ctx, "codex", "m-1", 2_000))
        .await
        .unwrap();
    core.set_chat_agent(&chat, ChatAgent::Codex, "m-1", "")
        .await
        .unwrap();

    let staged = core
        .stage_attachment_data("notes.txt", b"remember the milk".to_vec())
        .await
        .unwrap();
    core.send_message_with(&chat, "Now the shed", std::slice::from_ref(&staged.id))
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| {
            mirror
                .window()
                .live
                .is_some_and(|l| l.handover.is_some_and(|h| h.card.is_some()))
        })
        .await;

    let returned = core
        .answer_handover(&chat, HandoverChoice::Cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(returned.text, "Now the shed");
    assert_eq!(returned.attachments.len(), 1);
    let back = &returned.attachments[0];
    assert_eq!(back.name, "notes.txt");
    let path = back.path.clone().unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"remember the milk");
    // Staged again: it can go with the next message.
    core.send_message_with(&chat, "Now the shed", std::slice::from_ref(&back.id))
        .await
        .unwrap();
    // Still over budget, so it waits on the card again, attachment kept.
    let again = core
        .answer_handover(&chat, HandoverChoice::Cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.attachments.len(), 1);
}

struct Permissions(
    tokio::sync::mpsc::UnboundedSender<aitvaras_viewmodels::permissions::PermissionsPatch>,
);

impl aitvaras_viewmodels::permissions::PermissionsListener for Permissions {
    fn on_patches(&self, patches: Vec<aitvaras_viewmodels::permissions::PermissionsPatch>) {
        for patch in patches {
            let _ = self.0.send(patch);
        }
    }
}

/// A card for servers takes exactly the answers it asks for, and what the
/// project always allows shows on the chat until Settings takes it back (D42).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_for_servers_takes_its_own_answers() {
    use aitvaras_model::{
        ApprovalCard, ApprovalScope, CardId, CardState, InvocationId, Provenance, Trigger,
    };
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Look")
        .await
        .unwrap();
    let id = aitvaras_model::ChatId(chat.parse().unwrap());
    let card = |n: u128, tool: &str, detail: serde_json::Value| ApprovalCard {
        id: CardId(uuid::Uuid::from_u128(n)),
        invocation: InvocationId(uuid::Uuid::from_u128(n)),
        project: Some(ProjectId::GENERAL),
        tool: tool.into(),
        tool_title: "Servers".into(),
        definition_hash: aitvaras_model::DefinitionHash("x".into()),
        risk: aitvaras_model::Risk::Confirmable,
        summary: "Servers".into(),
        detail: detail.to_string(),
        warnings: vec![],
        blocked: None,
        once_only: true,
        provenance: Provenance {
            chat: Some(id),
            agent: Some("claude".into()),
            input: None,
            device: None,
            trigger: Trigger::Agent,
        },
        created_ms: 1,
        state: CardState::Pending,
    };
    let server =
        |name: &str| serde_json::json!({ "server": name, "access": "look", "place": "a@b" });
    let ask = "aitvaras_ask_server";
    let cards = [
        card(
            1,
            ask,
            serde_json::json!({ "servers": [server("home"), server("nas")] }),
        ),
        card(
            2,
            ask,
            serde_json::json!({ "identity": "changed", "server": "home", "place": "a@b" }),
        ),
        card(
            3,
            "aitvaras_server",
            serde_json::json!({ "server": "home", "command": "reboot", "place": "a@b" }),
        ),
    ];
    let ids: Vec<_> = cards.iter().map(|card| card.id.to_string()).collect();
    core.store()
        .write(move |ctx| {
            for card in &cards {
                aitvaras_store::approvals::insert(ctx, card)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let state = |n: u128| {
        let id = CardId(uuid::Uuid::from_u128(n));
        let card = core
            .store()
            .read(|conn| aitvaras_store::approvals::get(conn, id));
        card.unwrap().unwrap().state
    };
    let names = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    for (look, change) in [
        (&[][..], &[][..]),
        (&["other"], &[]),
        (&["home"], &["home"]),
    ] {
        let answer = core.approve_servers(&ids[0], names(look), names(change), false);
        assert!(answer.await.is_err());
    }
    // Neither a server's identity nor one command there takes it, and none of
    // them holds for the project by the usual button.
    for card in &ids[1..] {
        let answer = core.approve_servers(card, names(&["home"]), vec![], false);
        assert!(answer.await.is_err());
    }
    for (n, card) in ids.iter().enumerate() {
        assert!(core.approve(card, true).await.is_err());
        assert!(state(n as u128 + 1).is_pending());
        // No small model says what it does: the rules for it aren't written.
        let target = aitvaras_viewmodels::ExplainTarget::Card { card: card.clone() };
        assert!(!matches!(core.explain(&target).await, Ok(Some(_))));
    }
    // Attack 1 (D48): no click answers for the agents' key, and a made-up
    // approval doesn't either. Turning the server down needs none.
    let key = serde_json::json!({ "number": 7, "server": format!("aitvaras-{}", "0".repeat(64)),
        "login": "ssh-ed25519 AAAA", "seconds": 3600 });
    let mut home = server("home");
    home["agents_key"] = key.clone();
    let keyed = [
        card(
            4,
            ask,
            serde_json::json!({ "servers": [home, server("nas")] }),
        ),
        card(
            5,
            "aitvaras_server",
            serde_json::json!({ "server": "home", "command": "uptime", "place": "a@b",
                "agents_key": key }),
        ),
    ];
    let keyed_ids: Vec<_> = keyed.iter().map(|card| card.id.to_string()).collect();
    core.store()
        .write(move |ctx| {
            for card in &keyed {
                aitvaras_store::approvals::insert(ctx, card)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    for card in &keyed_ids {
        assert!(core.approve(card, false).await.is_err());
        let made_up = core.approve_with_key(card, "made up".into()).await;
        assert!(made_up.is_err());
    }
    let only_home = core.approve_servers(&keyed_ids[0], names(&["home"]), vec![], false);
    assert!(only_home.await.is_err());
    assert!(state(4).is_pending() && state(5).is_pending());
    core.approve_servers(&keyed_ids[0], names(&["nas"]), vec![], false)
        .await
        .unwrap();
    core.deny(&keyed_ids[1], None).await.unwrap();

    core.approve_servers(&ids[0], names(&["nas"]), names(&["home"]), true)
        .await
        .unwrap();
    let scope = ApprovalScope::Servers {
        look: 2,
        change: 1,
        always: true,
    };
    assert_eq!(state(1), CardState::Approved { scope, on: None });

    // What it leaves in Settings.
    let me = core.store().device_hex();
    core.store()
        .write(move |ctx| {
            let area = aitvaras_store::servers::Area {
                server: "home".into(),
                place: "{}".into(),
                changes: true,
            };
            aitvaras_store::servers::allow_always(ctx, &me, id, "a@b", &area)?;
            aitvaras_store::servers::join(ctx, &me, id, "home")
        })
        .await
        .unwrap();
    let chats = ChatsMirror::new();
    let _s = core.subscribe_chats(chats.clone());
    let shown = || chats.get(&chat).map_or(0, |chat| chat.servers.len());
    chats.deliveries.until(|| shown() == 1).await;
    let (sender, mut rows) = tokio::sync::mpsc::unbounded_channel();
    let _permissions = core.subscribe_permissions(std::sync::Arc::new(Permissions(sender)));
    let Some(aitvaras_viewmodels::permissions::PermissionsPatch::Reset { rows }) =
        rows.recv().await
    else {
        panic!("no rows");
    };
    assert_eq!(
        rows[0].tool,
        "Work on your server “home” (a@b): look and change"
    );
    core.remove_grant(&rows[0].id).await.unwrap();
    chats.deliveries.until(|| shown() == 0).await;
    core.shutdown().await;
}

/// The user's servers stand on the chat until the user ends them (D42).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chats_servers_show_and_end() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Look")
        .await
        .unwrap();
    let chats = ChatsMirror::new();
    let _s = core.subscribe_chats(chats.clone());
    let id = aitvaras_model::ChatId(chat.parse().unwrap());
    core.store()
        .write(move |ctx| {
            for (server, changes) in [("nas", true), ("home", false)] {
                let area = aitvaras_store::servers::Area {
                    server: server.into(),
                    place: "{}".into(),
                    changes,
                };
                aitvaras_store::servers::allow(ctx, id, &area)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let shown = |chats: &ChatsMirror| -> Vec<(String, bool)> {
        let servers = chats
            .get(&chat)
            .map(|chat| chat.servers)
            .unwrap_or_default();
        servers.into_iter().map(|s| (s.name, s.changes)).collect()
    };
    let both = [("home".to_owned(), false), ("nas".to_owned(), true)];
    chats.deliveries.until(|| shown(&chats) == both).await;
    core.end_server(&chat, "nas").await.unwrap();
    chats.deliveries.until(|| shown(&chats) == both[..1]).await;
    // One that isn't there changes nothing.
    core.end_server(&chat, "nas").await.unwrap();
    assert!(core.end_server("x", "home").await.is_err());
    core.shutdown().await;
}
