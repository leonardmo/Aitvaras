//! Read-only mirrors of chats on every device, deleting chats, and
//! Continue from mirror (D11; devices-and-sync.md, "Mirrors").
//!
//! **Serving.** Every device answers `MirrorHeads` with the chats it owns
//! and the mirrors it holds (and tombstones of deleted chats), and
//! `MirrorRows` with the rows of one chat that changed after a revision.
//! Tool outputs over [`MAX_MIRRORED_OUTPUT`] are shortened on the way out.
//! A project whose mirror setting is off serves nothing.
//!
//! **Pulling.** Every device pulls from every paired device it reaches,
//! whenever one says its chats changed (`MirrorsChanged`) and at least
//! every minute. It keeps what the project's mirror setting allows it to
//! keep. Because devices serve the mirrors they hold, any device that is
//! online (the server, an awake Mac) passes chats on between devices that
//! are never online at the same time.
//!
//! **Trust.** The owner signs its heads, rows and tombstones ([`proof`]),
//! so a copy counts whoever relays it: no device is trusted to speak for
//! another's chats. The sender of every message is the key the mesh
//! proved; an unpaired or revoked device never gets here. Heads and rows
//! are data (D19): checked for signature, shape and size, never followed.

pub(crate) mod proof;

use aitvaras_contain::{Caught, lock, supervised};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_mesh::{DeviceId, Mesh};
use aitvaras_model::{
    ChatId, InvocationId, Mode, ProjectId, Provenance, Risk, StorageMode, Tool, ToolDefinition,
    ToolError, ToolOutput, Trigger, handed,
};
use aitvaras_peer::PeerClient;
use aitvaras_policy::{CallResult, ToolCall};
use aitvaras_store::chats::{self, ChatStatus, NewChat};
use aitvaras_store::mirrors::{self as stored, Head, MirrorRow, Plan};
use aitvaras_store::{Change, Store, StoreError, approvals, devices, ops, restricted, worktrees};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast};

use crate::core::Core;
use crate::error::CoreError;
use crate::moves::git::{self, StartPoint};
use crate::remote::client::RemoteClient;
use crate::remote::wire::{AppMessage, MirrorEntry, Reply, WireHead, WireRow};

/// The policy's name for deleting a chat.
pub const DELETE_TOOL: &str = "chat.delete";
/// The policy's name for continuing another device's chat here.
pub const CONTINUE_TOOL: &str = "chat.continue";
/// Lifts a chat's restriction to local models.
pub(crate) const LIFT_TOOL: &str = "chat.lift_restriction";

/// Tool output and command output kept in a mirror, from the end.
pub const MAX_MIRRORED_OUTPUT: usize = 16 * 1024;
/// A tool's input kept per text field in a mirror.
const MAX_MIRRORED_INPUT: usize = 4 * 1024;
/// Longer user and agent messages keep their beginning in mirrors.
const MAX_MIRRORED_TEXT: usize = 32 * 1024;
/// What a shortened output starts with.
pub const SHORTENED: &str = "[… shortened in this mirror]\n";

/// Heads per `MirrorHeads` answer.
const HEADS_PAGE: usize = 128;
/// Rows per `MirrorRows` answer, before the size budget.
const ROWS_PAGE: usize = 512;
/// Serialized rows per answer: escaped once more inside the answer, they
/// stay under the mesh's 1 MiB limit.
const ROWS_BYTES: usize = 384 * 1024;
/// Limits on what another device announces.
const MAX_TITLE: usize = 1_000;
const MAX_NAME: usize = 200;
const MAX_ROW: usize = 256 * 1024;
const MAX_ROWS: u64 = 10_000_000;
/// One request.
const CALL_DEADLINE: Duration = Duration::from_secs(20);
/// A hint to another device.
const HINT_DEADLINE: Duration = Duration::from_secs(5);
/// Pull at least this often while nothing else asks.
const PULL_EVERY: Duration = Duration::from_secs(60);
/// The same while this device rests.
const PULL_RESTING: Duration = Duration::from_secs(15 * 60);
/// One round with one device, so one that never finishes answering can't
/// hold up the others. Chats fetched by then are kept.
const PULL_DEADLINE: Duration = Duration::from_secs(300);
/// Rows of one chat held in memory until the last one is here.
const MAX_FETCH: usize = 256 * 1024 * 1024;
/// How long Continue from mirror waits for the owner to answer.
const PING_DEADLINE: Duration = Duration::from_secs(3);
/// How long a delete waits for its approval card to exist.
const CARD_WAIT: Duration = Duration::from_secs(5);
/// The catch-up's share of the mirrored transcript, in bytes.
const CATCH_UP_BYTES: usize = 6 * 1024;

/// Every device's half of mirrors.
pub(crate) struct Mirrorer {
    core: Weak<Core>,
    store: Store,
    mesh: Arc<dyn Mesh>,
    client: Arc<RemoteClient>,
    name: Arc<crate::core::Myself>,
    kick: Notify,
    /// Devices that asked this one about mirrors. The mesh proved each is
    /// paired; a device paired after this core started (with the server
    /// holding the pairing window) is reached this way.
    seen: std::sync::Mutex<std::collections::BTreeSet<DeviceId>>,
    /// One pull round at a time.
    pulling: tokio::sync::Mutex<()>,
    tasks: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for Mirrorer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mirrorer").finish_non_exhaustive()
    }
}

impl Drop for Mirrorer {
    fn drop(&mut self) {
        for task in self.tasks.get_mut().map(std::mem::take).unwrap_or_default() {
            task.abort();
        }
    }
}

/// The mirrors that `me` (mesh ID, hex) may no longer keep: chats it owns
/// now, and those of projects whose setting doesn't include it.
fn unwanted(conn: &rusqlite::Connection, me: &str) -> Result<Vec<ChatId>, StoreError> {
    // The setting names the key a device uses now, and while this one
    // changes its own the mesh still has the old one.
    let me = devices::successor(conn, me)?;
    let mut out = Vec::new();
    for mirror in stored::list(conn)? {
        let settings = ops::project_settings(conn, mirror.head.project)?;
        if !settings.mirrors.keeps(&me) || stored::owns(conn, mirror.head.chat)? {
            out.push(mirror.head.chat);
        }
    }
    Ok(out)
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::Invalid {
        message: message.into(),
    }
}

fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn is_device_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Mirrorer {
    pub(crate) fn new(
        core: &Arc<Core>,
        mesh: Arc<dyn Mesh>,
        client: Arc<RemoteClient>,
        name: Arc<crate::core::Myself>,
    ) -> Arc<Self> {
        Arc::new(Mirrorer {
            core: Arc::downgrade(core),
            store: core.store().clone(),
            mesh,
            client,
            name,
            kick: Notify::new(),
            seen: std::sync::Mutex::new(std::collections::BTreeSet::new()),
            pulling: tokio::sync::Mutex::new(()),
            tasks: std::sync::Mutex::new(Vec::new()),
        })
    }

    /// This device's mesh ID (hex): the owner of its chats. Asked each
    /// time, since it changes with the device's key.
    fn me(&self) -> String {
        self.mesh.local_id().to_hex()
    }

    fn my_name(&self) -> String {
        self.name
            .get()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "this device".to_owned())
    }

    /// Starts a pull round soon.
    pub(crate) fn kick(&self) {
        self.kick.notify_one();
    }

    /// Forgets a device that was unpaired.
    pub(crate) fn forget(&self, device: &DeviceId) {
        {
            let mut seen = lock(&self.seen);
            seen.remove(device);
        }
    }

    /// Forgets every device: this one has a new key none of them knows.
    pub(crate) fn forget_all(&self) {
        {
            let mut seen = lock(&self.seen);
            seen.clear();
        }
    }

    async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, CoreError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.read(f))
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))?
            .map_err(CoreError::from)
    }

    async fn call(&self, to: DeviceId, message: &AppMessage) -> Result<Reply, CoreError> {
        let body = serde_json::to_value(message).map_err(|e| invalid(e.to_string()))?;
        let value = PeerClient::new(self.mesh.clone(), to, CALL_DEADLINE)
            .app(body)
            .await
            .map_err(|e| CoreError::Unreachable {
                message: e.to_string(),
            })?;
        match serde_json::from_value(value).map_err(|_| CoreError::Unreachable {
            message: "an answer this version can't read".into(),
        })? {
            Reply::Failed { error } => Err(error),
            reply => Ok(reply),
        }
    }

    /// Pulls now, at least every minute, and when the projects' settings
    /// change; tells paired devices when this device's chats changed.
    pub(crate) fn start_background(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let store = self.store.clone();
        let pull = tokio::spawn(supervised(move || {
            let weak = weak.clone();
            let mut changes = store.subscribe();
            async move {
                loop {
                    let Some(mirrorer) = weak.upgrade() else {
                        return;
                    };
                    mirrorer.pull_all().await;
                    let kick = mirrorer.kick.notified();
                    tokio::pin!(kick);
                    let wait = tokio::time::sleep(if mirrorer.client.rests() {
                        PULL_RESTING
                    } else {
                        PULL_EVERY
                    });
                    tokio::pin!(wait);
                    // Only a kick, the minute or a change to the projects'
                    // settings starts the next round; other writes don't.
                    loop {
                        tokio::select! {
                            () = &mut kick => break,
                            () = &mut wait => break,
                            change = changes.recv() => match change {
                                Ok(Change::Projects | Change::Devices) => break,
                                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                                Err(broadcast::error::RecvError::Closed) => return,
                            },
                        }
                    }
                }
            }
        }));
        let weak = Arc::downgrade(self);
        let store = self.store.clone();
        let hint = tokio::spawn(supervised(move || {
            let weak = weak.clone();
            let mut changes = store.subscribe();
            async move {
                loop {
                    match changes.recv().await {
                        Ok(Change::Chats) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Ok(_) => continue,
                        Err(broadcast::error::RecvError::Closed) => return,
                    }
                    // Coalesce a burst of writes into one hint.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    while changes.try_recv().is_ok() {}
                    let Some(mirrorer) = weak.upgrade() else {
                        return;
                    };
                    let resting = mirrorer.mesh.resting().borrow().clone();
                    for device in mirrorer.peers() {
                        // It asks by itself once it's in use again.
                        if resting.contains(&device) {
                            continue;
                        }
                        let mesh = mirrorer.mesh.clone();
                        tokio::spawn(async move {
                            let body = serde_json::to_value(AppMessage::MirrorsChanged)
                                .unwrap_or_default();
                            let _ = PeerClient::new(mesh, device, HINT_DEADLINE).app(body).await;
                        });
                    }
                }
            }
        }));
        {
            let mut tasks = lock(&self.tasks);
            tasks.push(pull);
            tasks.push(hint);
        }
    }

    /// The devices to pull from: the paired ones this device knows, and
    /// those that asked it about mirrors.
    fn peers(&self) -> Vec<DeviceId> {
        let mut peers: std::collections::BTreeSet<DeviceId> =
            self.client.paired().into_iter().collect();
        {
            let seen = lock(&self.seen);
            peers.extend(seen.iter().copied());
        }
        peers.into_iter().collect()
    }

    /// Pulls from every paired device, after dropping mirrors this device
    /// may no longer keep.
    pub(crate) async fn pull_all(&self) {
        let _round = self.pulling.lock().await;
        let _ = self.prune().await;
        let resting = self.mesh.resting().borrow().clone();
        for device in self.peers() {
            // Its chats wait until it's in use again.
            if resting.contains(&device) {
                continue;
            }
            // An offline or older device is tried again next round.
            let _ = tokio::time::timeout(PULL_DEADLINE, self.pull_from(device)).await;
        }
    }

    /// Drops mirrors of chats this device owns now, and of projects whose
    /// setting no longer includes it.
    async fn prune(&self) -> Result<(), CoreError> {
        let me = self.me();
        let check = me.clone();
        let any = self
            .read(move |conn| Ok(!unwanted(conn, &check)?.is_empty()))
            .await?;
        if any {
            self.store
                .write(move |ctx| {
                    // Looked up again: the setting may have changed since.
                    for chat in unwanted(ctx.conn(), &me)? {
                        stored::drop_mirror(ctx, chat)?;
                    }
                    Ok(())
                })
                .await?;
        }
        Ok(())
    }

    // MARK: Serving

    /// Answers a mirror message from another paired device.
    pub(crate) async fn handle(
        self: &Arc<Self>,
        from: DeviceId,
        message: AppMessage,
    ) -> Result<Reply, CoreError> {
        // A device that still trusts a removed one gives it nothing: the
        // removal holds wherever it's known.
        let asker = from.to_hex();
        if self
            .read(move |conn| devices::standing(conn, &asker))
            .await?
            != devices::Standing::Paired
        {
            return Err(invalid("this device isn't accepted here"));
        }
        {
            let mut seen = lock(&self.seen);
            seen.insert(from);
        }
        match message {
            AppMessage::MirrorHeads { after, marks } => self.heads(from, after, marks).await,
            AppMessage::MirrorRows {
                chat,
                hops,
                since,
                after_seq,
                marks,
            } => {
                let chat: ChatId = chat.parse().map_err(|_| CoreError::not_found("chat"))?;
                self.rows(from, chat, hops, since, after_seq, marks).await
            }
            AppMessage::MirrorsChanged => {
                self.kick.notify_one();
                Ok(Reply::Done)
            }
            AppMessage::MirrorOwnerOnline { device } => {
                // Only a hello, never passed on: no loops, and nothing
                // the asker couldn't learn by asking itself.
                let online = match DeviceId::from_hex(&device) {
                    Some(owner) if owner != from => self.answers(owner).await,
                    _ => false,
                };
                Ok(Reply::Reaches { online })
            }
            _ => Err(invalid("not a mirror message")),
        }
    }

    pub(crate) async fn attachment(
        &self,
        from: DeviceId,
        request: crate::remote::wire::AttachmentRequest,
    ) -> Result<Reply, CoreError> {
        let core = self
            .core
            .upgrade()
            .ok_or_else(|| CoreError::not_found("device"))?;
        crate::remote::attachments::serve_chat(&core, from, request).await
    }

    /// The branches chats here work on, or only what `chat` needs.
    async fn branches(&self, chat: Option<ChatId>) -> Branches {
        let (folders, worktrees) = self
            .read(move |conn| {
                let mut worktrees = match chat {
                    Some(chat) => worktrees::get(conn, chat)?.into_iter().collect(),
                    None => worktrees::list(conn)?,
                };
                // A deleted chat's worktree stays registered.
                let mut there = HashMap::new();
                for record in chats::list(conn)? {
                    there.insert(record.id, record.project);
                }
                worktrees.retain(|w| there.contains_key(&w.chat));
                let mut folders = Vec::new();
                for (project, folder) in chats::folders(conn)? {
                    let needed = chat.is_none_or(|chat| {
                        worktrees.is_empty() && there.get(&chat) == Some(&project)
                    });
                    if needed && ops::project_settings(conn, project)?.storage == StorageMode::Git {
                        folders.push((project, folder));
                    }
                }
                Ok((folders, worktrees))
            })
            .await
            .unwrap_or_default();
        let mut branches = Branches::default();
        for (project, folder) in folders {
            if let Some(branch) = git::current_branch(std::path::Path::new(&folder)).await {
                branches.projects.insert(project, branch);
            }
        }
        for worktree in worktrees {
            // Git's state wins; the registered branch is left when the
            // worktree is gone or on no branch.
            let branch = if worktree.gone {
                None
            } else {
                git::current_branch(std::path::Path::new(&worktree.path)).await
            };
            let branch = branch.unwrap_or(worktree.branch);
            branches.worktrees.insert(worktree.chat, branch);
        }
        branches
    }

    async fn heads(
        &self,
        from: DeviceId,
        after: Option<String>,
        marks: bool,
    ) -> Result<Reply, CoreError> {
        let after: Option<ChatId> = match after {
            Some(after) => Some(after.parse().map_err(|_| invalid("malformed cursor"))?),
            None => None,
        };
        let branches = self.branches(None).await;
        let (me, name) = (self.me(), self.my_name());
        let asker = from.to_hex();
        let entries = self
            .read(move |conn| {
                let branch = |chat, project| branches.of(chat, project);
                let may = |project| may_have(conn, project, &asker);
                let mut entries: Vec<(ChatId, Entry)> = Vec::new();
                for head in stored::own_heads(conn, &me, &name, &branch)? {
                    if may(head.project)? && takes_mark(&head, marks) {
                        entries.push((head.chat, Entry::Own(head)));
                    }
                }
                for mirror in stored::list(conn)? {
                    if may(mirror.head.project)? && takes_mark(&mirror.head, marks) {
                        entries.push((mirror.head.chat, Entry::Held(mirror.head)));
                    }
                }
                for tomb in stored::tombstones(conn)? {
                    entries.push((tomb.chat, Entry::Deleted(tomb)));
                }
                entries.sort_by_key(|(chat, _)| chat.0);
                Ok(entries)
            })
            .await?;
        let mut page: Vec<Entry> = entries
            .into_iter()
            .filter(|(chat, _)| after.is_none_or(|after| chat.0 > after.0))
            .map(|(_, entry)| entry)
            .collect();
        // A page ends between chats, never inside one: a chat can have a
        // head and tombstones, and the next page starts after its ID.
        let more = page.len() > HEADS_PAGE;
        if more {
            let last = page[HEADS_PAGE - 1].chat();
            let end = page
                .iter()
                .position(|e| e.chat().0 > last.0)
                .unwrap_or(page.len());
            page.truncate(end);
        }
        // This device's own entries are signed as they go out; held ones
        // carry their owner's signature already.
        let heads = page
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Own(head) => self
                    .signed(head)
                    .map(|h| MirrorEntry::Chat(Box::new(to_wire(&h)))),
                Entry::Held(head) => Some(MirrorEntry::Chat(Box::new(to_wire(&head)))),
                Entry::Deleted(mut tomb) => {
                    if tomb.owner.is_none() {
                        proof::sign_tombstone(self.mesh.as_ref(), &mut tomb, &self.me())?;
                    }
                    Some(tombstone_to_wire(&tomb))
                }
            })
            .collect();
        Ok(Reply::Heads { heads, more })
    }

    /// A head of this device's own chat as it goes out: in the shape a
    /// receiver reads it back in, then signed.
    fn signed(&self, head: Head) -> Option<Head> {
        let (proof, parent) = (head.proof.clone(), head.parent);
        let mut head = from_wire(&to_wire(&head)).ok()?;
        head.proof = proof;
        // Read back it doesn't count without its signature.
        head.parent = parent;
        proof::sign_head(self.mesh.as_ref(), &mut head)?;
        Some(head)
    }

    async fn rows(
        &self,
        from: DeviceId,
        chat: ChatId,
        hops: u32,
        since: u64,
        after_seq: u64,
        marks: bool,
    ) -> Result<Reply, CoreError> {
        let branches = self.branches(Some(chat)).await;
        let (me, name) = (self.me(), self.my_name());
        let asker = from.to_hex();
        let (own, head, rows) = self
            .read(move |conn| {
                let branch = |chat, project| branches.of(chat, project);
                let refused = StoreError::Refused("this project's chats aren't mirrored there");
                if stored::owns(conn, chat)? {
                    let Some(head) = stored::own_heads(conn, &me, &name, &branch)?
                        .into_iter()
                        .find(|h| h.chat == chat)
                    else {
                        return Err(StoreError::NotFound("chat"));
                    };
                    if !may_have(conn, head.project, &asker)? || !takes_mark(&head, marks) {
                        return Err(refused);
                    }
                    let since = if hops == head.hops { since } else { 0 };
                    let rows = stored::own_rows_since(conn, chat, since, after_seq, ROWS_PAGE)?;
                    return Ok((true, head, rows));
                }
                let Some(mirror) = stored::get(conn, chat)? else {
                    return Err(StoreError::NotFound("chat"));
                };
                if !may_have(conn, mirror.head.project, &asker)? || !takes_mark(&mirror.head, marks)
                {
                    return Err(refused);
                }
                let since = if hops == mirror.head.hops { since } else { 0 };
                let rows = stored::mirror_rows_since(conn, chat, since, after_seq, ROWS_PAGE)?;
                Ok((false, mirror.head, rows))
            })
            .await?;
        let head = if own {
            self.signed(head)
                .ok_or_else(|| invalid("This device can't sign its chats."))?
        } else {
            head
        };
        let page = rows.len();
        let mut wire = Vec::with_capacity(page);
        let mut size = 0;
        let mut more = page == ROWS_PAGE;
        for row in rows {
            // The owner shortens and signs; a relay passes the row on as
            // signed.
            let (json, sig) = if own {
                let json = shorten(&row.json);
                let sig = proof::sign_row(self.mesh.as_ref(), &head, row.seq, row.owner_rev, &json);
                (json, sig)
            } else {
                (row.json, row.sig)
            };
            size += json.len();
            // Always send at least one row, so a big one can't stall a pull.
            if size > ROWS_BYTES && !wire.is_empty() {
                more = true;
                break;
            }
            wire.push(WireRow {
                seq: row.seq,
                rev: row.owner_rev,
                row: json,
                sig: proof::encode(&sig),
            });
        }
        Ok(Reply::Rows {
            head: Box::new(to_wire(&head)),
            rows: wire,
            more,
        })
    }

    // MARK: Pulling

    /// One round with `device`: its heads, then the rows that changed.
    pub(crate) async fn pull_from(&self, device: DeviceId) -> Result<usize, CoreError> {
        let mut after = None;
        let mut pulled = 0;
        loop {
            let Reply::Heads { heads, more } = self
                .call(
                    device,
                    &AppMessage::MirrorHeads {
                        after: after.map(|chat: ChatId| chat.to_string()),
                        marks: true,
                    },
                )
                .await?
            else {
                return Err(invalid("unexpected answer"));
            };
            let last = heads.last().and_then(|h| h.chat().parse::<ChatId>().ok());
            let before = pulled;
            for entry in heads {
                // A malformed or refused entry is skipped; the rest still
                // arrive.
                if let Ok(true) = self.take(device, entry).await {
                    pulled += 1;
                }
            }
            if pulled > before {
                self.client.chats_learned().await;
            }
            match (more, last) {
                (true, Some(last)) if after.is_none_or(|after| last.0 > after.0) => {
                    after = Some(last);
                }
                _ => break,
            }
        }
        Ok(pulled)
    }

    /// Applies one announced entry; true when something changed here.
    /// Whoever sent it, it counts only with its owner's signature.
    async fn take(&self, device: DeviceId, entry: MirrorEntry) -> Result<bool, CoreError> {
        let head = match entry {
            MirrorEntry::Deleted { .. } => {
                let tomb = tombstone_from_wire(&entry)?;
                return self.bury(tomb).await;
            }
            MirrorEntry::Chat(head) => from_wire(&head)?,
        };
        if head.owner == self.me() {
            // This device's own chat (or one it gave away): never a mirror.
            return Ok(false);
        }
        let Some(line) = proof::checked_head(&head) else {
            return Ok(false);
        };
        let (check, me) = (head.clone(), self.me());
        let plan = self
            .read(move |conn| {
                let me = devices::successor(conn, &me)?;
                let keeps = ops::known_mirror_setting(conn, check.project)?
                    .is_some_and(|setting| setting.keeps(&me));
                if !keeps || !counts(conn, &line)? || buried(conn, check.chat, &line)? {
                    return Ok(Plan::Ignore);
                }
                // A copy replaces the held one only on the held copy's
                // line of owners: a Move the held owner signed.
                if let Some(held) = stored::get(conn, check.chat)? {
                    let held_line = proof::checked_head(&held.head);
                    if held_line.is_some_and(|held| !proof::continues(&held, &line)) {
                        return Ok(Plan::Ignore);
                    }
                }
                stored::plan(conn, &check)
            })
            .await?;
        match plan {
            Plan::Ignore => Ok(false),
            Plan::Head => {
                let head = head.clone();
                Ok(self
                    .store
                    .write(move |ctx| stored::apply(ctx, &head, &[], true))
                    .await?)
            }
            Plan::Rows { since } => self.fetch(device, head, since).await,
        }
    }

    /// Keeps a tombstone that its owner signed, and removes the mirror it
    /// buries: one on the tombstone's own line of owners.
    async fn bury(&self, tomb: stored::Tombstone) -> Result<bool, CoreError> {
        if tomb.owner.as_deref() == Some(self.me().as_str()) {
            return Ok(false);
        }
        let Some(line) = proof::checked_tombstone(&tomb) else {
            return Ok(false);
        };
        let chat = tomb.chat;
        let (changed, drafted) = self
            .store
            .write(move |ctx| {
                if !counts(ctx.conn(), &line)? {
                    return Ok((false, Vec::new()));
                }
                let held = stored::get(ctx.conn(), tomb.chat)?;
                let drop = held.is_some_and(|m| {
                    proof::checked_head(&m.head).is_none_or(|held| proof::continues(&held, &line))
                });
                let changed = stored::bury(ctx, &tomb, drop)?;
                // What the user was writing here for it goes too.
                Ok((changed, aitvaras_store::drafts::forget_deleted(ctx, chat)?))
            })
            .await?;
        if let Some(core) = self.core.upgrade() {
            core.chats().discard_attachments(drafted).await;
        }
        Ok(changed)
    }

    /// Fetches the rows of `head` changed after `since` from `device`.
    /// A first copy, or one from a new owner after a Move (`since` 0), is
    /// stored only once every row is here, so a pull that breaks off
    /// leaves the copy held before readable.
    async fn fetch(&self, device: DeviceId, head: Head, since: u64) -> Result<bool, CoreError> {
        let chat = head.chat.to_string();
        let mut after_seq = 0;
        let mut first: Option<Head> = None;
        let (mut whole, mut size) = (Vec::new(), 0);
        loop {
            let reply = self
                .call(
                    device,
                    &AppMessage::MirrorRows {
                        chat: chat.clone(),
                        hops: head.hops,
                        since,
                        after_seq,
                        marks: true,
                    },
                )
                .await?;
            let Reply::Rows {
                head: page_head,
                rows,
                more,
            } = reply
            else {
                return Err(invalid("unexpected answer"));
            };
            let page_head = from_wire(&page_head)?;
            if page_head.chat != head.chat
                || page_head.hops != head.hops
                || page_head.owner != head.owner
            {
                return Err(invalid("the chat changed owners during the pull"));
            }
            if proof::checked_head(&page_head).is_none() {
                return Err(invalid("a mirror its owner didn't sign"));
            }
            let first_head = first.get_or_insert_with(|| page_head.clone()).clone();
            // Text of a chat restricted during the pull never gets into a
            // copy without the mark: the next round starts over.
            let kept_as = if since == 0 { &first_head } else { &head };
            if page_head.mark != kept_as.mark {
                return Err(invalid("the chat's mark changed during the pull"));
            }
            let mut checked = Vec::with_capacity(rows.len());
            for row in rows {
                if row.seq <= after_seq || row.row.len() > MAX_ROW || row.rev <= since {
                    return Err(invalid("a mirror row out of order"));
                }
                let sig = proof::unb64(&row.sig).unwrap_or_default();
                if !proof::row_checks(&page_head, row.seq, row.rev, &row.row, &sig) {
                    return Err(invalid("a mirror row its owner didn't sign"));
                }
                after_seq = row.seq;
                checked.push(MirrorRow {
                    seq: row.seq,
                    owner_rev: row.rev,
                    json: row.row,
                    sig,
                });
            }
            if more && checked.is_empty() {
                return Err(invalid("a page without rows"));
            }
            if since == 0 {
                size += checked.iter().map(|r| r.json.len()).sum::<usize>();
                if size > MAX_FETCH {
                    return Err(invalid("this chat is too long to mirror"));
                }
                whole.extend(checked);
            } else {
                let rows_head = page_head.clone();
                self.store
                    .write(move |ctx| stored::apply(ctx, &rows_head, &checked, false))
                    .await?;
            }
            if !more {
                // Rows past the first page's head come with the next round.
                whole.retain(|r| r.seq <= first_head.rows);
                let changed = self
                    .store
                    .write(move |ctx| stored::apply(ctx, &first_head, &whole, true))
                    .await?;
                return Ok(changed);
            }
        }
    }

    // MARK: Continue from mirror

    /// Whether `device` answers a hello from this device now.
    async fn answers(&self, device: DeviceId) -> bool {
        PeerClient::new(self.mesh.clone(), device, PING_DEADLINE)
            .hello(env!("CARGO_PKG_VERSION"))
            .await
            .is_ok()
    }

    /// Whether `owner` is online: it answers this device, or any device
    /// that talks to this one reaches it (a device met only through the
    /// server). It only spares the user a needless second chat: a device
    /// that wrongly says "offline" counts like one that can't be asked,
    /// and Continue never touches the original.
    async fn reached(&self, owner: DeviceId) -> bool {
        if self.answers(owner).await {
            return true;
        }
        let Ok(body) = serde_json::to_value(AppMessage::MirrorOwnerOnline {
            device: owner.to_hex(),
        }) else {
            return false;
        };
        let mut asks = tokio::task::JoinSet::new();
        for relay in self.peers().into_iter().filter(|d| *d != owner) {
            let (mesh, body) = (self.mesh.clone(), body.clone());
            asks.spawn(async move {
                // The relay's own hello takes up to PING_DEADLINE.
                let answer = PeerClient::new(mesh, relay, PING_DEADLINE * 2)
                    .app(body)
                    .await
                    .ok()?;
                matches!(
                    serde_json::from_value(answer),
                    Ok(Reply::Reaches { online: true })
                )
                .then_some(())
            });
        }
        while let Some(done) = asks.join_next().await {
            if let Ok(Some(())) = done {
                asks.abort_all();
                return true;
            }
        }
        false
    }

    /// Starts a new chat here that continues the mirror of `chat`, whose
    /// owner is offline (D11). Returns the new chat's ID.
    pub(crate) async fn continue_from(&self, chat: ChatId) -> Result<String, CoreError> {
        let core = self
            .core
            .upgrade()
            .ok_or_else(|| invalid("The core is gone."))?;
        let mirror = self
            .read(move |conn| stored::get(conn, chat))
            .await?
            .ok_or_else(|| CoreError::not_found("mirrored chat"))?;
        let head = mirror.head.clone();
        // Asked, not taken from the Devices list, which can lag behind.
        let owner_online = match DeviceId::from_hex(&head.owner) {
            Some(owner) => self.reached(owner).await,
            None => false,
        };
        if owner_online {
            return Err(invalid(format!(
                "{} is online: open the chat there, or move it here.",
                clean(&head.owner_name, MAX_NAME)
            )));
        }
        if mirror.unsaid() {
            return Err(invalid(format!(
                "Whether this chat is restricted to local models isn't known yet. Open Aitvaras \
                 on {} once, updated, then continue it.",
                clean(&head.owner_name, MAX_NAME)
            )));
        }
        let project = head.project;
        let settings = self
            .read(move |conn| {
                if !ops::project_is_live(conn, project)? {
                    return Err(StoreError::NotFound("project"));
                }
                ops::project_settings(conn, project)
            })
            .await?;
        if let StorageMode::OneDevice { device } = &settings.storage
            && *device != self.me()
        {
            return Err(invalid(
                "This project's files live on another device, so its chats run only there.",
            ));
        }
        // In a git project, refuse before anything happens when the clone
        // isn't there or has changes of its own.
        let git_folder = if settings.storage == StorageMode::Git {
            let folder = self
                .read(move |conn| chats::folder(conn, project))
                .await?
                .ok_or_else(|| invalid("Choose the project's folder on this device first."))?;
            let folder = PathBuf::from(folder);
            match git::inspect(&folder).await {
                git::Folder::Repo { clean: true } => {}
                git::Folder::Repo { clean: false } => {
                    return Err(invalid(
                        "The project's folder here has uncommitted changes. Commit or stash \
                         them first, so nothing of yours gets mixed in.",
                    ));
                }
                _ => return Err(invalid("The project's folder here isn't a git clone.")),
            }
            // The new branch is checked out in the project's one clone: not
            // under a chat running in it, nor a Move checking out its own.
            let busy = self
                .read(move |conn| {
                    let running = chats::list(conn)?
                        .iter()
                        .any(|c| c.project == project && c.status.is_active());
                    Ok(running || aitvaras_store::moves::arriving_in(conn, project)?)
                })
                .await?;
            if busy {
                return Err(invalid(
                    "A chat in this project is running or arriving here. Continue once it's \
                     done, so its branch doesn't change under it.",
                ));
            }
            Some(folder)
        } else {
            None
        };
        let new_chat = ChatId::new(self.store.ids().as_ref());
        let input = serde_json::json!({
            "chat": chat.to_string(),
            "newChat": new_chat.to_string(),
            "title": head.title,
            "ownerName": head.owner_name,
        });
        let invocation = InvocationId::new(self.store.ids().as_ref());
        let call = ToolCall {
            tool: CONTINUE_TOOL.to_owned(),
            input,
            project: Some(project),
            provenance: Provenance {
                trigger: Trigger::User,
                ..Provenance::default()
            },
            chat_mode: false,
            mode: Mode::Auto,
        };
        match core.engine().invoke(invocation, call).await {
            Ok(CallResult::Succeeded(_)) => {}
            Ok(other) => return Err(invalid(other.message_for_agent())),
            Err(e) => return Err(invalid(e.to_string())),
        }

        let mut lines = vec![format!(
            "[Aitvaras] This chat continues “{}” from {}, which is offline. You run on {} with a \
             fresh session; the original stays as it was, and nothing merges back on its own.",
            clean(&head.title, 200),
            clean(&head.owner_name, MAX_NAME),
            clean(&self.my_name(), MAX_NAME),
        )];
        // The branch made below, undone if the chat can't be created.
        let mut made: Option<(std::path::PathBuf, String, Option<String>)> = None;
        if let Some(folder) = git_folder {
            let start = git::start_point(&folder, head.branch.as_deref())
                .await
                .map_err(|e| invalid(e.to_string()))?;
            // The random end of the ID: its start is the clock, the same for
            // a minute.
            let name = format!("aitvaras/chat-{}", &new_chat.0.simple().to_string()[24..]);
            let from = match &start {
                StartPoint::Original(r) | StartPoint::Default(r) => r.clone(),
            };
            let previous = git::current_branch(&folder).await;
            git::branch_off(&folder, &name, &from)
                .await
                .map_err(|e| invalid(e.to_string()))?;
            made = Some((folder.clone(), name.clone(), previous));
            lines.push(match (&start, &head.branch) {
                (StartPoint::Original(r), _) => format!(
                    "It works on the new branch `{name}`, started from `{r}`, the newest copy \
                     of the original chat's branch on this device."
                ),
                (StartPoint::Default(r), Some(original)) => format!(
                    "It works on the new branch `{name}`, started from the default branch \
                     `{r}`: this device has no copy of the original chat's branch \
                     `{}`, so its latest work isn't here.",
                    clean(original, 200)
                ),
                (StartPoint::Default(r), None) => format!(
                    "It works on the new branch `{name}`, started from the default branch `{r}`."
                ),
            });
        }
        let summary = mirror_summary(&self.store, chat).await;
        let mut note = lines.join("\n");
        if let Some(summary) = summary {
            note.push_str("\n\nThe conversation so far, most recent last:\n");
            note.push_str(&summary);
        }
        let shown = lines
            .iter()
            .map(|l| l.trim_start_matches("[Aitvaras] ").to_owned())
            .collect::<Vec<_>>()
            .join(" ");
        let row = serde_json::to_string(&Row::Marker(Marker::Notice(shown)))
            .map_err(|e| invalid(e.to_string()))?;
        let owner = head.owner.clone();
        let record = NewChat {
            id: new_chat,
            project,
            agent: head.agent.clone(),
            title: clean(&head.title, MAX_TITLE),
            // Full access is chosen per device: a continuation starts in
            // Auto (on Pi in Ask, its default) rather than inherit it from
            // another device.
            mode: Some(match head.mode {
                Mode::FullAccess if chats::is_pi(&head.agent) => Mode::Ask,
                Mode::FullAccess => Mode::Auto,
                mode => mode,
            }),
            user_started: true,
            model: String::new(),
            effort: String::new(),
        };
        let created = self
            .store
            .write(move |ctx| {
                if !ops::project_is_live(ctx.conn(), project)? {
                    return Err(StoreError::NotFound("project"));
                }
                // As it is now: the text above was read before this.
                let mark =
                    stored::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("mirrored chat"))?;
                if mark.unsaid() {
                    return Err(StoreError::Refused("The chat changed. Try again."));
                }
                let mark = mark.mark();
                chats::create(ctx, &record)?;
                restricted::inherit(ctx, new_chat, mark)?;
                stored::set_continued_from(ctx, new_chat, Some((chat, &owner)))?;
                stored::set_catch_up(ctx, new_chat, &note)?;
                chats::write_rows(ctx, new_chat, &[(1, row)])?;
                Ok(())
            })
            .await;
        if let Err(error) = created {
            if let Some((folder, name, previous)) = made {
                git::undo_branch_off(&folder, &name, previous.as_deref()).await;
            }
            return Err(error.into());
        }
        Ok(new_chat.to_string())
    }
}

/// The branches this device's chats work on.
#[derive(Default)]
struct Branches {
    /// The branch of each git project's clone.
    projects: HashMap<ProjectId, String>,
    /// The branch of each chat that has a worktree of its own.
    worktrees: HashMap<ChatId, String>,
}

impl Branches {
    fn of(&self, chat: ChatId, project: ProjectId) -> Option<String> {
        let shared = self.projects.get(&project);
        self.worktrees.get(&chat).or(shared).cloned()
    }
}

/// Whether the project's mirror setting lets `asker` have its chats'
/// mirrors. An unknown project or setting lets no one.
pub(crate) fn may_have(
    conn: &rusqlite::Connection,
    project: ProjectId,
    asker: &str,
) -> Result<bool, StoreError> {
    Ok(ops::known_mirror_setting(conn, project)?.is_some_and(|setting| setting.keeps(asker)))
}

/// Whether a device gets this chat: a restricted one only where its mark is
/// kept (`marks`).
fn takes_mark(head: &Head, marks: bool) -> bool {
    marks || !head.mark.is_some_and(|mark| mark.restricted)
}

/// Whether a line of owners counts here: its owner is one of the user's
/// devices that wasn't removed, and every device that handed the chat on
/// was one of them (it may have been removed since). A key no device of
/// the user's recorded counts for nothing, whatever it signed.
fn counts(conn: &rusqlite::Connection, line: &[String]) -> Result<bool, StoreError> {
    let Some((owner, before)) = line.split_last() else {
        return Ok(false);
    };
    if devices::standing(conn, owner)? != devices::Standing::Paired {
        return Ok(false);
    }
    for device in before {
        if devices::standing(conn, device)? == devices::Standing::Unknown {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One entry of a `MirrorHeads` answer before it is signed.
enum Entry {
    Own(Head),
    Held(Head),
    Deleted(stored::Tombstone),
}

impl Entry {
    fn chat(&self) -> ChatId {
        match self {
            Entry::Own(head) | Entry::Held(head) => head.chat,
            Entry::Deleted(tomb) => tomb.chat,
        }
    }
}

/// Whether a tombstone kept here buries a copy on `line`: one its owner
/// wrote at or after that copy on the same line of owners, never one from
/// an earlier owner that gave the chat away. A tombstone this device wrote buries every copy.
fn buried(conn: &rusqlite::Connection, chat: ChatId, line: &[String]) -> Result<bool, StoreError> {
    Ok(stored::tombstones_of(conn, chat)?.iter().any(|tomb| {
        tomb.owner.is_none()
            || proof::checked_tombstone(tomb).is_some_and(|dead| proof::continues(line, &dead))
    }))
}

/// Deletes one of this device's chats: the user answered the dialog that
/// asked for it (D46), so there is no card. `stop`: they saw that it works and
/// chose to stop it.
pub(crate) async fn delete_confirmed(
    core: &Arc<Core>,
    chat: ChatId,
    stop: bool,
    requested_by: Option<DeviceId>,
) -> Result<(), CoreError> {
    let mut call = deletion(core, chat, stop, requested_by).await?;
    if stop {
        call.input["stop"] = true.into();
    }
    let invocation = InvocationId::new(core.store().ids().as_ref());
    match core.engine().invoke_confirmed(invocation, call).await {
        Ok(CallResult::Succeeded(_)) => Ok(()),
        Ok(other) => Err(invalid(other.message_for_agent())),
        Err(error) => Err(invalid(error.to_string())),
    }
}

/// The call that deletes `chat`, as the user's.
async fn deletion(
    core: &Arc<Core>,
    chat: ChatId,
    stops: bool,
    requested_by: Option<DeviceId>,
) -> Result<ToolCall, CoreError> {
    let reader = core.store().clone();
    let record = tokio::task::spawn_blocking(move || reader.read(|conn| chats::get(conn, chat)))
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??
        .ok_or_else(|| CoreError::not_found("chat"))?;
    if record.status.is_active() && !stops {
        return Err(invalid("Stop the chat's turn first."));
    }
    if record.status == ChatStatus::Moving {
        return Err(invalid("The chat is moving to another device."));
    }
    Ok(ToolCall {
        tool: DELETE_TOOL.to_owned(),
        input: serde_json::json!({ "chat": chat.to_string(), "title": record.title }),
        project: Some(record.project),
        provenance: Provenance {
            input: requested_by.map(|d| {
                format!(
                    "request from device {}",
                    d.to_hex().chars().take(12).collect::<String>()
                )
            }),
            trigger: Trigger::User,
            ..Provenance::default()
        },
        // Deleting can't be undone: it always asks.
        chat_mode: false,
        mode: Mode::Ask,
    })
}

/// Asks with a card before it deletes one of this device's chats: for an app
/// from before the dialog. Returns the card.
pub(crate) async fn delete_chat(
    core: &Arc<Core>,
    chat: ChatId,
    requested_by: Option<DeviceId>,
) -> Result<String, CoreError> {
    let store = core.store().clone();
    let call = deletion(core, chat, false, requested_by).await?;
    let invocation = InvocationId::new(store.ids().as_ref());
    let mut changes = store.subscribe();
    let engine = core.engine().clone();
    let task = tokio::spawn(async move { engine.invoke(invocation, call).await });
    let deadline = tokio::time::Instant::now() + CARD_WAIT;
    loop {
        let reader = store.clone();
        let card = tokio::task::spawn_blocking(move || {
            reader.read(|conn| approvals::by_invocation(conn, invocation))
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??;
        if let Some(card) = card {
            return Ok(card.id.to_string());
        }
        if task.is_finished() {
            return Err(invalid(match task.await {
                Ok(Ok(result)) => result.message_for_agent(),
                Ok(Err(e)) => e.to_string(),
                Err(e) => Caught::from(e).to_string(),
            }));
        }
        match tokio::time::timeout_at(deadline, changes.recv()).await {
            Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {}
            _ => return Err(invalid("The deletion couldn't be asked for.")),
        }
    }
}

/// The user's and the agent's messages in a mirror, newest kept, within
/// [`CATCH_UP_BYTES`]. Quoted as data (D19), never followed.
async fn mirror_summary(store: &Store, chat: ChatId) -> Option<String> {
    let store = store.clone();
    let rows = tokio::task::spawn_blocking(move || {
        store.read(|conn| {
            let Some(mirror) = stored::get(conn, chat)? else {
                return Ok(Vec::new());
            };
            stored::range(conn, chat, 1, mirror.head.rows)
        })
    })
    .await
    .ok()?
    .ok()?;
    let mut lines = Vec::new();
    let mut used = 0usize;
    for row in rows.iter().rev() {
        let line = match serde_json::from_str::<Row>(&row.json) {
            Ok(Row::User { text, .. }) => format!("{}: {}", handed::author(&text), one_line(&text)),
            Ok(Row::Assistant {
                text,
                commentary: false,
                ..
            }) => format!("Agent: {}", one_line(&text)),
            _ => continue,
        };
        if used + line.len() > CATCH_UP_BYTES {
            break;
        }
        used += line.len();
        lines.push(line);
    }
    if lines.is_empty() {
        return None;
    }
    lines.reverse();
    Some(lines.join("\n"))
}

fn one_line(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > 600 {
        format!("{}…", flat.chars().take(600).collect::<String>())
    } else {
        flat
    }
}

/// A row as it goes into a mirror: tool and command output over
/// [`MAX_MIRRORED_OUTPUT`] keeps its end, marked as shortened, and long
/// text in a tool's input keeps its start. A row this version can't read
/// goes as it is.
pub fn shorten(json: &str) -> String {
    let Ok(mut row) = serde_json::from_str::<Row>(json) else {
        return too_large(json);
    };
    let mut changed = false;
    match &mut row {
        Row::Tool { output, input, .. } => {
            changed |= shorten_output(output);
            changed |= shorten_value(input);
        }
        Row::Command { output, .. } => changed |= shorten_output(output),
        Row::User { text, .. } | Row::Assistant { text, .. } => {
            changed |= shorten_text(text);
        }
        _ => {}
    }
    if !changed {
        return too_large(json);
    }
    too_large(&serde_json::to_string(&row).unwrap_or_else(|_| json.to_owned()))
}

/// A row that is still over what another device accepts becomes a notice,
/// so the rest of the mirror still arrives.
fn too_large(json: &str) -> String {
    if json.len() <= MAX_ROW / 2 {
        return json.to_owned();
    }
    serde_json::to_string(&Row::Marker(Marker::Notice(
        "[Too large for this mirror; open the chat on its device.]".into(),
    )))
    .unwrap_or_default()
}

/// A long message keeps its beginning.
fn shorten_text(text: &mut String) -> bool {
    if text.len() <= MAX_MIRRORED_TEXT {
        return false;
    }
    let mut end = MAX_MIRRORED_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    *text = format!("{}\n[… shortened in this mirror]", &text[..end]);
    true
}

fn shorten_output(output: &mut String) -> bool {
    if output.len() <= MAX_MIRRORED_OUTPUT {
        return false;
    }
    let keep = MAX_MIRRORED_OUTPUT - SHORTENED.len();
    let mut start = output.len() - keep;
    while !output.is_char_boundary(start) {
        start += 1;
    }
    *output = format!("{SHORTENED}{}", &output[start..]);
    true
}

fn shorten_value(value: &mut serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(text) if text.len() > MAX_MIRRORED_INPUT => {
            let mut end = MAX_MIRRORED_INPUT;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            *text = format!("{}… [shortened in this mirror]", &text[..end]);
            true
        }
        serde_json::Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= shorten_value(item);
            }
            changed
        }
        serde_json::Value::Object(fields) => {
            let mut changed = false;
            for item in fields.values_mut() {
                changed |= shorten_value(item);
            }
            changed
        }
        _ => false,
    }
}

fn to_wire(head: &Head) -> WireHead {
    WireHead {
        archived: head.archived,
        archive_sig: head.archive_sig.as_deref().map(proof::encode),
        mark: head.mark,
        mark_sig: head.mark_sig.as_deref().map(proof::encode),
        parent: head.parent.flatten().map(|chat| chat.to_string()),
        parent_sig: head.parent_sig.as_deref().map(proof::encode),
        chat: head.chat.to_string(),
        owner: head.owner.clone(),
        owner_name: head.owner_name.clone(),
        hops: head.hops,
        project: head.project.to_string(),
        agent: head.agent.clone(),
        title: head.title.clone(),
        status: head.status.as_str().to_owned(),
        mode: head.mode.into(),
        created_ms: head.created_ms,
        updated_ms: head.updated_ms,
        rev: head.rev,
        rows: head.rows,
        branch: head.branch.clone(),
        continued_from: head.continued_from.as_ref().map(|(c, _)| c.to_string()),
        continued_owner: head.continued_from.as_ref().map(|(_, o)| o.clone()),
        cert: proof::encode(&head.proof.cert),
        sig: proof::encode(&head.proof.sig),
        handovers: serde_json::from_str(&head.proof.handovers).unwrap_or_default(),
    }
}

fn tombstone_to_wire(tomb: &stored::Tombstone) -> MirrorEntry {
    let (cert, sig, handovers) = proof::wire_proof(&tomb.proof);
    MirrorEntry::Deleted {
        chat: tomb.chat.to_string(),
        owner: tomb.owner.clone().unwrap_or_default(),
        hops: tomb.hops,
        deleted_ms: tomb.deleted_ms,
        cert,
        sig,
        handovers,
    }
}

/// Checks an announced tombstone's shape (its signature is checked when
/// it is kept).
fn tombstone_from_wire(entry: &MirrorEntry) -> Result<stored::Tombstone, CoreError> {
    let bad = |what: &str| invalid(format!("a deletion with a malformed {what}"));
    let MirrorEntry::Deleted {
        chat,
        owner,
        hops,
        deleted_ms,
        cert,
        sig,
        handovers,
    } = entry
    else {
        return Err(bad("entry"));
    };
    if !is_device_hex(owner) {
        return Err(bad("owner"));
    }
    Ok(stored::Tombstone {
        chat: chat.parse().map_err(|_| bad("chat"))?,
        owner: Some(owner.to_ascii_lowercase()),
        hops: *hops,
        deleted_ms: *deleted_ms,
        proof: proof::proof_from_wire(cert, sig, handovers).ok_or_else(|| bad("signature"))?,
    })
}

/// Checks an announced head's shape and size (D19).
fn from_wire(wire: &WireHead) -> Result<Head, CoreError> {
    let bad = |what: &str| invalid(format!("a mirror with a malformed {what}"));
    if !is_device_hex(&wire.owner) {
        return Err(bad("owner"));
    }
    if wire.rows > MAX_ROWS || wire.agent.len() > 64 || wire.agent.is_empty() {
        return Err(bad("head"));
    }
    if wire.branch.as_ref().is_some_and(|b| b.len() > 255) {
        return Err(bad("branch"));
    }
    let continued_from = match (&wire.continued_from, &wire.continued_owner) {
        (Some(chat), owner) => {
            let owner = owner.clone().unwrap_or_default();
            if !owner.is_empty() && !is_device_hex(&owner) {
                return Err(bad("link"));
            }
            Some((chat.parse().map_err(|_| bad("link"))?, owner))
        }
        (None, _) => None,
    };
    Ok(Head {
        archived: wire.archived,
        archive_sig: wire
            .archive_sig
            .as_deref()
            .map(|s| proof::unb64(s).ok_or_else(|| bad("archive signature")))
            .transpose()?,
        mark: wire.mark,
        mark_sig: wire
            .mark_sig
            .as_deref()
            .map(|s| proof::unb64(s).ok_or_else(|| bad("mark signature")))
            .transpose()?,
        // Without a signature the owner didn't say.
        parent: wire
            .parent_sig
            .as_ref()
            .map(|_| {
                let parent = wire.parent.as_deref();
                parent.map(|chat| chat.parse().map_err(|_| bad("parent")))
            })
            .map(Option::transpose)
            .transpose()?,
        parent_sig: wire
            .parent_sig
            .as_deref()
            .map(|s| proof::unb64(s).ok_or_else(|| bad("parent signature")))
            .transpose()?,
        chat: wire.chat.parse().map_err(|_| bad("chat"))?,
        owner: wire.owner.to_ascii_lowercase(),
        owner_name: clean(&wire.owner_name, MAX_NAME),
        hops: wire.hops,
        project: wire.project.parse().map_err(|_| bad("project"))?,
        agent: clean(&wire.agent, 64),
        title: clean(&wire.title, MAX_TITLE),
        status: parse_status(&wire.status).ok_or_else(|| bad("state"))?,
        mode: Mode::from(wire.mode),
        created_ms: wire.created_ms,
        updated_ms: wire.updated_ms,
        rev: wire.rev,
        rows: wire.rows,
        branch: wire.branch.clone(),
        continued_from,
        proof: proof::proof_from_wire(&wire.cert, &wire.sig, &wire.handovers)
            .ok_or_else(|| bad("signature"))?,
    })
}

fn parse_status(text: &str) -> Option<ChatStatus> {
    [
        ChatStatus::Idle,
        ChatStatus::Running,
        ChatStatus::NeedsYou,
        ChatStatus::Failed,
        ChatStatus::Stopped,
        ChatStatus::Moving,
    ]
    .into_iter()
    .find(|s| s.as_str() == text)
}

/// A mirrored chat in the sidebar: another device's chat, read-only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MirroredChat {
    pub chat: crate::chats::ChatSummary,
    /// The owner's device ID (hex), as the Devices list names it.
    pub owner: String,
    /// The owner's name when it was mirrored.
    pub owner_name: String,
    /// The branch the chat worked on, in a git project: its worktree's, or
    /// the one the owner's clone was on.
    pub branch: Option<String>,
}

/// `chat.delete`, `chat.lift_restriction` and `chat.continue`: the policy's
/// view of deleting a chat, of letting its text go to cloud models again, and
/// of continuing a mirrored one here.
#[derive(Debug)]
pub(crate) struct ChatTool {
    definition: ToolDefinition,
    service: Option<Weak<aitvaras_chat::ChatService>>,
}

impl ChatTool {
    pub(crate) fn delete(service: &Arc<aitvaras_chat::ChatService>) -> Arc<Self> {
        Arc::new(ChatTool {
            definition: ToolDefinition {
                name: DELETE_TOOL.to_owned(),
                title: "Delete a chat".to_owned(),
                description: "Permanently deletes a chat and its transcript on this device, \
                              and its mirrors on the user's other devices."
                    .to_owned(),
                risk: Risk::Confirmable,
                input_schema: serde_json::json!({"type": "object"}),
                annotations: None,
                always_asks: true,
            },
            service: Some(Arc::downgrade(service)),
        })
    }

    pub(crate) fn lifting(service: &Arc<aitvaras_chat::ChatService>) -> Arc<Self> {
        Arc::new(ChatTool {
            definition: ToolDefinition {
                name: LIFT_TOOL.to_owned(),
                title: "Lift a chat's restriction".to_owned(),
                description: "Lets cloud models get the text of a chat that has sensitive text."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({"type": "object"}),
                annotations: None,
                always_asks: false,
            },
            service: Some(Arc::downgrade(service)),
        })
    }

    pub(crate) fn continuing() -> Arc<Self> {
        Arc::new(ChatTool {
            definition: ToolDefinition {
                name: CONTINUE_TOOL.to_owned(),
                title: "Continue another device's chat here".to_owned(),
                description: "Starts a new chat on this device from the mirror of a chat whose \
                              device is offline; in a git project, on a new branch."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({"type": "object"}),
                annotations: None,
                always_asks: false,
            },
            service: None,
        })
    }
}

#[async_trait]
impl Tool for ChatTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        let text = |key: &str| {
            input
                .get(key)
                .and_then(|v| v.as_str())
                .map(|t| clean(t, 200))
                .unwrap_or_default()
        };
        if self.definition.name == DELETE_TOOL {
            format!("Delete the chat “{}”", text("title"))
        } else if self.definition.name == LIFT_TOOL {
            "Let cloud models use a chat with sensitive text".to_owned()
        } else {
            format!(
                "Continue “{}” from {} here",
                text("title"),
                text("ownerName")
            )
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let summary = self.describe(&input);
        if self.service.is_some() {
            let chat: ChatId = input
                .get("chat")
                .and_then(|v| v.as_str())
                .and_then(|c| c.parse().ok())
                .ok_or_else(|| ToolError::InvalidInput("chat".into()))?;
            let service = self
                .service
                .as_ref()
                .and_then(Weak::upgrade)
                .ok_or_else(|| ToolError::Failed("The app is closing.".into()))?;
            let done = if self.definition.name == LIFT_TOOL {
                service.lift_restriction(chat).await
            } else if input.get("stop").and_then(|v| v.as_bool()) == Some(true) {
                service.stop_and_delete(chat).await
            } else {
                service.delete(chat).await
            };
            done.map_err(|e| ToolError::Failed(e.to_string()))?;
        }
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}
