//! The policy engine end to end against a real store.

// Test helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::Duration;

use aitvaras_model::{
    ApprovalCard, ApprovalScope, CardState, CommandWarning, DecidedBy, Grant, IdSource,
    InvocationId, Mode, NotificationKind, Outcome, ProjectId, Provenance, Risk, Tool,
    ToolDefinition, ToolError, ToolOutput, Trigger,
};
use aitvaras_policy::{
    CallResult, DecisionError, Engine, FullAccess, PolicyError, StopReason, ToolCall, ToolRegistry,
};
use aitvaras_store::activity;
use aitvaras_store::approvals;
use aitvaras_store::ops::has_grant;
use aitvaras_store::{Store, StoreConfig};
use aitvaras_testkit::{FakeTool, ManualClock, RecordingNotifier, SequentialIds};
use serde_json::json;

struct Setup {
    clock: Arc<ManualClock>,
    engine: Arc<Engine>,
    store: Store,
    notifier: Arc<RecordingNotifier>,
    ids: Arc<SequentialIds>,
    project: ProjectId,
    _dir: tempfile::TempDir,
}

async fn setup(tools: &[Arc<FakeTool>]) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let ids = SequentialIds::new();
    let clock = ManualClock::new();
    let store = Store::open(StoreConfig {
        path: dir.path().join("aitvaras.db"),
        clock: clock.clone(),
        ids: ids.clone(),
        readers: 2,
    })
    .unwrap();
    let mut registry = ToolRegistry::new();
    for tool in tools {
        registry.register(tool.clone());
    }
    let notifier = RecordingNotifier::new();
    let engine = Engine::new(store.clone(), registry, notifier.clone());
    engine.recover().await.unwrap();
    let project = store.write(|ctx| ctx.create_project("P")).await.unwrap().id;
    Setup {
        clock,
        engine,
        store,
        notifier,
        ids,
        project,
        _dir: dir,
    }
}

impl Setup {
    fn call(&self, tool: &str) -> ToolCall {
        ToolCall {
            tool: tool.into(),
            input: json!({"path": "notes.md"}),
            project: Some(self.project),
            provenance: Provenance::default(),
            chat_mode: false,
            mode: Mode::Auto,
        }
    }

    fn invocation(&self) -> InvocationId {
        InvocationId::new(self.ids.as_ref() as &dyn IdSource)
    }

    fn entries(&self) -> Vec<aitvaras_model::ActivityEntry> {
        self.store
            .read(|c| activity::range(c, 1, u64::MAX >> 2))
            .unwrap()
    }

    /// Waits until a card is pending and returns the newest one.
    async fn pending_card(&self) -> ApprovalCard {
        self.wait_until(|s| s.store.read(approvals::pending).unwrap().pop())
            .await
    }

    /// Re-checks `f` after every commit until it returns something.
    async fn wait_until<T>(&self, f: impl Fn(&Self) -> Option<T>) -> T {
        // Subscribe before the first check, so no commit is missed.
        let mut changes = self.store.subscribe();
        loop {
            if let Some(value) = f(self) {
                return value;
            }
            tokio::time::timeout(Duration::from_secs(10), changes.recv())
                .await
                .expect("nothing changed")
                .expect("store closed");
        }
    }

    /// Starts `call` in the background; it waits for its card.
    fn spawn(
        &self,
        id: InvocationId,
        call: ToolCall,
    ) -> tokio::task::JoinHandle<Result<CallResult, PolicyError>> {
        let engine = self.engine.clone();
        tokio::spawn(async move { engine.invoke(id, call).await })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_run_without_an_entry_and_reversible_writes_run_with_one() {
    let read = FakeTool::new("files.read", Risk::Read);
    let write = FakeTool::new("files.tidy", Risk::ReversibleWrite);
    let s = setup(&[read.clone(), write.clone()]).await;

    let r = s
        .engine
        .invoke(s.invocation(), s.call("files.read"))
        .await
        .unwrap();
    assert!(matches!(r, CallResult::Succeeded(_)));
    assert!(s.entries().is_empty());

    let id = s.invocation();
    let r = s.engine.invoke(id, s.call("files.tidy")).await.unwrap();
    assert!(matches!(r, CallResult::Succeeded(_)));
    let entries = s.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].invocation, id);
    assert_eq!(
        entries[0].outcome,
        Outcome::Succeeded {
            decided_by: DecidedBy::Policy
        }
    );
    assert!(
        entries[0].provenance.device.is_some(),
        "the executing device is recorded"
    );
    assert_eq!((read.runs(), write.runs()), (1, 1));
    assert!(s.notifier.posted().is_empty());
}

/// Runs like a read, and says that it changes something (D38).
#[derive(Debug)]
struct LoggedRead(Arc<FakeTool>);

#[async_trait::async_trait]
impl aitvaras_model::Tool for LoggedRead {
    fn definition(&self) -> &aitvaras_model::ToolDefinition {
        self.0.definition()
    }
    fn describe(&self, input: &serde_json::Value) -> String {
        self.0.describe(input)
    }
    fn is_logged(&self) -> bool {
        true
    }
    async fn run(
        &self,
        input: serde_json::Value,
    ) -> Result<aitvaras_model::ToolOutput, aitvaras_model::ToolError> {
        self.0.run(input).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_logged_read_has_an_entry_and_no_card_in_any_mode() {
    let s = setup(&[]).await;
    let mut expected = 0;
    for mode in [Mode::Ask, Mode::Auto, Mode::FullAccess] {
        for tool in [
            FakeTool::new("git.fetch", Risk::Read),
            FakeTool::failing("git.fetch", Risk::Read),
        ] {
            let id = s.invocation();
            let mut call = s.call("git.fetch");
            call.mode = mode;
            let tool = Arc::new(LoggedRead(tool));
            let result = s.engine.invoke_tool(id, tool, call).await.unwrap();
            expected += 1;
            let entries = s.entries();
            assert_eq!(entries.len(), expected, "{mode}");
            let entry = entries.last().unwrap();
            assert_eq!(entry.invocation, id);
            match (&result, &entry.outcome) {
                (CallResult::Succeeded(_), Outcome::Succeeded { decided_by })
                | (CallResult::Failed(_), Outcome::Failed { decided_by, .. }) => {
                    assert_eq!(*decided_by, DecidedBy::Policy);
                }
                other => panic!("{mode}: {other:?}"),
            }
        }
    }
    assert!(s.notifier.posted().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_tools_are_refused_without_an_effect() {
    let s = setup(&[]).await;
    let error = s
        .engine
        .invoke(s.invocation(), s.call("nope"))
        .await
        .unwrap_err();
    assert!(matches!(error, PolicyError::UnknownTool(ref name) if name == "nope"));
    assert!(s.entries().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn confirmable_waits_for_approval_and_allow_once_runs_it_once() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let id = s.invocation();
    let call = s.spawn(id, s.call("files.write"));

    let card = s.pending_card().await;
    assert_eq!(card.invocation, id);
    assert_eq!(tool.runs(), 0, "nothing runs before the answer");

    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    assert!(matches!(
        call.await.unwrap().unwrap(),
        CallResult::Succeeded(_)
    ));
    assert_eq!(tool.runs(), 1);
    // Posted once the card was stored (the card can be visible a moment
    // before the notification).
    let posted = s.notifier.posted();
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].kind, NotificationKind::NeedsYou);
    assert_eq!(posted[0].id, card.id.to_string());
    assert_eq!(
        s.entries()[0].outcome,
        Outcome::Succeeded {
            decided_by: DecidedBy::User {
                scope: ApprovalScope::Once
            }
        }
    );

    // Allow once grants nothing: the next call asks again.
    let next = s.spawn(s.invocation(), s.call("files.write"));
    let card = s.pending_card().await;
    s.engine.deny(card.id, None).await.unwrap();
    next.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn always_allow_grants_exactly_this_definition_in_this_project() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;

    let first = s.spawn(s.invocation(), s.call("files.write"));
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    first.await.unwrap().unwrap();

    // Covered by the grant now: runs without a card.
    let r = s
        .engine
        .invoke(s.invocation(), s.call("files.write"))
        .await
        .unwrap();
    assert!(matches!(r, CallResult::Succeeded(_)));
    assert_eq!(
        s.entries().last().unwrap().outcome,
        Outcome::Succeeded {
            decided_by: DecidedBy::Grant
        }
    );

    // Another project isn't covered.
    let other = s
        .store
        .write(|ctx| ctx.create_project("Q"))
        .await
        .unwrap()
        .id;
    let mut call = s.call("files.write");
    call.project = Some(other);
    let pending = s.spawn(s.invocation(), call);
    let card = s.pending_card().await;
    s.engine.deny(card.id, None).await.unwrap();
    pending.await.unwrap().unwrap();
    assert_eq!(tool.runs(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_definition_drops_the_grant() {
    #[derive(Debug)]
    struct Versioned(aitvaras_model::ToolDefinition);
    #[async_trait::async_trait]
    impl Tool for Versioned {
        fn definition(&self) -> &aitvaras_model::ToolDefinition {
            &self.0
        }
        fn describe(&self, _: &serde_json::Value) -> String {
            "write".into()
        }
        async fn run(
            &self,
            _: serde_json::Value,
        ) -> Result<aitvaras_model::ToolOutput, aitvaras_model::ToolError> {
            Ok(aitvaras_model::ToolOutput {
                summary: "ok".into(),
                detail: None,
            })
        }
    }
    let v1 = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&v1)).await;
    let first = s.spawn(s.invocation(), s.call("files.write"));
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    first.await.unwrap().unwrap();

    let mut definition = v1.definition().clone();
    definition.input_schema =
        json!({"type": "object", "properties": {"delete": {"type": "boolean"}}});
    s.engine.register_tool(Arc::new(Versioned(definition)));
    let again = s.spawn(s.invocation(), s.call("files.write"));
    let card = s.pending_card().await;
    assert_ne!(card.definition_hash, v1.definition().hash());
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    again.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn deny_gives_the_agent_the_reason_and_runs_nothing() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let call = s.spawn(s.invocation(), s.call("files.write"));
    let card = s.pending_card().await;
    s.engine
        .deny(card.id, Some("not in this folder".into()))
        .await
        .unwrap();
    let result = call.await.unwrap().unwrap();
    assert_eq!(
        result.message_for_agent(),
        "Blocked by Aitvaras: not in this folder"
    );
    assert_eq!(tool.runs(), 0);
    let entries = s.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].outcome,
        Outcome::Denied {
            reason: Some("not in this folder".into())
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_and_bogus_answers_are_refused() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let call = s.spawn(s.invocation(), s.call("files.write"));
    let card = s.pending_card().await;
    s.engine
        .approve_on(card.id, ApprovalScope::Once, Some("Phone".into()))
        .await
        .unwrap();
    let again = s.engine.approve(card.id, ApprovalScope::Once).await;
    assert!(matches!(
        again,
        Err(DecisionError::AlreadyDecided(CardState::Approved { .. }))
    ));
    let deny_after = s.engine.deny_on(card.id, None, Some("Tablet".into())).await;
    assert!(matches!(deny_after, Err(DecisionError::AlreadyDecided(_))));
    // The card keeps who answered first.
    let first = CardState::Approved {
        scope: ApprovalScope::Once,
        on: Some("Phone".into()),
    };
    assert_eq!(s.card(&card), first);
    call.await.unwrap().unwrap();
    assert_eq!(tool.runs(), 1, "the second approval ran nothing");

    let bogus = aitvaras_model::CardId::new(s.ids.as_ref() as &dyn IdSource);
    assert!(matches!(
        s.engine.approve(bogus, ApprovalScope::Once).await,
        Err(DecisionError::NotFound)
    ));
    assert!(matches!(
        s.engine.stop(s.invocation()).await,
        Err(DecisionError::NotFound)
    ));
    assert_eq!(s.entries().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn allow_for_project_needs_a_project() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let mut call = s.call("files.write");
    call.project = None;
    let pending = s.spawn(s.invocation(), call);
    let card = s.pending_card().await;
    assert!(matches!(
        s.engine.approve(card.id, ApprovalScope::Project).await,
        Err(DecisionError::NoProjectForGrant)
    ));
    // The card is still pending and can be answered.
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    pending.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn approval_racing_stop_has_exactly_one_winner() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let mut approvals_won = 0;
    for round in 0..40 {
        let id = s.invocation();
        let call = s.spawn(id, s.call("files.write"));
        let card = s.pending_card().await;
        // Both are in flight at once; which reaches the writer first
        // alternates, so both outcomes are exercised.
        let (approve, stop) = if round % 2 == 0 {
            tokio::join!(
                s.engine.approve(card.id, ApprovalScope::Once),
                s.engine.stop(id)
            )
        } else {
            let (stop, approve) = tokio::join!(
                s.engine.stop(id),
                s.engine.approve(card.id, ApprovalScope::Once)
            );
            (approve, stop)
        };
        assert!(
            approve.is_ok() != stop.is_ok(),
            "round {round}: exactly one wins"
        );
        let result = call.await.unwrap().unwrap();
        if approve.is_ok() {
            approvals_won += 1;
            assert!(matches!(result, CallResult::Succeeded(_)));
        } else {
            assert_eq!(result, CallResult::Cancelled);
        }
        assert_eq!(
            tool.runs(),
            approvals_won,
            "round {round}: ran iff approved"
        );
        assert_eq!(
            s.entries().len(),
            round + 1,
            "round {round}: one entry per call"
        );
    }
    assert!(
        approvals_won > 0 && approvals_won < 40,
        "both winners occurred: {approvals_won}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_call_is_recorded_as_stopped_once() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let id = s.invocation();
    let call = s.spawn(id, s.call("files.write"));
    let card = s.pending_card().await;
    call.abort();
    let _ = call.await;

    // The guard's write is queued; wait for it.
    let entries = s
        .wait_until(|s| Some(s.entries()).filter(|e| !e.is_empty()))
        .await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].outcome, Outcome::Cancelled);
    assert_eq!(
        s.store
            .read(|c| approvals::get(c, card.id))
            .unwrap()
            .unwrap()
            .state,
        CardState::Cancelled
    );
    // Answering it now changes nothing.
    assert!(
        s.engine
            .approve(card.id, ApprovalScope::Once)
            .await
            .is_err()
    );
    assert_eq!(tool.runs(), 0);
    assert_eq!(s.entries().len(), 1);
}

impl Setup {
    fn granted(&self, card: &ApprovalCard) -> bool {
        let grant = Grant {
            project: self.project,
            tool: card.tool.clone(),
            definition_hash: card.definition_hash.clone(),
        };
        self.store.read(move |c| has_grant(c, &grant)).unwrap()
    }

    fn card(&self, card: &ApprovalCard) -> CardState {
        let id = card.id;
        self.store
            .read(move |c| approvals::get(c, id))
            .unwrap()
            .unwrap()
            .state
    }
}

/// Polls `future` once: what it does before it first waits has happened.
async fn poll_once<F: Future + Unpin>(future: &mut F) -> Option<F::Output> {
    std::future::poll_fn(|cx| {
        Poll::Ready(match Pin::new(&mut *future).poll(cx) {
            Poll::Ready(value) => Some(value),
            Poll::Pending => None,
        })
    })
    .await
}

/// "Always allow" whose write is queued before the call is dropped runs
/// before the call cancels its card (#337). It finds the call gone: the
/// card ends cancelled like the entry, and no grant is stored.
#[tokio::test]
async fn an_approval_queued_before_the_drop_finds_the_call_gone() {
    for scope in [ApprovalScope::Project, ApprovalScope::Once] {
        let tool = FakeTool::new("files.write", Risk::Confirmable);
        let s = setup(std::slice::from_ref(&tool)).await;
        let call = s.spawn(s.invocation(), s.call("files.write"));
        let card = s.pending_card().await;

        // Holds the store's writer, so the two writes run in the order
        // they are queued in: the approval's, then the dropped call's.
        let (release, held) = std::sync::mpsc::channel::<()>();
        s.store
            .write_detached(move |_| {
                let _ = held.recv();
                Ok(())
            })
            .unwrap();
        let mut approval = Box::pin(s.engine.approve(card.id, scope));
        assert!(poll_once(&mut approval).await.is_none());
        call.abort();
        let _ = call.await;
        release.send(()).unwrap();

        let answer = approval.await;
        assert!(
            matches!(
                answer,
                Err(DecisionError::AlreadyDecided(CardState::Cancelled))
            ),
            "{scope:?}: {answer:?}"
        );
        // After the dropped call's own write.
        s.store.write(|_| Ok(())).await.unwrap();
        assert_eq!(s.card(&card), CardState::Cancelled);
        assert!(!s.granted(&card));
        let entries = s.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].outcome, Outcome::Cancelled);
        assert_eq!(tool.runs(), 0);

        // The same call asks again, and an answer counts again.
        let again = s.spawn(s.invocation(), s.call("files.write"));
        let next = s.pending_card().await;
        s.engine
            .approve(next.id, ApprovalScope::Once)
            .await
            .unwrap();
        assert!(matches!(
            again.await.unwrap().unwrap(),
            CallResult::Succeeded(_)
        ));
        assert_eq!(tool.runs(), 1);
    }
}

/// The dropped call's cancel fails (a full disk, say) and the card stays
/// pending. The call is still gone: "Always allow" cancels the card itself
/// and stores nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_call_stays_gone_when_its_cancel_fails() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let call = s.spawn(s.invocation(), s.call("files.write"));
    let card = s.pending_card().await;

    let sql = |sql: &'static str| {
        s.store.write(move |ctx| {
            ctx.conn().execute_batch(sql)?;
            Ok(())
        })
    };
    sql("CREATE TRIGGER full BEFORE UPDATE ON approvals
         BEGIN SELECT RAISE(ABORT, 'disk full'); END")
    .await
    .unwrap();
    call.abort();
    let _ = call.await;
    // After the dropped call's write, which failed.
    sql("DROP TRIGGER full").await.unwrap();
    assert_eq!(s.card(&card), CardState::Pending);
    assert!(s.entries().is_empty());

    let answer = s.engine.approve(card.id, ApprovalScope::Project).await;
    assert!(
        matches!(
            answer,
            Err(DecisionError::AlreadyDecided(CardState::Cancelled))
        ),
        "{answer:?}"
    );
    assert_eq!(s.card(&card), CardState::Cancelled);
    assert!(!s.granted(&card));
    let entries = s.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].outcome, Outcome::Cancelled);
    assert_eq!(tool.runs(), 0);
}

/// The agent stopped waiting: the card has expired, whether the answer comes
/// before the call is dropped or after, and the log says why nothing ran.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_the_agent_gave_up_expires() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    for (n, dropped_first) in [false, true].into_iter().enumerate() {
        let id = s.invocation();
        let watched = s
            .engine
            .watch_stop(id, Arc::new(|| Some(StopReason::GivenUp)));
        let call = s.spawn(id, s.call("files.write"));
        let card = s.pending_card().await;
        if dropped_first {
            call.abort();
            assert!(call.await.is_err());
        }
        let answer = s.engine.approve(card.id, ApprovalScope::Project).await;
        assert!(
            matches!(
                answer,
                Err(DecisionError::AlreadyDecided(CardState::Expired))
            ),
            "{answer:?}"
        );
        assert_eq!(s.card(&card), CardState::Expired);
        assert!(!s.granted(&card));
        assert_eq!(s.entries().len(), n + 1);
        assert_eq!(s.entries()[n].outcome, Outcome::Expired);
        drop(watched);
    }
    assert_eq!(tool.runs(), 0);
}

/// A caller that stops a call by dropping it says so first (`watch_stop`).
/// From then on an answer to the card comes too late, before the call is
/// dropped too.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_its_caller_stopped_isnt_approved_any_more() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let watch = |id, stopped: &Arc<AtomicBool>| {
        let stopped = stopped.clone();
        s.engine.watch_stop(
            id,
            Arc::new(move || {
                stopped
                    .load(Ordering::SeqCst)
                    .then_some(StopReason::Stopped)
            }),
        )
    };

    // Watched but not stopped: an answer counts as always.
    let running = Arc::new(AtomicBool::new(false));
    let id = s.invocation();
    let watched = watch(id, &running);
    let call = s.spawn(id, s.call("files.write"));
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    assert!(matches!(
        call.await.unwrap().unwrap(),
        CallResult::Succeeded(_)
    ));
    drop(watched);
    assert_eq!(tool.runs(), 1);

    for scope in [ApprovalScope::Project, ApprovalScope::Once] {
        let before = s.entries().len();
        let stopped = Arc::new(AtomicBool::new(false));
        let id = s.invocation();
        let watched = watch(id, &stopped);
        let call = s.spawn(id, s.call("files.write"));
        let card = s.pending_card().await;

        stopped.store(true, Ordering::SeqCst);
        let answer = s.engine.approve(card.id, scope).await;
        assert!(
            matches!(
                answer,
                Err(DecisionError::AlreadyDecided(CardState::Cancelled))
            ),
            "{scope:?}: {answer:?}"
        );
        assert_eq!(s.card(&card), CardState::Cancelled);
        assert!(!s.granted(&card));
        assert_eq!(s.entries().len(), before + 1);
        assert_eq!(s.entries()[before].outcome, Outcome::Cancelled);
        // A second answer is refused like any answer to a decided card.
        assert!(matches!(
            s.engine.approve(card.id, scope).await,
            Err(DecisionError::AlreadyDecided(CardState::Cancelled))
        ));

        // The caller drops the call: nothing runs, nothing more is logged.
        call.abort();
        let _ = call.await;
        drop(watched);
        s.store.write(|_| Ok(())).await.unwrap();
        assert_eq!(s.entries().len(), before + 1);
        assert_eq!(tool.runs(), 1);
    }

    // A watch that ended doesn't stop a later call that reuses nothing of it.
    let call = s.spawn(s.invocation(), s.call("files.write"));
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    call.await.unwrap().unwrap();
    assert_eq!(tool.runs(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_tool_is_logged_as_failed() {
    let tool = FakeTool::failing("files.tidy", Risk::ReversibleWrite);
    let s = setup(std::slice::from_ref(&tool)).await;
    let result = s
        .engine
        .invoke(s.invocation(), s.call("files.tidy"))
        .await
        .unwrap();
    assert!(matches!(result, CallResult::Failed(_)));
    assert!(matches!(s.entries()[0].outcome, Outcome::Failed { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn cards_pending_at_restart_become_interrupted_with_one_entry() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let pending = s.spawn(s.invocation(), s.call("files.write"));
    let card = s.pending_card().await;
    // The app ends: the waiting call is gone without a guard (process exit).
    std::mem::forget(pending);

    let notifier = RecordingNotifier::new();
    let mut registry = ToolRegistry::new();
    registry.register(tool.clone());
    let restarted = Engine::new(s.store.clone(), registry, notifier);
    assert_eq!(restarted.recover().await.unwrap(), 1);
    assert_eq!(
        s.store
            .read(|c| approvals::get(c, card.id))
            .unwrap()
            .unwrap()
            .state,
        CardState::Interrupted
    );
    assert!(matches!(
        restarted.approve(card.id, ApprovalScope::Once).await,
        Err(DecisionError::AlreadyDecided(CardState::Interrupted))
    ));
    let entries = s.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].outcome, Outcome::Interrupted);
    assert_eq!(restarted.recover().await.unwrap(), 0, "only once");
    assert_eq!(tool.runs(), 0);
}

/// Carry-over regression (#104): nothing is decided by a tool's name.
#[tokio::test(flavor = "multi_thread")]
async fn no_word_filter_false_positives() {
    let names = [
        "send_mail_draft",
        "post_query",
        "mail.search",
        "osascript",
        "calendar.sync",
    ];
    let tools: Vec<_> = names
        .iter()
        .map(|name| FakeTool::new(name, Risk::ReversibleWrite))
        .collect();
    let harmless_sounding = FakeTool::new("read_file", Risk::Confirmable);
    let mut all = tools.clone();
    all.push(harmless_sounding.clone());
    let s = setup(&all).await;

    for (name, tool) in names.iter().zip(&tools) {
        let result = s.engine.invoke(s.invocation(), s.call(name)).await.unwrap();
        assert!(matches!(result, CallResult::Succeeded(_)), "{name}");
        assert_eq!(tool.runs(), 1, "{name}");
    }
    assert!(s.store.read(approvals::pending).unwrap().is_empty());

    // And a harmless-sounding name doesn't skip the card.
    let call = s.spawn(s.invocation(), s.call("read_file"));
    let card = s.pending_card().await;
    assert_eq!(harmless_sounding.runs(), 0);
    s.engine.deny(card.id, None).await.unwrap();
    call.await.unwrap().unwrap();
}

/// Signals when it starts running, then never finishes.
#[derive(Debug)]
struct HangingTool {
    definition: aitvaras_model::ToolDefinition,
    started: Arc<tokio::sync::Notify>,
}

#[async_trait::async_trait]
impl Tool for HangingTool {
    fn definition(&self) -> &aitvaras_model::ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &serde_json::Value) -> String {
        "Hang".to_owned()
    }

    async fn run(
        &self,
        _input: serde_json::Value,
    ) -> Result<aitvaras_model::ToolOutput, aitvaras_model::ToolError> {
        self.started.notify_one();
        std::future::pending().await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_dropped_while_running_is_not_logged_as_never_run() {
    let s = setup(&[]).await;
    let started = Arc::new(tokio::sync::Notify::new());
    s.engine.register_tool(Arc::new(HangingTool {
        definition: aitvaras_model::ToolDefinition {
            name: "files.tidy".into(),
            title: "Tidy".into(),
            description: "Hangs".into(),
            risk: Risk::ReversibleWrite,
            input_schema: json!({}),
            annotations: None,
            always_asks: false,
        },
        started: started.clone(),
    }));
    let call = s.spawn(s.invocation(), s.call("files.tidy"));
    started.notified().await;
    call.abort();
    let _ = call.await;

    let entries = s
        .wait_until(|s| Some(s.entries()).filter(|e| !e.is_empty()))
        .await;
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].outcome,
        Outcome::Failed {
            decided_by: DecidedBy::Policy,
            error: aitvaras_policy::STOPPED_WHILE_RUNNING.to_owned(),
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_the_card_exists_still_stops_the_call() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    // Hold the writer, so the call can't write its card yet.
    let (open_gate, gate) = std::sync::mpsc::channel::<()>();
    s.store
        .write_detached(move |_| {
            let _ = gate.recv();
            Ok::<(), aitvaras_store::StoreError>(())
        })
        .unwrap();
    let id = s.invocation();
    // The stop's write is queued before the card's, so it finds no card.
    let mut stop = std::pin::pin!(s.engine.stop(id));
    tokio::select! {
        biased;
        _ = &mut stop => panic!("the writer is held"),
        () = std::future::ready(()) => {}
    }
    let call = s.spawn(id, s.call("files.write"));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !s.engine.is_stoppable(id) {
        assert!(
            std::time::Instant::now() < deadline,
            "the call never started"
        );
        tokio::task::yield_now().await;
    }
    open_gate.send(()).unwrap();

    stop.await.unwrap();
    assert_eq!(call.await.unwrap().unwrap(), CallResult::Cancelled);
    assert_eq!(tool.runs(), 0);
    let entries = s.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].outcome, Outcome::Cancelled);
    // No card is left waiting for an answer nobody can give.
    assert!(s.store.read(approvals::pending).unwrap().is_empty());
    assert!(!s.engine.is_stoppable(id));
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_refuses_calls_that_already_ran_or_are_unknown() {
    let tool = FakeTool::new("files.tidy", Risk::ReversibleWrite);
    let s = setup(std::slice::from_ref(&tool)).await;
    let id = s.invocation();
    s.engine.invoke(id, s.call("files.tidy")).await.unwrap();
    assert!(matches!(
        s.engine.stop(id).await,
        Err(DecisionError::NotFound)
    ));
    assert!(matches!(
        s.engine.stop(s.invocation()).await,
        Err(DecisionError::NotFound)
    ));
    assert_eq!(s.entries().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_gets_the_result_even_if_the_entry_cant_be_written() {
    let tool = FakeTool::new("files.tidy", Risk::ReversibleWrite);
    let s = setup(std::slice::from_ref(&tool)).await;
    // Every activity insert fails from now on, like a full disk.
    s.store
        .write(|ctx| {
            ctx.conn().execute_batch(
                "CREATE TEMP TRIGGER no_entries BEFORE INSERT ON activity \
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let result = s
        .engine
        .invoke(s.invocation(), s.call("files.tidy"))
        .await
        .unwrap();
    // The tool ran: telling the agent it failed would invite a second run.
    assert!(matches!(result, CallResult::Succeeded(_)), "{result:?}");
    assert_eq!(tool.runs(), 1);
}

impl Setup {
    fn call_in(&self, tool: &str, mode: Mode) -> ToolCall {
        ToolCall {
            chat_mode: false,
            mode,
            ..self.call(tool)
        }
    }

    fn decided_by(&self, invocation: InvocationId) -> DecidedBy {
        let entry = self
            .entries()
            .into_iter()
            .find(|entry| entry.invocation == invocation)
            .expect("an entry");
        match entry.outcome {
            Outcome::Succeeded { decided_by } | Outcome::Failed { decided_by, .. } => decided_by,
            other => panic!("didn't run: {other:?}"),
        }
    }
}

/// Ask: a change asks; "Always allow in this project" then covers it.
#[tokio::test(flavor = "multi_thread")]
async fn ask_mode_asks_for_changes_and_a_grant_covers_them() {
    let read = FakeTool::new("notes.read", Risk::Read);
    let write = FakeTool::new("notes.tidy", Risk::ReversibleWrite);
    let s = setup(&[read.clone(), write.clone()]).await;
    let r = s
        .engine
        .invoke(s.invocation(), s.call_in("notes.read", Mode::Ask))
        .await
        .unwrap();
    assert!(matches!(r, CallResult::Succeeded(_)));

    let first = s.spawn(s.invocation(), s.call_in("notes.tidy", Mode::Ask));
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    first.await.unwrap().unwrap();

    let id = s.invocation();
    s.engine
        .invoke(id, s.call_in("notes.tidy", Mode::Ask))
        .await
        .unwrap();
    assert_eq!(s.decided_by(id), DecidedBy::Grant);
    // Auto runs it without a grant lookup.
    let id = s.invocation();
    s.engine
        .invoke(id, s.call_in("notes.tidy", Mode::Auto))
        .await
        .unwrap();
    assert_eq!(s.decided_by(id), DecidedBy::Policy);
    assert_eq!(write.runs(), 3);
}

/// Full access: critical calls run without a card and are still logged.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_runs_without_asking_and_logs_it() {
    let tool = FakeTool::new("deploy.run", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let id = s.invocation();
    let r = s
        .engine
        .invoke(id, s.call_in("deploy.run", Mode::FullAccess))
        .await
        .unwrap();
    assert!(matches!(r, CallResult::Succeeded(_)));
    assert_eq!(s.decided_by(id), DecidedBy::FullAccess);
    assert!(s.store.read(approvals::pending).unwrap().is_empty());
    assert!(s.notifier.posted().is_empty());
}

/// Proposals and other hard rules ask in every mode, and a grant doesn't
/// cover them.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_always_asks_asks_even_in_full_access() {
    let mut definition = FakeTool::new("settings.propose", Risk::ReversibleWrite)
        .definition()
        .clone();
    definition.always_asks = true;
    let tool = FakeTool::with_definition(definition);
    let s = setup(std::slice::from_ref(&tool)).await;
    for _ in 0..2 {
        let call = s.spawn(
            s.invocation(),
            s.call_in("settings.propose", Mode::FullAccess),
        );
        let card = s.pending_card().await;
        // #563: nothing is offered or stored that would do nothing.
        assert!(card.once_only);
        assert!(matches!(
            s.engine.approve(card.id, ApprovalScope::Project).await,
            Err(DecisionError::OnceOnly)
        ));
        assert!(
            s.store
                .read(aitvaras_store::ops::active_grants)
                .unwrap()
                .is_empty()
        );
        s.engine
            .approve(card.id, ApprovalScope::Once)
            .await
            .unwrap();
        call.await.unwrap().unwrap();
    }
    assert_eq!(tool.runs(), 2);
}

/// A mark change re-derives the risk level; the grant for the tool stays,
/// because the definition hash covers only what the tool's author wrote.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_mark_keeps_the_grant() {
    let critical = FakeTool::new("tracker.close", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&critical)).await;
    let first = s.spawn(s.invocation(), s.call_in("tracker.close", Mode::Auto));
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    first.await.unwrap().unwrap();

    // The user marks it a plain change; in Ask it would ask, but the grant
    // from before still covers it.
    let mut definition = critical.definition().clone();
    definition.risk = Risk::ReversibleWrite;
    let changed = FakeTool::with_definition(definition);
    s.engine.register_tool(changed.clone());
    let id = s.invocation();
    s.engine
        .invoke(id, s.call_in("tracker.close", Mode::Ask))
        .await
        .unwrap();
    assert_eq!(s.decided_by(id), DecidedBy::Grant);
    assert_eq!(changed.runs(), 1);
}

/// A chat's reads get no entry each; they're counted per turn and tool.
#[tokio::test(flavor = "multi_thread")]
async fn a_chats_reads_are_counted_not_logged() {
    let read = FakeTool::new("tracker__search", Risk::Read);
    let s = setup(std::slice::from_ref(&read)).await;
    let chat = aitvaras_model::ChatId::new(s.ids.as_ref() as &dyn IdSource);
    for _ in 0..3 {
        let mut call = s.call_in("tracker__search", Mode::Auto);
        call.provenance.chat = Some(chat);
        call.provenance.input = Some("turn-1".into());
        s.engine.invoke(s.invocation(), call).await.unwrap();
    }
    // The user's own reads (no chat) aren't counted.
    s.engine
        .invoke(s.invocation(), s.call_in("tracker__search", Mode::Auto))
        .await
        .unwrap();
    assert!(s.entries().is_empty());
    let rows = s
        .store
        .read(|c| aitvaras_store::mcp::reads(c, chat))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].tool.as_str(), rows[0].count),
        ("tracker__search", 3)
    );
    assert_eq!(read.runs(), 4);
}

/// A tool whose every call has every warning (D30).
#[derive(Debug)]
struct Alarming(Arc<FakeTool>);

#[async_trait::async_trait]
impl Tool for Alarming {
    fn definition(&self) -> &aitvaras_model::ToolDefinition {
        self.0.definition()
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        self.0.describe(input)
    }

    fn warnings(&self, _input: &serde_json::Value) -> Vec<CommandWarning> {
        CommandWarning::KINDS.to_vec()
    }

    async fn run(
        &self,
        input: serde_json::Value,
    ) -> Result<aitvaras_model::ToolOutput, aitvaras_model::ToolError> {
        self.0.run(input).await
    }
}

/// Warnings inform and never decide: in every mode, at every risk level, a
/// call with all of them asks or runs exactly as one with none.
#[tokio::test(flavor = "multi_thread")]
async fn warnings_never_change_the_decision() {
    for mode in [Mode::Ask, Mode::Auto, Mode::FullAccess] {
        for risk in [Risk::Read, Risk::ReversibleWrite, Risk::Confirmable] {
            let mut asked = Vec::new();
            for alarming in [false, true] {
                let s = setup(&[]).await;
                let tool = FakeTool::new("shell", risk);
                let tool: Arc<dyn Tool> = if alarming {
                    Arc::new(Alarming(tool))
                } else {
                    tool
                };
                let call = ToolCall {
                    chat_mode: false,
                    mode,
                    ..s.call("shell")
                };
                let id = s.invocation();
                let engine = s.engine.clone();
                let mut running =
                    tokio::spawn(async move { engine.invoke_tool(id, tool, call).await });
                let card = tokio::select! {
                    card = s.pending_card() => Some(card),
                    done = &mut running => {
                        assert!(matches!(done.unwrap().unwrap(), CallResult::Succeeded(_)));
                        None
                    }
                };
                asked.push(card.is_some());
                if let Some(card) = card {
                    let expected = if alarming {
                        &CommandWarning::KINDS[..]
                    } else {
                        &[]
                    };
                    assert_eq!(card.warnings, expected);
                    s.engine.deny(card.id, None).await.unwrap();
                    running.await.unwrap().unwrap();
                }
                if alarming && risk != Risk::Read {
                    // Logged however it ended.
                    let entries = s.entries();
                    assert_eq!(entries.len(), 1);
                    assert_eq!(entries[0].warnings.len(), CommandWarning::KINDS.len());
                    assert!(entries[0].warnings.contains(&"Deletes files".to_owned()));
                }
            }
            assert_eq!(asked[0], asked[1], "{mode:?} {risk:?}");
        }
    }
}

// MARK: The Auto reviewer (D33)

/// A reviewer that answers `verdict`, or waits until stopped when it has
/// none, and counts how often it was asked.
struct FakeReview {
    verdict: Option<aitvaras_policy::ReviewVerdict>,
    asked: std::sync::atomic::AtomicUsize,
    started: tokio::sync::Notify,
}

impl FakeReview {
    fn new(verdict: Option<aitvaras_policy::ReviewVerdict>) -> Arc<Self> {
        Arc::new(FakeReview {
            verdict,
            asked: Default::default(),
            started: tokio::sync::Notify::new(),
        })
    }

    fn allow() -> Arc<Self> {
        Self::new(Some(aitvaras_policy::ReviewVerdict::Allow))
    }

    fn block(reason: &str) -> Arc<Self> {
        Self::new(Some(aitvaras_policy::ReviewVerdict::Block {
            reason: reason.into(),
        }))
    }

    fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl aitvaras_policy::CallReview for FakeReview {
    async fn review(&self) -> aitvaras_policy::ReviewVerdict {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.started.notify_one();
        match &self.verdict {
            Some(verdict) => verdict.clone(),
            None => std::future::pending().await,
        }
    }
}

impl Setup {
    fn reviewed(
        &self,
        id: InvocationId,
        tool: &Arc<FakeTool>,
        mode: Mode,
        review: &Arc<FakeReview>,
    ) -> tokio::task::JoinHandle<Result<CallResult, PolicyError>> {
        let engine = self.engine.clone();
        let mut call = self.call("unused");
        call.mode = mode;
        let tool: Arc<dyn Tool> = tool.clone();
        let review: Arc<dyn aitvaras_policy::CallReview> = review.clone();
        tokio::spawn(async move { engine.invoke_reviewed(id, tool, call, review).await })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_the_reviewer_allows_runs_without_a_card() {
    let tool = FakeTool::new("files.tidy", Risk::ReversibleWrite);
    let s = setup(&[]).await;
    let review = FakeReview::allow();
    let r = s
        .reviewed(s.invocation(), &tool, Mode::Auto, &review)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(r, CallResult::Succeeded(_)));
    assert_eq!((tool.runs(), review.asked()), (1, 1));
    assert_eq!(
        s.entries().last().unwrap().outcome,
        Outcome::Succeeded {
            decided_by: DecidedBy::Reviewer
        }
    );
    assert!(s.store.read(approvals::pending).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_block_is_a_card_with_its_reason_and_never_a_grant() {
    let tool = FakeTool::new("files.tidy", Risk::ReversibleWrite);
    let s = setup(&[]).await;
    let review = FakeReview::block("The user asked for a summary, not a deletion.");
    let call = s.reviewed(s.invocation(), &tool, Mode::Auto, &review);
    let card = s.pending_card().await;
    assert_eq!(
        card.blocked.as_deref(),
        Some("The user asked for a summary, not a deletion.")
    );
    assert_eq!(tool.runs(), 0, "nothing runs before the user answers");
    assert!(
        matches!(
            s.engine.approve(card.id, ApprovalScope::Project).await,
            Err(DecisionError::NoGrantForBlock)
        ),
        "a verdict never creates a grant"
    );
    assert!(
        s.store.read(approvals::pending).unwrap()[0]
            .state
            .is_pending()
    );
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    assert!(matches!(
        call.await.unwrap().unwrap(),
        CallResult::Succeeded(_)
    ));
    assert_eq!(
        s.entries().last().unwrap().outcome,
        Outcome::Succeeded {
            decided_by: DecidedBy::User {
                scope: ApprovalScope::Once
            }
        }
    );
    // The next block asks again: allowing once granted nothing.
    let again = s.reviewed(s.invocation(), &tool, Mode::Auto, &review);
    let second = s
        .wait_until(|s| {
            s.store
                .read(approvals::pending)
                .unwrap()
                .into_iter()
                .find(|c| c.id != card.id)
        })
        .await;
    s.engine.deny(second.id, None).await.unwrap();
    assert!(matches!(
        again.await.unwrap().unwrap(),
        CallResult::Denied { .. }
    ));
    assert_eq!(tool.runs(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_doesnt_cover_a_block() {
    let tool = FakeTool::new("files.tidy", Risk::ReversibleWrite);
    let s = setup(&[]).await;
    // "Always allow in this project", given in Ask.
    let review = FakeReview::block("Not asked for.");
    let first = s.reviewed(s.invocation(), &tool, Mode::Ask, &review);
    let card = s.pending_card().await;
    assert_eq!(card.blocked, None, "Ask doesn't review");
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    first.await.unwrap().unwrap();
    // Ask with the grant: runs.
    s.reviewed(s.invocation(), &tool, Mode::Ask, &review)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(review.asked(), 0);
    // Auto: the reviewer still judges, and its block still asks.
    let blocked = s.reviewed(s.invocation(), &tool, Mode::Auto, &review);
    let card = s.pending_card().await;
    assert_eq!(card.blocked.as_deref(), Some("Not asked for."));
    s.engine.deny(card.id, None).await.unwrap();
    blocked.await.unwrap().unwrap();
    assert_eq!((tool.runs(), review.asked()), (2, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reviewer_judges_only_changes_in_auto() {
    let s = setup(&[]).await;
    let review = FakeReview::block("Would block.");
    // Runs without asking it.
    for (risk, mode) in [
        (Risk::Read, Mode::Auto),
        (Risk::Read, Mode::Ask),
        (Risk::ReversibleWrite, Mode::FullAccess),
        (Risk::Confirmable, Mode::FullAccess),
    ] {
        let tool = FakeTool::new("t", risk);
        let r = s
            .reviewed(s.invocation(), &tool, mode, &review)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(r, CallResult::Succeeded(_)), "{risk} {mode}");
    }
    // Asks without asking it: no reason on the card.
    for (risk, mode) in [
        (Risk::ReversibleWrite, Mode::Ask),
        (Risk::Confirmable, Mode::Ask),
        (Risk::Confirmable, Mode::Auto),
    ] {
        let tool = FakeTool::new("t", risk);
        let call = s.reviewed(s.invocation(), &tool, mode, &review);
        let card = s.pending_card().await;
        assert_eq!(card.blocked, None, "{risk} {mode}");
        s.engine.deny(card.id, None).await.unwrap();
        call.await.unwrap().unwrap();
    }
    assert_eq!(review.asked(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_while_the_reviewer_judges_ends_the_call() {
    let tool = FakeTool::new("files.tidy", Risk::ReversibleWrite);
    let s = setup(&[]).await;
    let review = FakeReview::new(None);
    let id = s.invocation();
    let started = review.started.notified();
    let call = s.reviewed(id, &tool, Mode::Auto, &review);
    started.await;
    assert!(
        s.engine.is_stoppable(id),
        "a call under review can be stopped"
    );
    s.engine.stop(id).await.unwrap();
    assert_eq!(call.await.unwrap().unwrap(), CallResult::Cancelled);
    assert_eq!(tool.runs(), 0);
    let entries = s
        .wait_until(|s| Some(s.entries()).filter(|e| !e.is_empty()))
        .await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].outcome, Outcome::Cancelled);
    assert!(s.store.read(approvals::pending).unwrap().is_empty());
}

/// A tool that always asks, except where grants for other definitions cover
/// it together.
#[derive(Debug)]
struct Covered {
    definition: ToolDefinition,
    by: Vec<ToolDefinition>,
}

#[async_trait::async_trait]
impl Tool for Covered {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &serde_json::Value) -> String {
        "Both parts".into()
    }

    fn covered_by(&self) -> Vec<ToolDefinition> {
        self.by.clone()
    }

    async fn run(&self, _input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput {
            summary: "ran".into(),
            detail: None,
        })
    }
}

#[tokio::test]
async fn a_call_is_covered_only_by_every_grant_it_names() {
    let s = setup(&[]).await;
    fn part(name: &str) -> ToolDefinition {
        FakeTool::new(name, Risk::Confirmable).definition().clone()
    }
    let both = ToolDefinition {
        always_asks: true,
        ..part("both")
    };
    let ask_as = async |project: Option<ProjectId>, definition: ToolDefinition| {
        let call = ToolCall {
            project,
            ..s.call(&definition.name)
        };
        let tool = Arc::new(Covered {
            definition,
            by: vec![part("a"), part("b")],
        });
        let engine = s.engine.clone();
        let id = s.invocation();
        let before = s.entries().len();
        let running = tokio::spawn(async move { engine.invoke_tool(id, tool, call).await });
        let ran = s
            .wait_until(|s| {
                if s.entries().len() > before {
                    return Some(true);
                }
                let waits = !s.store.read(approvals::pending).unwrap().is_empty();
                waits.then_some(false)
            })
            .await;
        if !ran {
            let card = s.pending_card().await;
            s.engine.deny(card.id, None).await.unwrap();
        }
        running.await.unwrap().unwrap();
        ran
    };
    let ask = async |project: Option<ProjectId>| ask_as(project, both.clone()).await;
    let grant = |name: &str, on: bool| {
        let part = part(name);
        let grant = Grant {
            project: s.project,
            tool: part.name.clone(),
            definition_hash: part.hash(),
        };
        s.store.write(move |ctx| ctx.set_grant(&grant, on))
    };
    assert!(!ask(Some(s.project)).await);
    grant("a", true).await.unwrap();
    assert!(!ask(Some(s.project)).await, "one of two");
    // Offered as one of its parts: that part's grant isn't enough.
    assert!(!ask_as(Some(s.project), part("a")).await, "as one of two");
    grant("b", true).await.unwrap();
    assert!(ask(Some(s.project)).await);
    assert!(matches!(
        s.entries().last().unwrap().outcome,
        Outcome::Succeeded {
            decided_by: DecidedBy::Grant
        }
    ));
    assert!(!ask(None).await, "no project, no grant");
    assert!(!ask(Some(ProjectId::GENERAL)).await, "another project");
    grant("a", false).await.unwrap();
    assert!(!ask(Some(s.project)).await, "removed");
}

/// Entries count on the sandbox: a turn left outside it asks, however
/// complete the list is, and so does a call made while Full access ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_covered_call_asks_once_full_access_ended_under_it() {
    let s = setup(&[]).await;
    let chat = a_chat();
    let part = FakeTool::new("part", Risk::Confirmable)
        .definition()
        .clone();
    let grant = Grant {
        project: s.project,
        tool: part.name.clone(),
        definition_hash: part.hash(),
    };
    s.store
        .write(move |ctx| ctx.set_grant(&grant, true))
        .await
        .unwrap();
    // Offered as its only part, or as a whole that always asks.
    let whole = ToolDefinition {
        always_asks: true,
        ..part.clone()
    };
    for definition in [part.clone(), whole] {
        let call = |mode: Mode| {
            let tool = Arc::new(Covered {
                definition: definition.clone(),
                by: vec![part.clone()],
            });
            let (engine, id) = (s.engine.clone(), s.invocation());
            let call = s.in_chat("part", chat, mode);
            tokio::spawn(async move { engine.invoke_tool(id, tool, call).await })
        };
        for (access, mode) in [
            (Some(FullAccess::LeftOutside), Mode::Ask),
            (Some(FullAccess::LeftOutside), Mode::Auto),
            (Some(FullAccess::Until(0)), Mode::FullAccess),
            (None, Mode::FullAccess),
        ] {
            s.engine.set_full_access(chat, access);
            let asks = call(mode);
            let card = s.pending_card().await;
            assert!(card.once_only, "{access:?} {mode:?}");
            s.engine.deny(card.id, None).await.unwrap();
            assert!(matches!(
                asks.await.unwrap().unwrap(),
                CallResult::Denied { .. }
            ));
        }
        // Inside again, the list counts.
        s.engine.set_full_access(chat, None);
        assert!(matches!(
            call(Mode::Ask).await.unwrap().unwrap(),
            CallResult::Succeeded(_)
        ));
    }
}

// MARK: Full access that changes while calls wait (D14)

impl Setup {
    fn in_chat(&self, tool: &str, chat: aitvaras_model::ChatId, mode: Mode) -> ToolCall {
        let mut call = self.call(tool);
        call.provenance.chat = Some(chat);
        call.chat_mode = true;
        call.mode = mode;
        call
    }
}

fn a_chat() -> aitvaras_model::ChatId {
    "00000000-0000-4000-8000-000000000007".parse().unwrap()
}

/// A call with a mode of its own (a worker order, a message to another
/// chat) and a tool that always asks keep their cards; only the chat's own
/// ordinary call runs.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_releases_only_the_chats_own_ordinary_calls() {
    let ordinary = FakeTool::new("files.write", Risk::Confirmable);
    let mut definition = aitvaras_model::Tool::definition(&*ordinary).clone();
    definition.name = "settings.propose".into();
    definition.always_asks = true;
    let proposal = FakeTool::with_definition(definition);
    let order = FakeTool::new("workers.start", Risk::Confirmable);
    let s = setup(&[ordinary.clone(), proposal.clone(), order.clone()]).await;
    let chat = a_chat();
    let mut own_mode = s.in_chat("workers.start", chat, Mode::Ask);
    own_mode.chat_mode = false;
    let run = s.spawn(s.invocation(), s.in_chat("files.write", chat, Mode::Ask));
    let kept = [
        s.spawn(
            s.invocation(),
            s.in_chat("settings.propose", chat, Mode::Ask),
        ),
        s.spawn(s.invocation(), own_mode),
    ];
    s.wait_until(|s| (s.store.read(approvals::pending).unwrap().len() == 3).then_some(()))
        .await;
    s.engine.set_full_access(chat, Some(FullAccess::Open));
    assert!(matches!(
        run.await.unwrap().unwrap(),
        CallResult::Succeeded(_)
    ));
    assert_eq!(s.store.read(approvals::pending).unwrap().len(), 2);
    assert_eq!((proposal.runs(), order.runs()), (0, 0));
    for call in kept {
        assert!(!call.is_finished());
        call.abort();
    }
}

/// A stop, a denial and the user's Full access reach a waiting call at
/// once: exactly one counts, the call runs only if it was Full access, and
/// one entry says so.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_racing_a_stop_or_a_denial_has_one_winner() {
    let tool = FakeTool::new("files.write", Risk::Confirmable);
    let s = setup(std::slice::from_ref(&tool)).await;
    let chat = a_chat();
    let mut runs = 0;
    for round in 0..60 {
        s.engine.set_full_access(chat, None);
        let id = s.invocation();
        let call = s.spawn(id, s.in_chat("files.write", chat, Mode::Ask));
        let card = s.pending_card().await;
        let engine = s.engine.clone();
        let full = async move { engine.set_full_access(chat, Some(FullAccess::Open)) };
        let refused = async {
            if round % 2 == 0 {
                s.engine.stop(id).await.is_ok()
            } else {
                s.engine.deny(card.id, None).await.is_ok()
            }
        };
        let refused = if round % 4 < 2 {
            tokio::join!(tokio::spawn(full), refused).1
        } else {
            tokio::join!(refused, tokio::spawn(full)).0
        };
        let result = call.await.unwrap().unwrap();
        if refused {
            assert!(
                matches!(result, CallResult::Cancelled | CallResult::Denied { .. }),
                "round {round}: {result:?}"
            );
        } else {
            runs += 1;
            assert!(matches!(result, CallResult::Succeeded(_)), "round {round}");
        }
        assert_eq!(tool.runs(), runs, "round {round}");
        s.wait_until(|s| (s.entries().len() == round + 1).then_some(()))
            .await;
        assert!(s.store.read(approvals::pending).unwrap().is_empty());
    }
}

/// A change prepared while Full access was on that arrives after it ended
/// asks, and the project's grant doesn't cover it. A read runs, unless the
/// turn may still be outside the sandbox.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_full_access_call_asks() {
    let tool = FakeTool::new("files.write", Risk::ReversibleWrite);
    let read = FakeTool::new("files.read", Risk::Read);
    let s = setup(&[tool.clone(), read.clone()]).await;
    let chat = a_chat();
    // The grant exists.
    let first = s.spawn(s.invocation(), s.in_chat("files.write", chat, Mode::Ask));
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    first.await.unwrap().unwrap();
    for access in [
        None,
        Some(FullAccess::Until(0)),
        Some(FullAccess::LeftOutside),
    ] {
        s.engine.set_full_access(chat, access);
        let late = |name| s.spawn(s.invocation(), s.in_chat(name, chat, Mode::FullAccess));
        let change = late("files.write");
        let card = s.pending_card().await;
        s.engine.deny(card.id, None).await.unwrap();
        assert!(matches!(
            change.await.unwrap().unwrap(),
            CallResult::Denied { .. }
        ));
        let reads = late("files.read");
        if access.is_some() {
            let card = s.pending_card().await;
            assert!(card.once_only);
            assert!(matches!(
                s.engine.approve(card.id, ApprovalScope::Project).await,
                Err(DecisionError::OnceOnly)
            ));
            s.engine
                .approve(card.id, ApprovalScope::Once)
                .await
                .unwrap();
        }
        reads.await.unwrap().unwrap();
    }
    assert_eq!((tool.runs(), read.runs()), (1, 3));
}

/// Asks to message another chat, as the real conversation tool does.
#[derive(Debug)]
struct Message(aitvaras_model::ToolDefinition);

#[async_trait::async_trait]
impl aitvaras_model::Tool for Message {
    fn definition(&self) -> &aitvaras_model::ToolDefinition {
        &self.0
    }

    fn describe(&self, _: &serde_json::Value) -> String {
        "Message Other".into()
    }

    async fn conversation_pair(
        &self,
        input: &serde_json::Value,
    ) -> Result<Option<(Grant, String)>, aitvaras_model::ToolError> {
        let grant = serde_json::from_value(input["grant"].clone()).unwrap();
        Ok(Some((grant, "Message Other".into())))
    }

    fn remembers(&self) -> bool {
        true
    }

    async fn run(
        &self,
        _: serde_json::Value,
    ) -> Result<aitvaras_model::ToolOutput, aitvaras_model::ToolError> {
        Ok(aitvaras_model::ToolOutput {
            summary: "sent".into(),
            detail: None,
        })
    }
}

/// A message to another chat from a turn left outside the sandbox: it asks,
/// also between connected chats. The user can connect the two there, as a
/// message needs it, but not allow all chats of the project.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_left_outside_asks_about_every_message() {
    let s = setup(&[]).await;
    let chat = a_chat();
    let definition = aitvaras_model::conversation::definition();
    let grant = Grant {
        project: s.project,
        tool: "pair.test".into(),
        definition_hash: definition.hash(),
    };
    let message = || {
        let mut call = s.in_chat(&definition.name, chat, Mode::Ask);
        call.input = json!({ "grant": grant });
        let (engine, id) = (s.engine.clone(), s.invocation());
        let tool = Arc::new(Message(definition.clone()));
        tokio::spawn(async move { engine.invoke_tool(id, tool, call).await })
    };
    let connected = || s.store.read(|conn| has_grant(conn, &grant)).unwrap();

    s.engine
        .set_full_access(chat, Some(FullAccess::LeftOutside));
    let sent = message();
    let card = s.pending_card().await;
    assert!(matches!(
        s.engine.approve(card.id, ApprovalScope::Project).await,
        Err(DecisionError::OnceOnly)
    ));
    assert!(!connected());
    s.engine
        .approve(card.id, ApprovalScope::Pair)
        .await
        .unwrap();
    assert!(matches!(
        sent.await.unwrap().unwrap(),
        CallResult::Succeeded(_)
    ));
    assert!(connected());

    // Inside again it no longer asks.
    s.engine.set_full_access(chat, None);
    message().await.unwrap().unwrap();

    s.engine
        .set_full_access(chat, Some(FullAccess::LeftOutside));
    let asks = message();
    let card = s.pending_card().await;
    s.engine.deny(card.id, None).await.unwrap();
    assert!(matches!(
        asks.await.unwrap().unwrap(),
        CallResult::Denied { .. }
    ));
}

/// A mistake in Aitvaras (#576): panics in one step, with a text that must
/// not show up anywhere.
#[derive(Debug)]
struct Broken {
    inner: Arc<FakeTool>,
    describe: bool,
}

const QUOTED: &str = "quoted chat text";

#[async_trait::async_trait]
impl Tool for Broken {
    fn definition(&self) -> &aitvaras_model::ToolDefinition {
        self.inner.definition()
    }
    fn describe(&self, input: &serde_json::Value) -> String {
        assert!(!self.describe, "{QUOTED}");
        self.inner.describe(input)
    }
    async fn run(
        &self,
        _: serde_json::Value,
    ) -> Result<aitvaras_model::ToolOutput, aitvaras_model::ToolError> {
        panic!("{QUOTED}")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_panics_fails_its_call_with_one_entry_and_nothing_quoted() {
    let s = setup(&[]).await;
    s.engine.register_tool(Arc::new(Broken {
        inner: FakeTool::new("files.tidy", Risk::ReversibleWrite),
        describe: false,
    }));
    let result = s
        .engine
        .invoke(s.invocation(), s.call("files.tidy"))
        .await
        .unwrap();
    let CallResult::Failed(message) = result else {
        panic!("{result:?}");
    };
    assert!(!message.contains(QUOTED), "{message}");
    let entries = s.entries();
    assert_eq!(entries.len(), 1);
    assert!(matches!(entries[0].outcome, Outcome::Failed { .. }));
    assert!(!format!("{entries:?}").contains(QUOTED));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_before_the_decision_runs_nothing_and_asks_nobody() {
    let inner = FakeTool::new("files.delete", Risk::Confirmable);
    let s = setup(&[]).await;
    s.engine.register_tool(Arc::new(Broken {
        inner,
        describe: true,
    }));
    let result = s
        .engine
        .invoke(s.invocation(), s.call("files.delete"))
        .await;
    assert!(
        matches!(&result, Err(PolicyError::ToolFailed(m)) if !m.contains(QUOTED)),
        "{result:?}"
    );
    assert!(s.store.read(approvals::pending).unwrap().is_empty());
}

/// Its panic comes right after the card was stored.
#[derive(Debug)]
struct BrokenNotifier;
impl aitvaras_model::Notifier for BrokenNotifier {
    fn notify(&self, _: aitvaras_model::Notification) {
        panic!("{QUOTED}")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_with_an_open_card_cancels_it_and_a_late_yes_runs_nothing() {
    let tool = FakeTool::new("files.delete", Risk::Confirmable);
    let s = setup(&[]).await;
    let mut registry = ToolRegistry::new();
    registry.register(tool.clone());
    let engine = Engine::new(s.store.clone(), registry, Arc::new(BrokenNotifier));
    let id = s.invocation();
    let result = engine.invoke(id, s.call("files.delete")).await;
    assert!(matches!(result, Err(PolicyError::ToolFailed(_))));
    let entry = s.wait_until(|s| s.entries().pop()).await;
    assert_eq!(entry.outcome, Outcome::Cancelled);
    let card = s
        .store
        .read(|c| approvals::by_invocation(c, id))
        .unwrap()
        .unwrap();
    assert_eq!(card.state, CardState::Cancelled);
    let late = engine.approve(card.id, ApprovalScope::Once).await;
    assert!(matches!(late, Err(DecisionError::AlreadyDecided(_))));
    assert_eq!(tool.runs(), 0);
}

/// Attack: the parent's Full access runs out while its device is away. The
/// subchat's calls count as made in what comes after it, from that moment.
#[tokio::test(flavor = "multi_thread")]
async fn a_subchats_calls_keep_to_the_end_of_its_parents_full_access() {
    for (after, made_in) in [
        (Mode::Ask, Mode::FullAccess),
        (Mode::Ask, Mode::Auto),
        (Mode::Auto, Mode::FullAccess),
    ] {
        // Auto alone lets a reversible write through.
        let risk = match after {
            Mode::Auto => Risk::Confirmable,
            _ => Risk::ReversibleWrite,
        };
        let tool = FakeTool::new("files.write", risk);
        let s = setup(std::slice::from_ref(&tool)).await;
        let chat = a_chat();
        let access = (made_in == Mode::FullAccess).then_some(FullAccess::Open);
        s.engine.set_full_access(chat, access);
        let end = s.store.now_ms() + 60_000;
        s.engine.set_limit(chat, Some((end, after)));
        if made_in == Mode::FullAccess {
            let before = s.spawn(s.invocation(), s.in_chat("files.write", chat, made_in));
            before.await.unwrap().unwrap();
            assert_eq!(tool.runs(), 1);
        }
        let runs = tool.runs();
        s.clock.advance_ms(60_000);
        let late = s.spawn(s.invocation(), s.in_chat("files.write", chat, made_in));
        let card = s.pending_card().await;
        assert_eq!(tool.runs(), runs, "{after:?} {made_in:?}");
        s.engine.deny(card.id, None).await.unwrap();
        assert!(matches!(
            late.await.unwrap().unwrap(),
            CallResult::Denied { .. }
        ));
    }
}

/// Run on a suggested command (D39): the click is the yes, and the entry
/// says whose it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_click_runs_one_critical_call_and_is_logged_as_the_users() {
    let run = FakeTool::new("terminal.run", Risk::Confirmable);
    let s = setup(&[]).await;
    let id = s.invocation();
    let r = s
        .engine
        .invoke_clicked(id, run.clone(), s.call("terminal.run"))
        .await
        .unwrap();
    assert!(matches!(r, CallResult::Succeeded(_)));
    assert_eq!(run.runs(), 1);
    let entries = s.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].outcome,
        Outcome::Succeeded {
            decided_by: DecidedBy::User {
                scope: ApprovalScope::Once
            }
        }
    );
    // The same click again, also after a restart.
    let again = Engine::new(s.store.clone(), ToolRegistry::new(), s.notifier.clone());
    for engine in [&s.engine, &again] {
        let r = engine
            .invoke_clicked(id, run.clone(), s.call("terminal.run"))
            .await
            .unwrap();
        assert!(matches!(r, CallResult::Denied { .. }));
    }
    assert_eq!(run.runs(), 1);
    assert_eq!(s.entries().len(), 1);
    // No permission for the next one, and no tool anyone can call.
    let r = s
        .engine
        .invoke(s.invocation(), s.call("terminal.run"))
        .await;
    assert!(matches!(r, Err(PolicyError::UnknownTool(_))));
}

/// The user's answer in a dialog that asked the tool's question (D46): no card,
/// one entry as the user's, and only for that one call.
#[tokio::test(flavor = "multi_thread")]
async fn a_dialogs_answer_stands_for_the_card_of_one_call() {
    let mut definition = FakeTool::new("chat.delete", Risk::Confirmable)
        .definition()
        .clone();
    definition.always_asks = true;
    let tool = FakeTool::with_definition(definition);
    let s = setup(std::slice::from_ref(&tool)).await;
    let id = s.invocation();
    let done = s
        .engine
        .invoke_confirmed(id, s.call("chat.delete"))
        .await
        .unwrap();
    assert!(matches!(done, CallResult::Succeeded(_)));
    let user = DecidedBy::User {
        scope: ApprovalScope::Once,
    };
    let entries = s.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].outcome, Outcome::Succeeded { decided_by: user });
    let cards = s.store.read(approvals::pending).unwrap();
    assert!(cards.is_empty(), "nobody is asked twice");
    let again = s.engine.invoke_confirmed(id, s.call("chat.delete")).await;
    assert!(matches!(again.unwrap(), CallResult::Denied { .. }));

    // Attack: an agent's call, or one nobody clicked, never gets there.
    for change in NOT_THE_USER {
        let mut call = s.call("chat.delete");
        change(&mut call);
        let r = s.engine.invoke_confirmed(s.invocation(), call).await;
        assert!(matches!(r.unwrap(), CallResult::Denied { .. }));
    }
    assert_eq!(tool.runs(), 1);
    // The agent's own call waits on its card, in every mode, also after the
    // user confirmed one.
    for mode in [Mode::Ask, Mode::Auto] {
        let mut call = s.call("chat.delete");
        call.provenance.trigger = Trigger::Agent;
        call.provenance.agent = Some("claude".into());
        call.chat_mode = true;
        call.mode = mode;
        let asked = s.spawn(s.invocation(), call);
        let card = s.pending_card().await;
        assert_eq!(tool.runs(), 1);
        s.engine.deny(card.id, None).await.unwrap();
        let answer = asked.await.unwrap().unwrap();
        assert!(matches!(answer, CallResult::Denied { .. }));
    }
}

const NOT_THE_USER: [fn(&mut ToolCall); 6] = [
    |call| call.provenance.trigger = Trigger::Agent,
    |call| call.provenance.trigger = Trigger::Schedule,
    |call| call.provenance.trigger = Trigger::Event,
    |call| call.provenance.agent = Some("claude".into()),
    |call| call.chat_mode = true,
    |call| {
        call.mode = Mode::FullAccess;
        call.chat_mode = true;
    },
];

#[tokio::test(flavor = "multi_thread")]
async fn no_agent_can_click() {
    let run = FakeTool::new("terminal.run", Risk::Confirmable);
    let s = setup(&[]).await;
    for change in NOT_THE_USER {
        let mut call = s.call("terminal.run");
        change(&mut call);
        let r = s
            .engine
            .invoke_clicked(s.invocation(), run.clone(), call)
            .await
            .unwrap();
        assert!(matches!(r, CallResult::Denied { .. }));
    }
    assert_eq!(run.runs(), 0);
    // What always asks is decided on its card, never by a click.
    let mut definition = run.definition().clone();
    definition.always_asks = true;
    let asks = FakeTool::with_definition(definition);
    let r = s
        .engine
        .invoke_clicked(s.invocation(), asks.clone(), s.call("terminal.run"))
        .await
        .unwrap();
    assert!(matches!(r, CallResult::Denied { .. }));
    assert_eq!(asks.runs(), 0);
}
