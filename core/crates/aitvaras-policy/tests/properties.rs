//! Policy invariants over random sequences of calls and answers.

// Test helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use aitvaras_model::{
    ApprovalScope, DecidedBy, IdSource, InvocationId, Mode, Outcome, Provenance, Risk,
};
use aitvaras_policy::{Engine, Review, ToolCall, ToolRegistry, Verdict, decide};
use aitvaras_store::{Store, StoreConfig, activity, approvals};
use aitvaras_testkit::{FakeTool, ManualClock, RecordingNotifier, SequentialIds};
use proptest::prelude::*;

#[derive(Clone, Copy, Debug)]
enum Answer {
    Once,
    Project,
    Deny,
    Stop,
    /// The caller goes away while the card waits.
    Drop,
}

fn answer() -> impl Strategy<Value = Answer> {
    prop_oneof![
        Just(Answer::Once),
        Just(Answer::Project),
        Just(Answer::Deny),
        Just(Answer::Stop),
        Just(Answer::Drop),
    ]
}

fn mode() -> impl Strategy<Value = Mode> {
    prop_oneof![Just(Mode::Ask), Just(Mode::Auto), Just(Mode::FullAccess)]
}

fn risk() -> impl Strategy<Value = Risk> {
    prop_oneof![
        Just(Risk::Read),
        Just(Risk::ReversibleWrite),
        Just(Risk::Confirmable)
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn every_effect_is_decided_and_logged_exactly_once(
        steps in prop::collection::vec((risk(), mode(), answer(), any::<bool>()), 1..14)
    ) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(run(steps))?;
    }
}

fn open(path: &Path, ids: Arc<SequentialIds>) -> Store {
    Store::open(StoreConfig {
        path: path.to_path_buf(),
        clock: ManualClock::new(),
        ids,
        readers: 2,
    })
    .unwrap()
}

/// A new, migrated database. Each case starts from a copy: the migrations
/// cost more than the case, and more with every one added. Closing the store
/// leaves everything in the one file.
static MIGRATED: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("aitvaras.db");
    drop(open(&path, SequentialIds::new()));
    std::fs::read(path).unwrap()
});

async fn run(steps: Vec<(Risk, Mode, Answer, bool)>) -> Result<(), TestCaseError> {
    let dir = tempfile::tempdir().unwrap();
    let ids = SequentialIds::new();
    let path = dir.path().join("aitvaras.db");
    std::fs::write(&path, &*MIGRATED).unwrap();
    let store = open(&path, ids.clone());
    let tools = [
        FakeTool::new("t.read", Risk::Read),
        FakeTool::new("t.write", Risk::ReversibleWrite),
        FakeTool::new("t.confirm", Risk::Confirmable),
    ];
    let mut registry = ToolRegistry::new();
    for tool in &tools {
        registry.register(tool.clone());
    }
    let engine = Engine::new(store.clone(), registry, RecordingNotifier::new());
    engine.recover().await.unwrap();
    let project = store.write(|ctx| ctx.create_project("P")).await.unwrap().id;

    let mut effects = 0usize;
    let mut modes = HashMap::new();
    for (risk, mode, answer, with_project) in steps {
        let name = match risk {
            Risk::Read => "t.read",
            Risk::ReversibleWrite => "t.write",
            Risk::Confirmable => "t.confirm",
        };
        if risk.is_effect() {
            effects += 1;
        }
        let id = InvocationId::new(ids.as_ref() as &dyn IdSource);
        modes.insert(id, mode);
        let call = ToolCall {
            tool: name.into(),
            input: serde_json::json!({}),
            project: with_project.then_some(project),
            provenance: Provenance::default(),
            chat_mode: false,
            mode,
        };
        let mut changes = store.subscribe();
        let engine_for_call = engine.clone();
        let mut handle = tokio::spawn(async move { engine_for_call.invoke(id, call).await });

        // Wait until the call either finished or put up its card. Only this
        // call's card: a dropped call's card stays pending until its guard's
        // write lands.
        let card = loop {
            let pending = store.read(approvals::pending).unwrap();
            if let Some(card) = pending.into_iter().find(|card| card.invocation == id) {
                break Some(card);
            }
            tokio::select! {
                _ = &mut handle => break None,
                _ = changes.recv() => {}
            }
        };
        if let Some(card) = card {
            match answer {
                Answer::Once => engine.approve(card.id, ApprovalScope::Once).await.unwrap(),
                Answer::Project if card.project.is_some() => engine
                    .approve(card.id, ApprovalScope::Project)
                    .await
                    .unwrap(),
                Answer::Project => engine.approve(card.id, ApprovalScope::Once).await.unwrap(),
                Answer::Deny => engine.deny(card.id, None).await.unwrap(),
                Answer::Stop => engine.stop(id).await.unwrap(),
                Answer::Drop => handle.abort(),
            }
            let _ = handle.await;
        }
    }

    // Let queued guard writes land: one more write queued now commits after
    // all of them.
    store.write(|_| Ok(())).await.unwrap();
    let entries = store.read(|c| activity::range(c, 1, 1 << 40)).unwrap();

    prop_assert_eq!(entries.len(), effects, "one entry per effect");
    let ran = entries.iter().filter(|e| e.outcome.ran()).count();
    prop_assert_eq!(ran, tools[1].runs() + tools[2].runs(), "entries match runs");
    for entry in &entries {
        let by = match &entry.outcome {
            Outcome::Succeeded { decided_by } | Outcome::Failed { decided_by, .. } => {
                decided_by.clone()
            }
            _ => continue,
        };
        let mode = modes[&entry.invocation];
        match by {
            DecidedBy::Policy => prop_assert_eq!(
                decide(mode, entry.risk, false, false, Review::NotReviewed),
                Verdict::Run(DecidedBy::Policy),
                "an effect ran without asking where {} asks",
                mode
            ),
            DecidedBy::FullAccess => prop_assert_eq!(mode, Mode::FullAccess),
            DecidedBy::Grant | DecidedBy::User { .. } => {
                prop_assert_ne!(mode, Mode::FullAccess, "Full access never asks")
            }
            DecidedBy::Reviewer => prop_assert!(false, "no reviewer in these calls"),
        }
    }
    prop_assert!(store.read(approvals::pending).unwrap().is_empty());
    Ok(())
}
