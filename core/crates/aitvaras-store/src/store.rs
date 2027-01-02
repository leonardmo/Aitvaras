use aitvaras_contain::{Caught, lock};
use std::any::Any;
use std::fmt;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use aitvaras_model::{ChatId, IdSource};
use aitvaras_sync::{DeviceId, HybridClock, PhysicalClock, Timestamp};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use tokio::sync::{broadcast, oneshot};

use crate::error::StoreError;
use crate::migrate::migrate;
use crate::replication::sync_wall_limit;
use crate::writer::{Job, Writer, WriterState};

/// What changed in a commit. View models listen and recompute only the
/// screens that show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    Projects,
    Grants,
    Approvals,
    Activity,
    /// The list of chats: one was added, or its title or status changed.
    Chats,
    /// MCP server definitions, their per-project switches and tool marks.
    McpServers,
    /// Devices with incoming operations waiting for the local clock.
    SyncClock,
    /// The user's replicated list of devices ([`crate::devices`]).
    Devices,
    /// Memories ([`crate::memory`]).
    Memories,
    /// Setting values ([`crate::settings`]).
    Settings,
    /// The agents' usage limits ([`crate::usage`]).
    Usage,
    /// The agents set up here and their accounts ([`crate::accounts`]).
    Agents,
    /// The model servers added here ([`crate::model_servers`]).
    ModelServers,
    /// The search service set up here ([`crate::web_search`]).
    WebSearch,
    /// The messages that can't reach their chat any more
    /// ([`crate::turns::undelivered`]).
    Undelivered,
    /// The files the devices send each other ([`crate::device_files`]).
    Files,
    /// One chat's transcript, or its live state (streaming text), which
    /// isn't stored and is announced with [`Store::announce`].
    Chat(ChatId),
}

impl Change {
    /// What a screen assumes changed when it missed notifications: every
    /// kind, with `Chats` standing for every chat.
    pub const ALL: [Change; 16] = [
        Change::Projects,
        Change::Grants,
        Change::Approvals,
        Change::Activity,
        Change::Chats,
        Change::McpServers,
        Change::SyncClock,
        Change::Devices,
        Change::Memories,
        Change::Settings,
        Change::Usage,
        Change::Agents,
        Change::ModelServers,
        Change::WebSearch,
        Change::Undelivered,
        Change::Files,
    ];

    /// Whether it's about data the user's devices sync, so the others are to
    /// hear of it. The rest stays on this device or reaches the others
    /// another way (a chat's screen, a mirror).
    pub fn is_synced(self) -> bool {
        match self {
            Change::Projects
            | Change::Grants
            | Change::McpServers
            | Change::Devices
            | Change::Memories
            | Change::Settings => true,
            // An operation leaving the quarantine announces its own kind.
            Change::SyncClock
            | Change::Approvals
            | Change::Activity
            | Change::Chats
            | Change::Usage
            | Change::Agents
            | Change::ModelServers
            | Change::WebSearch
            | Change::Undelivered
            | Change::Files
            | Change::Chat(_) => false,
        }
    }
}

/// Physical time for the store, shared so tests can drive it.
pub type SharedClock = Arc<dyn PhysicalClock + Send + Sync>;

#[derive(Clone)]
pub struct StoreConfig {
    /// The database file. Its directory must exist.
    pub path: PathBuf,
    pub clock: SharedClock,
    pub ids: Arc<dyn IdSource>,
    /// Read connections kept open. More are opened under load and closed
    /// again afterwards.
    pub readers: usize,
}

impl fmt::Debug for StoreConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoreConfig")
            .field("path", &self.path)
            .field("readers", &self.readers)
            .finish_non_exhaustive()
    }
}

/// Write access for one job on the writer thread. Everything a job does
/// commits together, or not at all.
pub struct WriteCtx<'a> {
    pub(crate) conn: &'a Connection,
    pub(crate) clock: &'a mut HybridClock<ClockHandle>,
    pub(crate) clock_used: &'a mut bool,
    pub(crate) ids: &'a dyn IdSource,
    pub(crate) physical: &'a ClockHandle,
    pub(crate) changes: Vec<Change>,
}

impl fmt::Debug for WriteCtx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriteCtx").finish_non_exhaustive()
    }
}

impl WriteCtx<'_> {
    pub fn conn(&self) -> &Connection {
        self.conn
    }

    pub fn ids(&self) -> &dyn IdSource {
        self.ids
    }

    /// Physical time in milliseconds, for `created_ms` fields.
    pub fn now_ms(&self) -> u64 {
        self.physical.now_ms()
    }

    /// A timestamp for a new replicated operation.
    pub fn next_timestamp(&mut self) -> Result<Timestamp, StoreError> {
        *self.clock_used = true;
        Ok(self.clock.now()?)
    }

    /// Merges a timestamp received from another peer into this device's
    /// clock.
    pub fn observe_timestamp(&mut self, remote: Timestamp) -> Result<(), StoreError> {
        self.clock.observe(remote)?;
        *self.clock_used = true;
        Ok(())
    }

    /// Records that this write changed `change`, for the broadcast after
    /// commit.
    pub fn changed(&mut self, change: Change) {
        if !self.changes.contains(&change) {
            self.changes.push(change);
        }
    }
}

/// [`PhysicalClock`] behind an `Arc`, so the HLC can own a handle.
#[derive(Clone)]
pub(crate) struct ClockHandle(pub(crate) SharedClock);

impl PhysicalClock for ClockHandle {
    fn now_ms(&self) -> u64 {
        self.0.now_ms()
    }
}

/// A peer's database. Cheap to clone; the writer thread stops when the last
/// clone is dropped.
#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("path", &self.inner.path)
            .finish_non_exhaustive()
    }
}

struct Inner {
    path: PathBuf,
    device: DeviceId,
    clock: SharedClock,
    ids: Arc<dyn IdSource>,
    readers: Mutex<Vec<Connection>>,
    max_idle_readers: usize,
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
    writer: Mutex<Option<JoinHandle<()>>>,
    changes: broadcast::Sender<Change>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Closing the channel ends the writer loop after queued jobs.
        {
            let mut jobs = lock(&self.jobs);
            jobs.take();
        }
        // The last handle can be dropped on the writer thread itself (by a
        // job that held one); joining there would wait forever.
        if let Some(handle) = lock(&self.writer).take()
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

type JobResult = Result<Box<dyn Any + Send>, StoreError>;

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

impl Store {
    /// Opens (or creates) the database, migrates it and starts the writer.
    /// Fast enough to call before the first window appears.
    pub fn open(config: StoreConfig) -> Result<Store, StoreError> {
        let mut conn = Connection::open(&config.path)?;
        configure(&conn)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        migrate(&mut conn)?;
        crate::history::ensure(&mut conn)?;

        let device = load_or_create_device(&conn, config.ids.as_ref())?;
        let physical = ClockHandle(config.clock.clone());
        let mut clock = HybridClock::new(physical.clone(), device);
        if let Some(last) = load_last_timestamp(&conn)? {
            clock = clock.resuming_from(last);
        }

        let (changes, _) = broadcast::channel(1024);
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let state = WriterState {
            conn,
            clock,
            physical,
            ids: config.ids.clone(),
            changes: changes.clone(),
        };
        let writer = std::thread::Builder::new()
            .name("aitvaras-store-writer".into())
            .spawn(move || Writer::new(state, jobs_rx).run())
            .map_err(|error| StoreError::Corrupt(format!("can't start the writer: {error}")))?;

        Ok(Store {
            inner: Arc::new(Inner {
                path: config.path,
                device,
                clock: config.clock,
                ids: config.ids,
                readers: Mutex::new(Vec::new()),
                max_idle_readers: config.readers.max(1),
                jobs: Mutex::new(Some(jobs_tx)),
                writer: Mutex::new(Some(writer)),
                changes,
            }),
        })
    }

    pub fn device(&self) -> DeviceId {
        self.inner.device
    }

    /// The device ID as lowercase hex, as provenance records it.
    pub fn device_hex(&self) -> String {
        format!("{:032x}", self.inner.device.0)
    }

    pub fn now_ms(&self) -> u64 {
        self.inner.clock.now_ms()
    }

    /// The ID source this store was opened with.
    pub fn ids(&self) -> Arc<dyn IdSource> {
        self.inner.ids.clone()
    }

    /// Change notifications, sent after each commit.
    /// Tells subscribers about a change that isn't a write, such as a
    /// chat's streaming text. Screens coalesce these like commits.
    pub fn announce(&self, change: Change) {
        let _ = self.inner.changes.send(change);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.inner.changes.subscribe()
    }

    /// Runs `f` on a read-only connection, in one transaction: everything
    /// it reads is from the same moment, whatever commits meanwhile.
    /// Blocking: async callers wrap it in `spawn_blocking`.
    pub fn read<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let conn = match self.lock_readers().pop() {
            Some(conn) => conn,
            None => self.open_reader()?,
        };
        let snapshot = conn.unchecked_transaction()?;
        let result = f(&snapshot);
        drop(snapshot);
        let mut readers = self.lock_readers();
        if readers.len() < self.inner.max_idle_readers {
            readers.push(conn);
        }
        result
    }

    /// Retries eligible quarantined ops before a sync or status read.
    /// The empty fast path leaves the writer idle.
    pub async fn retry_sync_quarantine(&self) -> Result<(), StoreError> {
        let store = self.clone();
        let eligible = tokio::task::spawn_blocking(move || {
            store.read(|conn| {
                Ok(conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM quarantined_ops WHERE wall <= ?1)",
                    [sync_wall_limit(store.now_ms())],
                    |row| row.get::<_, bool>(0),
                )?)
            })
        })
        .await
        .map_err(|error| StoreError::Corrupt(Caught::from(error).to_string()))??;
        if eligible {
            self.write(|ctx| ctx.retry_quarantined()).await?;
        }
        Ok(())
    }

    /// Makes every commit so far survive a power loss (normally only an
    /// app crash is certain, see [`configure`]). Blocking.
    pub fn make_durable(&self) -> Result<(), StoreError> {
        let conn = Connection::open(&self.inner.path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "checkpoint_fullfsync", true)?;
        let busy: bool = conn.query_row("PRAGMA wal_checkpoint(FULL)", [], |row| row.get(0))?;
        if busy {
            return Err(StoreError::Corrupt("the database is busy".into()));
        }
        Ok(())
    }

    /// Queues `f` on the writer thread and waits for its commit.
    pub async fn write<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut WriteCtx<'_>) -> Result<T, StoreError> + Send + 'static,
    {
        let reply = self.enqueue(f)?;
        let value = reply.await.map_err(|_| StoreError::Closed)??;
        downcast(value)
    }

    /// [`Store::write`] for synchronous callers. Must not be called from
    /// inside an async runtime.
    pub fn write_blocking<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut WriteCtx<'_>) -> Result<T, StoreError> + Send + 'static,
    {
        let reply = self.enqueue(f)?;
        let value = reply.blocking_recv().map_err(|_| StoreError::Closed)??;
        downcast(value)
    }

    /// Queues `f` without waiting for it. Callable from `Drop` and other
    /// synchronous places inside an async runtime. Writes are committed in
    /// the order they were queued, so this runs after every write queued
    /// before it.
    pub fn write_detached<T, F>(&self, f: F) -> Result<(), StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut WriteCtx<'_>) -> Result<T, StoreError> + Send + 'static,
    {
        self.enqueue(f).map(drop)
    }

    /// [`Store::write_detached`] that says how the write ended: `f` is
    /// queued when this returns, and the returned future waits for its
    /// commit. Dropping the future doesn't stop the write.
    pub fn write_queued<T, F>(
        &self,
        f: F,
    ) -> Result<impl Future<Output = Result<T, StoreError>> + Send + 'static, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut WriteCtx<'_>) -> Result<T, StoreError> + Send + 'static,
    {
        let reply = self.enqueue(f)?;
        Ok(async move {
            let value = reply.await.map_err(|_| StoreError::Closed)??;
            downcast(value)
        })
    }

    fn enqueue<T, F>(&self, f: F) -> Result<oneshot::Receiver<JobResult>, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut WriteCtx<'_>) -> Result<T, StoreError> + Send + 'static,
    {
        let (reply, receiver) = oneshot::channel();
        let job = Job {
            run: Box::new(move |ctx| f(ctx).map(|value| Box::new(value) as Box<dyn Any + Send>)),
            reply,
        };
        let jobs = lock(&self.inner.jobs);
        jobs.as_ref()
            .ok_or(StoreError::Closed)?
            .send(job)
            .map_err(|_| StoreError::Closed)?;
        Ok(receiver)
    }

    fn lock_readers(&self) -> std::sync::MutexGuard<'_, Vec<Connection>> {
        lock(&self.inner.readers)
    }

    fn open_reader(&self) -> Result<Connection, StoreError> {
        let conn = Connection::open_with_flags(
            &self.inner.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure(&conn)?;
        conn.pragma_update(None, "query_only", true)?;
        Ok(conn)
    }
}

fn downcast<T: 'static>(value: Box<dyn Any + Send>) -> Result<T, StoreError> {
    value
        .downcast::<T>()
        .map(|boxed| *boxed)
        .map_err(|_| StoreError::Corrupt("write returned an unexpected type".into()))
}

fn configure(conn: &Connection) -> Result<(), StoreError> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    // WAL with NORMAL survives app crashes; a power loss can drop the last
    // commit, never corrupt the file.
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // What is deleted is overwritten, so an erased memory's text doesn't
    // stay behind in the file's free space.
    conn.pragma_update(None, "secure_delete", true)?;
    Ok(())
}

fn load_or_create_device(conn: &Connection, ids: &dyn IdSource) -> Result<DeviceId, StoreError> {
    let stored: Option<Vec<u8>> = conn
        .query_row("SELECT value FROM meta WHERE key = 'device'", [], |row| {
            row.get(0)
        })
        .optional()?;
    if let Some(bytes) = stored {
        let bytes: [u8; 16] = bytes
            .try_into()
            .map_err(|_| StoreError::Corrupt("device id is not 16 bytes".into()))?;
        return Ok(DeviceId(u128::from_be_bytes(bytes)));
    }
    let device = DeviceId(ids.new_uuid().as_u128());
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('device', ?1)",
        [device.0.to_be_bytes().as_slice()],
    )?;
    Ok(device)
}

fn load_last_timestamp(conn: &Connection) -> Result<Option<Timestamp>, StoreError> {
    let stored: Option<Vec<u8>> = conn
        .query_row("SELECT value FROM meta WHERE key = 'hlc'", [], |row| {
            row.get(0)
        })
        .optional()?;
    stored.map(|bytes| decode_timestamp(&bytes)).transpose()
}

pub(crate) fn encode_timestamp(ts: Timestamp) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(28);
    bytes.extend_from_slice(&ts.wall_ms.to_be_bytes());
    bytes.extend_from_slice(&ts.counter.to_be_bytes());
    bytes.extend_from_slice(&ts.device.0.to_be_bytes());
    bytes
}

fn decode_timestamp(bytes: &[u8]) -> Result<Timestamp, StoreError> {
    let bad = || StoreError::Corrupt("stored clock is malformed".into());
    if bytes.len() != 28 {
        return Err(bad());
    }
    let wall_ms = u64::from_be_bytes(bytes[0..8].try_into().map_err(|_| bad())?);
    let counter = u32::from_be_bytes(bytes[8..12].try_into().map_err(|_| bad())?);
    let device = u128::from_be_bytes(bytes[12..28].try_into().map_err(|_| bad())?);
    Ok(Timestamp {
        wall_ms,
        counter,
        device: DeviceId(device),
    })
}
