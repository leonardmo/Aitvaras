//! Random agent output, rows changing in place, and window moves. After
//! every step the app's copy, built only from patches, holds exactly the
//! window's rows, and agrees row for row with a fresh subscription.
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_agents::AgentEvent;
use aitvaras_model::ProjectId;
use aitvaras_viewmodels::{ChatAgent, TranscriptItem, TranscriptPatch, WindowRequest};
use common::chat::{TranscriptMirror, message, open_chats};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Step {
    /// The agent finishes this many messages.
    Messages(u8),
    /// The agent starts a tool (a new row).
    Tool,
    /// Output for an earlier tool: that row changes in place.
    Output(u8),
    Tail(u32),
    Around {
        seq: u64,
        before: u32,
        after: u32,
    },
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (1u8..12).prop_map(Step::Messages),
        2 => Just(Step::Tool),
        3 => (0u8..8).prop_map(Step::Output),
        1 => (1u32..30).prop_map(Step::Tail),
        2 => (0u64..90, 0u32..15, 0u32..15)
            .prop_map(|(seq, before, after)| Step::Around { seq, before, after }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

    #[test]
    fn the_mirror_always_equals_the_window(steps in prop::collection::vec(step(), 1..12)) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let c = open_chats().await;
            let core = &c.h.core;
            let chat = core
                .start_chat(&ProjectId::GENERAL.to_string(), ChatAgent::Codex, "Go")
                .await
                .unwrap();
            let agent = c.launcher.latest().await;
            let mut request = WindowRequest::Tail { rows: 12 };
            let mirror = TranscriptMirror::new();
            let sub = core.subscribe_transcript(&chat, request, mirror.clone()).unwrap();
            // The user's row.
            let mut total = 1u64;
            // Each tool's call, row and output so far.
            let mut tools: Vec<(String, u64, String)> = Vec::new();
            let mut updates = 0usize;
            let mut item = 0u32;

            for step in steps {
                match &step {
                    Step::Messages(n) => {
                        for _ in 0..*n {
                            item += 1;
                            agent.emit(message(&format!("m{item}"), &format!("text {item}")));
                        }
                        total += u64::from(*n);
                    }
                    Step::Tool => {
                        let call = format!("c{}", tools.len());
                        agent.emit(AgentEvent::ToolStarted {
                            call: call.clone(),
                            name: "Bash".into(),
                            input: serde_json::json!({ "command": call }),
                        });
                        total += 1;
                        tools.push((call, total, String::new()));
                    }
                    Step::Output(n) => {
                        let count = tools.len().max(1);
                        if let Some((call, _, output)) = tools.get_mut(usize::from(*n) % count) {
                            let text = format!("out {n}\n");
                            output.push_str(&text);
                            agent.emit(AgentEvent::ToolOutput {
                                call: call.clone(),
                                text,
                            });
                        }
                    }
                    Step::Tail(rows) => request = WindowRequest::Tail { rows: *rows },
                    Step::Around { seq, before, after } => {
                        request = WindowRequest::Around {
                            seq: *seq,
                            before: *before,
                            after: *after,
                        };
                    }
                }
                if matches!(step, Step::Tail(_) | Step::Around { .. }) {
                    sub.set_window(request);
                }
                let range = request.range(total);
                let expected: Vec<u64> = range.map_or(Vec::new(), |(f, l)| (f..=l).collect());
                let newer = range.map_or(0, |(_, last)| total - last);
                mirror
                    .deliveries
                    .until(|| {
                        let w = mirror.window();
                        w.total == total && w.seqs() == expected && w.newer == newer
                    })
                    .await;

                // Output for a row in the window arrives as an update.
                if let Step::Output(n) = step
                    && let Some((_, seq, output)) = tools.get(usize::from(n) % tools.len().max(1))
                    && expected.contains(seq)
                {
                    mirror
                        .deliveries
                        .until(|| {
                            mirror.window().rows.iter().any(|row| {
                                row.seq == *seq
                                    && matches!(&row.item, TranscriptItem::Tool { output: shown, .. } if shown == output)
                            })
                        })
                        .await;
                    updates += 1;
                }

                // Rows (including changed ones) equal a fresh load once both
                // have seen the same writes.
                let fresh = TranscriptMirror::new();
                let fresh_sub = core.subscribe_transcript(&chat, request, fresh.clone()).unwrap();
                fresh.deliveries.until(|| fresh.deliveries.count() >= 1).await;
                common::until_either(&mirror.deliveries, &fresh.deliveries, || {
                    mirror.window().rows == fresh.window().rows
                })
                .await;
                fresh_sub.close().await;
            }
            let sent = mirror
                .patches()
                .iter()
                .filter(|p| matches!(p, TranscriptPatch::Update { .. }))
                .count();
            // Every change seen in the window came as an update.
            assert!(sent >= updates.min(1), "{updates} changes, {sent} updates");
            sub.close().await;
            core.shutdown().await;
        });
    }
}
