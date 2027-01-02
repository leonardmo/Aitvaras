//! A scripted agent: the test emits its events, and it records what it was
//! sent and answered. For chat tests that need a turn in a state no
//! recording has (a crash at a chosen moment, a request that stays open).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use aitvaras_agents::{
    Agent, AgentError, AgentEvent, AgentKind, Answer, CapabilityTable, CatchUp, InputId,
    PermissionPolicy, RequestId, RequestKind, SessionStart, TurnInput, TurnOutcome,
};
use async_trait::async_trait;
use tokio::sync::mpsc;

#[derive(Debug)]
pub struct FakeAgent {
    tx: mpsc::UnboundedSender<AgentEvent>,
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<AgentEvent>>,
    pub answers: Mutex<Vec<(String, Answer)>>,
    pub sent: Mutex<Vec<String>>,
    /// The ID each message sent came under.
    inputs: Mutex<Vec<InputId>>,
    /// The catch-up that went with each message sent.
    pub catch_ups: Mutex<Vec<Option<String>>>,
    /// The attachments that went with each message sent.
    pub attachments: Mutex<Vec<Vec<aitvaras_agents::Attachment>>>,
    /// Whether each message sent was literal (`TurnInput::literal`).
    pub literal: Mutex<Vec<bool>>,
    ended: AtomicBool,
    pub interrupted: AtomicBool,
    /// Stop doesn't reach the CLI.
    pub refuses_interrupt: AtomicBool,
    /// `shutdown` was called (the process would have ended).
    pub shut_down: AtomicBool,
    /// How long `shutdown` takes (ms), for what must not happen meanwhile.
    pub shutdown_ms: std::sync::atomic::AtomicU64,
    /// The provider never acknowledges a message (#282: a catch-up then
    /// counts as not delivered).
    pub no_ack: AtomicBool,
    /// An interrupt arrives too late: the turn completes anyway, so
    /// `interrupt` ends nothing (the test ends the turn).
    pub late_interrupt: AtomicBool,
    /// `interrupt` returns only once the test takes this back.
    pub holds_interrupt: AtomicBool,
    /// `interrupt` never returns while the process lives.
    pub hangs_interrupt: AtomicBool,
    /// It takes messages during a turn, and which it was given.
    pub steers: AtomicBool,
    pub steered: Mutex<Vec<(InputId, String)>>,
    /// How often it was given a message it can't take during the turn.
    pub refused_steers: AtomicUsize,
    /// It gives back a message it hasn't read.
    pub gives_back: AtomicBool,
    /// Every message it was ever given during a turn.
    seen: Mutex<HashSet<InputId>>,
    /// When the CLI last said something no event carries.
    pub sign: Mutex<Option<tokio::time::Instant>>,
    /// When its provider last answered.
    answered: Mutex<Option<tokio::time::Instant>>,
    /// A command of its goes on without its call.
    pub background: AtomicBool,
    /// `send` fails, and only a moment after the process ended.
    pub hangs_send: AtomicBool,
    /// It takes no answer to its requests.
    pub refuses_answers: AtomicBool,
    /// The next call of this method panics, once: `send`, `next_event`
    /// (with the next event) or `answer`.
    pub panics_in: Mutex<Option<&'static str>>,
}

/// What the panic of [`FakeAgent::panics_in`] says. It stands for the text
/// a real one may quote, so it must never show up anywhere.
pub const PANIC_TEXT: &str = "quoted chat text";

impl FakeAgent {
    pub fn new() -> Arc<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        Arc::new(FakeAgent {
            tx,
            rx: tokio::sync::Mutex::new(rx),
            answers: Mutex::new(Vec::new()),
            sent: Mutex::new(Vec::new()),
            inputs: Mutex::new(Vec::new()),
            catch_ups: Mutex::new(Vec::new()),
            attachments: Mutex::new(Vec::new()),
            literal: Mutex::new(Vec::new()),
            ended: AtomicBool::new(false),
            interrupted: AtomicBool::new(false),
            refuses_interrupt: AtomicBool::new(false),
            shut_down: AtomicBool::new(false),
            shutdown_ms: std::sync::atomic::AtomicU64::new(0),
            no_ack: AtomicBool::new(false),
            late_interrupt: AtomicBool::new(false),
            holds_interrupt: AtomicBool::new(false),
            hangs_interrupt: AtomicBool::new(false),
            steers: AtomicBool::new(false),
            steered: Mutex::new(Vec::new()),
            refused_steers: AtomicUsize::new(0),
            gives_back: AtomicBool::new(false),
            seen: Mutex::default(),
            sign: Mutex::new(None),
            answered: Mutex::new(None),
            background: AtomicBool::new(false),
            hangs_send: AtomicBool::new(false),
            refuses_answers: AtomicBool::new(false),
            panics_in: Mutex::new(None),
        })
    }

    fn may_panic(&self, method: &'static str) {
        let panics = self
            .panics_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take_if(|chosen| *chosen == method);
        assert!(panics.is_none(), "{PANIC_TEXT}");
    }

    /// Queues an event, as if the CLI sent it.
    pub fn emit(&self, event: AgentEvent) {
        if matches!(
            event,
            AgentEvent::TextDelta { .. }
                | AgentEvent::ThinkingDelta { .. }
                | AgentEvent::Message { .. }
                | AgentEvent::ToolStarted { .. }
        ) {
            *self.answered.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(tokio::time::Instant::now());
        }
        // The receiver lives as long as the agent.
        let _ = self.tx.send(event);
    }

    /// The messages it was given during the turn and hasn't read.
    pub fn steered(&self) -> Vec<(InputId, String)> {
        self.steered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Reads the first message it was given during the turn.
    pub fn read_steered(&self) {
        let (input, _) = self
            .steered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(0);
        self.emit(AgentEvent::InputAccepted { input });
    }

    /// Ends the turn without having read what it was given: like Claude Code,
    /// it goes on with that by itself.
    pub fn end_turn_carrying(&self) {
        let inputs = self.steered().into_iter().map(|(input, _)| input).collect();
        self.emit(AgentEvent::InputsCarried { inputs });
        self.end_turn();
    }

    pub fn end_turn(&self) {
        self.emit(turn_ended(TurnOutcome::Completed));
    }

    /// An approval request for `tool`, with its call `call-<id>`.
    pub fn request(&self, id: &str, tool: &str) {
        self.emit(AgentEvent::Request {
            id: RequestId(id.into()),
            call: Some(format!("call-{id}")),
            kind: RequestKind::Approval {
                tool: tool.into(),
                input: serde_json::json!({ "command": "make test" }),
            },
        });
    }

    pub fn answers(&self) -> Vec<(String, Answer)> {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn catch_ups(&self) -> Vec<Option<String>> {
        self.catch_ups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn inputs(&self) -> Vec<InputId> {
        self.inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn sent(&self) -> Vec<String> {
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

pub fn turn_ended(outcome: TurnOutcome) -> AgentEvent {
    AgentEvent::TurnEnded {
        inputs: vec![],
        outcome,
        without_answer: false,
        fork_point: None,
    }
}

#[async_trait]
impl Agent for FakeAgent {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn capabilities(&self) -> &'static CapabilityTable {
        &aitvaras_agents::claude::CAPABILITIES
    }

    async fn start(&self, _start: SessionStart) -> Result<(), AgentError> {
        Ok(())
    }

    async fn send(&self, input: TurnInput) -> Result<CatchUp, AgentError> {
        if self.hangs_send.load(Ordering::SeqCst) {
            while !self.shut_down.load(Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            self.may_panic("send");
            return Err(AgentError::InvalidState("exited"));
        }
        self.may_panic("send");
        // Held until the acknowledgement is queued: a test that sees the
        // message can end the turn, and that must come after it.
        let mut sent_texts = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
        self.inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(input.id);
        sent_texts.push(input.text);
        self.literal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(input.literal);
        self.attachments
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(input.attachments);
        let sent = input.catch_up.is_some();
        // What went before the message: the fact line, then the catch-up.
        let before = match (input.facts, input.catch_up) {
            (None, None) => None,
            (Some(one), None) | (None, Some(one)) => Some(one),
            (Some(facts), Some(note)) => Some(format!("{facts}\n\n{note}")),
        };
        self.catch_ups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(before);
        if !self.no_ack.load(Ordering::SeqCst) {
            let _ = self.tx.send(AgentEvent::InputAccepted { input: input.id });
        }
        Ok(if sent { CatchUp::Sent } else { CatchUp::None })
    }

    async fn steer(&self, input: TurnInput) -> Result<(), AgentError> {
        if !self.steers.load(Ordering::SeqCst) {
            self.refused_steers.fetch_add(1, Ordering::SeqCst);
            return Err(AgentError::Unsupported(aitvaras_agents::Feature::Steering));
        }
        // Like Claude Code: one it has seen is confirmed, and goes nowhere.
        let seen = !self
            .seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(input.id);
        if seen {
            self.emit(AgentEvent::InputAccepted { input: input.id });
            return Ok(());
        }
        self.steered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((input.id, input.text));
        Ok(())
    }

    async fn take_back(&self, input: InputId) -> bool {
        let gives = self.gives_back.load(Ordering::SeqCst);
        if gives {
            self.steered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|(id, _)| *id != input);
        }
        gives
    }

    async fn next_event(&self) -> Option<AgentEvent> {
        if self.ended.load(Ordering::SeqCst) {
            return None;
        }
        let event = self.rx.lock().await.recv().await?;
        self.may_panic("next_event");
        if matches!(event, AgentEvent::Exited { .. }) {
            self.ended.store(true, Ordering::SeqCst);
        }
        Some(event)
    }

    fn last_sign(&self) -> Option<tokio::time::Instant> {
        *self.sign.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn last_answer(&self) -> Option<tokio::time::Instant> {
        *self.answered.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn works_in_background(&self) -> bool {
        self.background.load(Ordering::SeqCst)
    }

    async fn answer(&self, request: &RequestId, answer: Answer) -> Result<(), AgentError> {
        if self.ended.load(Ordering::SeqCst) {
            return Err(AgentError::InvalidState("exited"));
        }
        self.may_panic("answer");
        if self.refuses_answers.load(Ordering::SeqCst) {
            return Err(AgentError::InvalidState("busy"));
        }
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((request.0.clone(), answer));
        let _ = self.tx.send(AgentEvent::RequestResolved {
            id: request.clone(),
        });
        Ok(())
    }

    async fn interrupt(&self) -> Result<(), AgentError> {
        self.interrupted.store(true, Ordering::SeqCst);
        while self.holds_interrupt.load(Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        if self.hangs_interrupt.load(Ordering::SeqCst) {
            while !self.shut_down.load(Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            return Err(AgentError::InvalidState("exited"));
        }
        if self.refuses_interrupt.load(Ordering::SeqCst) {
            return Err(AgentError::InvalidState("not reachable"));
        }
        if !self.late_interrupt.load(Ordering::SeqCst) {
            let _ = self.tx.send(turn_ended(TurnOutcome::Interrupted));
        }
        Ok(())
    }

    async fn compact(&self) -> Result<(), AgentError> {
        Ok(())
    }

    async fn set_policy(&self, _policy: PermissionPolicy) -> Result<(), AgentError> {
        Ok(())
    }

    async fn shutdown(&self) {
        self.shut_down
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let ms = self.shutdown_ms.load(std::sync::atomic::Ordering::SeqCst);
        if ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        }
    }
}
