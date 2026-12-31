//! Random turns of a parent's subchats. After every step the app's copy of
//! the rows, built only from patches, equals a fresh subscription.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use aitvaras_agents::{AgentEvent, RequestId, RequestKind};
use aitvaras_model::ProjectId;
use aitvaras_testkit::FakeAgent;
use aitvaras_viewmodels::markdown::{ImageSource, MdBlockKind};
use aitvaras_viewmodels::{ChatAgent, Core, TranscriptItem};
use common::chat::{ChatHarness, SubchatsMirror, message, open_chats};
use common::until_either;
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Step {
    Message,
    Tool,
    Asks,
    Ends,
    Stops,
    Seen,
    Goes,
    Another,
}

fn step() -> impl Strategy<Value = (usize, Step)> {
    let step = prop_oneof![
        2 => Just(Step::Message),
        2 => Just(Step::Tool),
        2 => Just(Step::Asks),
        2 => Just(Step::Ends),
        1 => Just(Step::Stops),
        2 => Just(Step::Seen),
        2 => Just(Step::Goes),
        1 => Just(Step::Another),
    ];
    (0..3_usize, step)
}

async fn start(c: &ChatHarness, parent: &str) -> (String, Arc<FakeAgent>) {
    let before = c.launcher.launched();
    let project = ProjectId::GENERAL.to_string();
    let agent = ChatAgent::ClaudeCode;
    let chat =
        c.h.core
            .start_subchat(
                parent,
                &project,
                agent,
                "Look",
                None,
                false,
                &[],
                None,
                None,
            )
            .await
            .unwrap();
    while c.launcher.launched() == before {
        tokio::task::yield_now().await;
    }
    (chat, c.launcher.latest().await)
}

async fn agrees(core: &Core, parent: &str, mirror: &SubchatsMirror) {
    let fresh = SubchatsMirror::new();
    let _sub = core.subscribe_subchats(parent, fresh.clone()).unwrap();
    until_either(&mirror.deliveries, &fresh.deliveries, || {
        fresh.deliveries.count() > 0 && mirror.rows() == fresh.rows()
    })
    .await;
    let rows = mirror.rows();
    assert!(rows.is_sorted_by_key(|row| row.urgency), "{rows:?}");
    assert!(
        rows.iter()
            .all(|row| row.cards.is_empty() || row.urgency == 0)
    );
}

/// The same for the chats that wait for the user, which are those with a
/// card and no others.
async fn waiting_agrees(core: &Core, mirror: &SubchatsMirror, parent: &SubchatsMirror) {
    let fresh = SubchatsMirror::new();
    let _sub = core.subscribe_waiting(fresh.clone());
    until_either(&mirror.deliveries, &fresh.deliveries, || {
        fresh.deliveries.count() > 0 && mirror.rows() == fresh.rows()
    })
    .await;
    // Not one step later than the parent's own rows.
    let with_card = |mirror: &SubchatsMirror| {
        let rows = mirror.rows().into_iter();
        rows.filter(|row| !row.cards.is_empty())
            .map(|row| row.chat.id)
            .collect::<std::collections::BTreeSet<_>>()
    };
    until_either(&mirror.deliveries, &parent.deliveries, || {
        with_card(mirror) == with_card(parent) && mirror.rows().len() == with_card(mirror).len()
    })
    .await;
}

/// A subchat's plan shows in its parent too. Its picture shows in its own
/// transcript; the card doesn't claim that it is missing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_plan_says_where_its_pictures_are() {
    let c = open_chats().await;
    let core = &c.h.core;
    let general = ProjectId::GENERAL.to_string();
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("a.png"), common::chat::png(4, 4)).unwrap();
    core.set_project_folder(&general, Some(folder.path().to_string_lossy().into()))
        .await
        .unwrap();
    let parent = core
        .start_chat(&general, ChatAgent::ClaudeCode, "Go")
        .await
        .unwrap();
    c.launcher.latest().await;
    let mirror = SubchatsMirror::new();
    let _sub = core.subscribe_subchats(&parent, mirror.clone()).unwrap();
    let (_, agent) = start(&c, &parent).await;
    agent.emit(AgentEvent::Request {
        id: RequestId("plan".into()),
        call: None,
        kind: RequestKind::Plan {
            text: "![a](a.png)\n\n![b](b.png)".into(),
        },
    });
    let notes = || -> Vec<String> {
        let rows = mirror.rows();
        let cards = rows.iter().flat_map(|row| &row.cards);
        cards
            .filter_map(|card| match &card.item {
                TranscriptItem::Plan { plan, .. } => Some(&plan.blocks),
                _ => None,
            })
            .flatten()
            .filter_map(|block| match &block.kind {
                MdBlockKind::Image {
                    source: ImageSource::Unavailable { note, .. },
                    ..
                } => Some(note.clone()),
                _ => None,
            })
            .collect()
    };
    mirror.deliveries.until(|| notes().len() == 2).await;
    assert_eq!(
        notes(),
        [
            "is on the device that runs this chat",
            "isn't in this chat's folder"
        ]
    );
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, ..ProptestConfig::default() })]

    #[test]
    fn the_mirror_always_equals_the_rows(steps in prop::collection::vec(step(), 1..14)) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let c = open_chats().await;
            let core = &c.h.core;
            let parent = core
                .start_chat(&ProjectId::GENERAL.to_string(), ChatAgent::ClaudeCode, "Go")
                .await
                .unwrap();
            c.launcher.latest().await;
            let mirror = SubchatsMirror::new();
            let _sub = core.subscribe_subchats(&parent, mirror.clone()).unwrap();
            let waiting = SubchatsMirror::new();
            let _waiting = core.subscribe_waiting(waiting.clone());
            let mut chats = vec![start(&c, &parent).await];
            for (n, (which, step)) in steps.into_iter().enumerate() {
                let (chat, agent) = &chats[which % chats.len()];
                match step {
                    Step::Message => agent.emit(message(&format!("m{n}"), "Looking")),
                    Step::Tool => agent.emit(AgentEvent::ToolStarted {
                        call: format!("t{n}"),
                        name: "Read".into(),
                        input: serde_json::json!({ "file_path": "src/main.rs" }),
                    }),
                    Step::Asks => agent.request(&format!("r{n}"), "Bash"),
                    Step::Ends => agent.end_turn(),
                    Step::Stops => core.stop_chat(chat).await.unwrap(),
                    Step::Seen => core.mark_chat_seen(chat).await.unwrap(),
                    Step::Goes => core.send_message(chat, "Go on").await.unwrap(),
                    Step::Another => chats.push(start(&c, &parent).await),
                }
                agrees(core, &parent, &mirror).await;
                waiting_agrees(core, &waiting, &mirror).await;
            }
        });
    }
}
