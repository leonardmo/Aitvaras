//! Fakes for the core's own seams: time, IDs, capabilities and tools.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aitvaras_model::{
    IdSource, Notification, Notifier, Risk, Tool, ToolDefinition, ToolError, ToolOutput,
};
use aitvaras_sync::PhysicalClock;
use async_trait::async_trait;
use uuid::Uuid;

/// Physical time that only moves when a test moves it.
#[derive(Debug, Default)]
pub struct ManualClock {
    now_ms: AtomicU64,
}

impl ManualClock {
    /// Starts at a fixed, realistic time (2026-12-01T00:00:00Z).
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            now_ms: AtomicU64::new(1_796_083_200_000),
        })
    }

    pub fn advance_ms(&self, ms: u64) {
        self.now_ms.fetch_add(ms, Ordering::SeqCst);
    }

    pub fn set_ms(&self, ms: u64) {
        self.now_ms.store(ms, Ordering::SeqCst);
    }
}

impl PhysicalClock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

/// IDs 1, 2, 3, … so snapshots are stable. Each source can be given a
/// distinct prefix so two simulated peers never share IDs.
#[derive(Debug, Default)]
pub struct SequentialIds {
    prefix: u64,
    next: AtomicU64,
}

impl SequentialIds {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn with_prefix(prefix: u64) -> Arc<Self> {
        Arc::new(Self {
            prefix,
            next: AtomicU64::new(0),
        })
    }
}

impl IdSource for SequentialIds {
    fn new_uuid(&self) -> Uuid {
        let n = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        Uuid::from_u128((u128::from(self.prefix) << 64) | u128::from(n))
    }
}

/// Keeps every notification the core posts.
#[derive(Debug, Default)]
pub struct RecordingNotifier {
    posted: Mutex<Vec<Notification>>,
    withdrawn: Mutex<Vec<String>>,
}

impl RecordingNotifier {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn posted(&self) -> Vec<Notification> {
        self.posted.lock().map(|p| p.clone()).unwrap_or_default()
    }

    pub fn withdrawn(&self) -> Vec<String> {
        self.withdrawn.lock().map(|w| w.clone()).unwrap_or_default()
    }
}

impl Notifier for RecordingNotifier {
    fn notify(&self, notification: Notification) {
        if let Ok(mut posted) = self.posted.lock() {
            posted.push(notification);
        }
    }

    fn withdraw(&self, id: &str) {
        if let Ok(mut withdrawn) = self.withdrawn.lock() {
            withdrawn.push(id.to_owned());
        }
    }
}

/// A tool with a chosen name and risk that counts its runs. `fail` makes
/// every run fail.
#[derive(Debug)]
pub struct FakeTool {
    definition: ToolDefinition,
    runs: AtomicUsize,
    fail: bool,
}

impl FakeTool {
    pub fn new(name: &str, risk: Risk) -> Arc<Self> {
        Arc::new(Self {
            definition: definition(name, risk),
            runs: AtomicUsize::new(0),
            fail: false,
        })
    }

    pub fn failing(name: &str, risk: Risk) -> Arc<Self> {
        Arc::new(Self {
            definition: definition(name, risk),
            runs: AtomicUsize::new(0),
            fail: true,
        })
    }

    /// A tool with the given definition, such as one that always asks or
    /// one with a changed mark.
    pub fn with_definition(definition: ToolDefinition) -> Arc<Self> {
        Arc::new(Self {
            definition,
            runs: AtomicUsize::new(0),
            fail: false,
        })
    }

    /// How often `run` was called: the number of effects that happened.
    pub fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }
}

fn definition(name: &str, risk: Risk) -> ToolDefinition {
    ToolDefinition {
        name: name.to_owned(),
        title: format!("Fake {name}"),
        description: "A fake tool for tests.".to_owned(),
        risk,
        input_schema: serde_json::json!({"type": "object"}),
        annotations: None,
        always_asks: false,
    }
}

#[async_trait]
impl Tool for FakeTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        format!("{} {}", self.definition.name, input)
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(ToolError::Failed("the fake tool failed".into()));
        }
        Ok(ToolOutput {
            summary: format!("ran {}", self.definition.name),
            detail: Some(input.to_string()),
        })
    }
}
