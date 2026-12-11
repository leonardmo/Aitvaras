//! Test harness: listeners that apply patches to a mirror, the way an app
//! does, and wait on deliveries instead of sleeping.
#![allow(dead_code, clippy::unwrap_used)]

pub mod chat;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aitvaras_store::activity;
use aitvaras_testkit::{ManualClock, RecordingNotifier, SequentialIds};
use aitvaras_viewmodels::{
    ActivityListener, ActivityPatch, ActivityRow, AgentSource, ApprovalCardView, ApprovalsListener,
    ApprovalsPatch, Core, CoreConfig, McpServerRow, McpServersListener, McpServersPatch,
    ProjectRow, ProjectsListener, ProjectsPatch,
};
use tempfile::TempDir;
use tokio::sync::watch;

pub struct Harness {
    pub core: Arc<Core>,
    pub notifier: Arc<RecordingNotifier>,
    pub dir: TempDir,
}

pub async fn open() -> Harness {
    open_with(Duration::from_millis(1)).await
}

pub async fn open_with(frame: Duration) -> Harness {
    open_with_clock(frame, ManualClock::new()).await
}

pub async fn open_with_clock(frame: Duration, clock: Arc<ManualClock>) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let notifier = RecordingNotifier::new();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = frame;
    config.clock = Some(clock);
    config.ids = Some(SequentialIds::new());
    config.agents = AgentSource::Disabled;
    let core = Core::open(config, notifier.clone()).await.unwrap();
    Harness {
        core,
        notifier,
        dir,
    }
}

/// Reads the log directly from the database file, for comparing a mirror
/// with the truth.
pub fn read_log(harness: &Harness, first: u64, last: u64) -> (u64, Vec<u64>) {
    let conn = rusqlite_open(harness);
    let total = activity::count(&conn).unwrap();
    let seqs = activity::range(&conn, first, last)
        .unwrap()
        .iter()
        .map(|e| e.seq)
        .collect();
    (total, seqs)
}

fn rusqlite_open(harness: &Harness) -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(
        harness.dir.path().join("core.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
}

/// Bumped on every delivery, so tests can wait for "something arrived".
#[derive(Clone)]
pub struct Deliveries {
    sender: Arc<watch::Sender<u64>>,
}

impl Deliveries {
    pub fn new() -> Self {
        Deliveries {
            sender: Arc::new(watch::channel(0).0),
        }
    }

    pub fn bump(&self) {
        self.sender.send_modify(|n| *n += 1);
    }

    pub fn count(&self) -> u64 {
        *self.sender.borrow()
    }

    /// Waits until `done()` holds, re-checking after each delivery. Fails
    /// after 10 s so a missing patch shows up as a test failure, not a hang.
    pub async fn until(&self, mut done: impl FnMut() -> bool) {
        let mut receiver = self.sender.subscribe();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !done() {
            tokio::time::timeout_at(deadline, receiver.changed())
                .await
                .expect("timed out waiting for patches")
                .unwrap();
        }
    }
}

/// Waits until `done()` holds, re-checking after each delivery to either
/// listener. Fails after 10 s.
pub async fn until_either(a: &Deliveries, b: &Deliveries, mut done: impl FnMut() -> bool) {
    let mut first = a.sender.subscribe();
    let mut second = b.sender.subscribe();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !done() {
        tokio::time::timeout_at(deadline, async {
            tokio::select! {
                changed = first.changed() => changed.unwrap(),
                changed = second.changed() => changed.unwrap(),
            }
        })
        .await
        .expect("timed out waiting for patches");
    }
}

/// The app's copy of a keyed list.
fn apply_keyed<T: Clone>(list: &mut Vec<T>, reset: Option<Vec<T>>, edit: KeyedEdit<T>) {
    if let Some(rows) = reset {
        *list = rows;
        return;
    }
    match edit {
        KeyedEdit::Insert(index, row) => list.insert(index as usize, row),
        KeyedEdit::Remove(index) => {
            list.remove(index as usize);
        }
        KeyedEdit::Update(index, row) => list[index as usize] = row,
        KeyedEdit::None => {}
    }
}

enum KeyedEdit<T> {
    Insert(u32, T),
    Remove(u32),
    Update(u32, T),
    None,
}

#[derive(Clone)]
pub struct ProjectsMirror {
    pub rows: Arc<Mutex<Vec<ProjectRow>>>,
    pub batches: Arc<Mutex<Vec<Vec<ProjectsPatch>>>>,
    pub deliveries: Deliveries,
}

impl ProjectsMirror {
    pub fn new() -> Arc<Self> {
        Arc::new(ProjectsMirror {
            rows: Arc::default(),
            batches: Arc::default(),
            deliveries: Deliveries::new(),
        })
    }

    pub fn names(&self) -> Vec<String> {
        self.rows
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.name.clone())
            .collect()
    }
}

impl ProjectsListener for ProjectsMirror {
    fn on_patches(&self, patches: Vec<ProjectsPatch>) {
        {
            let mut rows = self.rows.lock().unwrap();
            for patch in &patches {
                let (reset, edit) = match patch.clone() {
                    ProjectsPatch::Reset { rows } => (Some(rows), KeyedEdit::None),
                    ProjectsPatch::Insert { index, row } => (None, KeyedEdit::Insert(index, row)),
                    ProjectsPatch::Remove { index } => (None, KeyedEdit::Remove(index)),
                    ProjectsPatch::Update { index, row } => (None, KeyedEdit::Update(index, row)),
                };
                apply_keyed(&mut rows, reset, edit);
            }
        }
        self.batches.lock().unwrap().push(patches);
        self.deliveries.bump();
    }
}

#[derive(Clone)]
pub struct ApprovalsMirror {
    pub cards: Arc<Mutex<Vec<ApprovalCardView>>>,
    pub batches: Arc<Mutex<Vec<Vec<ApprovalsPatch>>>>,
    pub deliveries: Deliveries,
}

impl ApprovalsMirror {
    pub fn new() -> Arc<Self> {
        Arc::new(ApprovalsMirror {
            cards: Arc::default(),
            batches: Arc::default(),
            deliveries: Deliveries::new(),
        })
    }

    pub fn cards(&self) -> Vec<ApprovalCardView> {
        self.cards.lock().unwrap().clone()
    }
}

impl ApprovalsListener for ApprovalsMirror {
    fn on_patches(&self, patches: Vec<ApprovalsPatch>) {
        {
            let mut cards = self.cards.lock().unwrap();
            for patch in &patches {
                let (reset, edit) = match patch.clone() {
                    ApprovalsPatch::Reset { cards } => (Some(cards), KeyedEdit::None),
                    ApprovalsPatch::Insert { index, card } => {
                        (None, KeyedEdit::Insert(index, card))
                    }
                    ApprovalsPatch::Remove { index } => (None, KeyedEdit::Remove(index)),
                    ApprovalsPatch::Update { index, card } => {
                        (None, KeyedEdit::Update(index, card))
                    }
                };
                apply_keyed(&mut cards, reset, edit);
            }
        }
        self.batches.lock().unwrap().push(patches);
        self.deliveries.bump();
    }
}

/// A delivered batch and when it arrived.
pub type TimedBatch = (Instant, Vec<ActivityPatch>);

/// The app's copy of the activity window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Window {
    pub rows: Vec<ActivityRow>,
    pub total: u64,
    pub newer: u64,
}

impl Window {
    pub fn seqs(&self) -> Vec<u64> {
        self.rows.iter().map(|r| r.seq).collect()
    }

    pub fn apply(&mut self, patch: &ActivityPatch) {
        match patch.clone() {
            ActivityPatch::Reset { rows, total, newer } => {
                *self = Window { rows, total, newer };
            }
            ActivityPatch::Append { rows } => self.rows.extend(rows),
            ActivityPatch::Prepend { rows } => {
                self.rows.splice(0..0, rows);
            }
            ActivityPatch::TrimFront { count } => {
                self.rows.drain(..count as usize);
            }
            ActivityPatch::TrimBack { count } => {
                let keep = self.rows.len() - count as usize;
                self.rows.truncate(keep);
            }
            ActivityPatch::Counts { total, newer } => {
                self.total = total;
                self.newer = newer;
            }
        }
    }
}

#[derive(Clone)]
pub struct ActivityMirror {
    pub window: Arc<Mutex<Window>>,
    pub batches: Arc<Mutex<Vec<TimedBatch>>>,
    pub deliveries: Deliveries,
}

impl ActivityMirror {
    pub fn new() -> Arc<Self> {
        Arc::new(ActivityMirror {
            window: Arc::default(),
            batches: Arc::default(),
            deliveries: Deliveries::new(),
        })
    }

    pub fn window(&self) -> Window {
        self.window.lock().unwrap().clone()
    }

    pub fn patches(&self) -> Vec<ActivityPatch> {
        self.batches
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(_, batch)| batch.clone())
            .collect()
    }
}

impl ActivityListener for ActivityMirror {
    fn on_patches(&self, patches: Vec<ActivityPatch>) {
        {
            let mut window = self.window.lock().unwrap();
            for patch in &patches {
                window.apply(patch);
            }
        }
        self.batches.lock().unwrap().push((Instant::now(), patches));
        self.deliveries.bump();
    }
}

#[derive(Clone)]
pub struct McpServersMirror {
    pub rows: Arc<Mutex<Vec<McpServerRow>>>,
    pub batches: Arc<Mutex<Vec<Vec<McpServersPatch>>>>,
    pub deliveries: Deliveries,
}

impl McpServersMirror {
    pub fn new() -> Arc<Self> {
        Arc::new(McpServersMirror {
            rows: Arc::default(),
            batches: Arc::default(),
            deliveries: Deliveries::new(),
        })
    }

    pub fn rows(&self) -> Vec<McpServerRow> {
        self.rows.lock().unwrap().clone()
    }
}

impl McpServersListener for McpServersMirror {
    fn on_patches(&self, patches: Vec<McpServersPatch>) {
        {
            let mut rows = self.rows.lock().unwrap();
            for patch in &patches {
                let (reset, edit) = match patch.clone() {
                    McpServersPatch::Reset { rows } => (Some(rows), KeyedEdit::None),
                    McpServersPatch::Insert { index, row } => (None, KeyedEdit::Insert(index, row)),
                    McpServersPatch::Remove { index } => (None, KeyedEdit::Remove(index)),
                    McpServersPatch::Update { index, row } => (None, KeyedEdit::Update(index, row)),
                };
                apply_keyed(&mut rows, reset, edit);
            }
        }
        self.batches.lock().unwrap().push(patches);
        self.deliveries.bump();
    }
}

#[derive(Clone)]
pub struct SettingsMirror {
    pub rows: Arc<Mutex<Vec<aitvaras_viewmodels::settings::SettingRow>>>,
    pub deliveries: Deliveries,
}

impl SettingsMirror {
    pub fn new() -> Arc<Self> {
        Arc::new(SettingsMirror {
            rows: Arc::default(),
            deliveries: Deliveries::new(),
        })
    }

    pub fn rows(&self) -> Vec<aitvaras_viewmodels::settings::SettingRow> {
        self.rows.lock().unwrap().clone()
    }

    /// The JSON value of one row.
    pub fn value(&self, id: &str) -> Option<String> {
        self.rows()
            .into_iter()
            .find(|row| row.id == id)
            .map(|row| row.value_json)
    }
}

impl aitvaras_viewmodels::settings::SettingsListener for SettingsMirror {
    fn on_patches(&self, patches: Vec<aitvaras_viewmodels::settings::SettingsPatch>) {
        use aitvaras_viewmodels::settings::SettingsPatch;
        {
            let mut rows = self.rows.lock().unwrap();
            for patch in &patches {
                let (reset, edit) = match patch.clone() {
                    SettingsPatch::Reset { rows } => (Some(rows), KeyedEdit::None),
                    SettingsPatch::Insert { index, row } => (None, KeyedEdit::Insert(index, row)),
                    SettingsPatch::Remove { index } => (None, KeyedEdit::Remove(index)),
                    SettingsPatch::Update { index, row } => (None, KeyedEdit::Update(index, row)),
                };
                apply_keyed(&mut rows, reset, edit);
            }
        }
        self.deliveries.bump();
    }
}
