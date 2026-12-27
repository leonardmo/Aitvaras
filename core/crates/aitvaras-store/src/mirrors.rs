//! Read-only mirrors of other devices' chats (D11; devices-and-sync.md,
//! "Mirrors"), chat deletions and the links between chats.
//!
//! A mirror is a copy of another device's chat: its head (title, state,
//! owner) and its transcript rows. It is not part of the replicated
//! operation log: every device pulls the heads and the rows that changed
//! from the owner or from any device that holds a copy (the server), so a
//! mirror reaches devices that never meet the owner.
//!
//! **Which copy wins.** A head is ordered by `(hops, owner_rev,
//! updated_ms)`: a later owner (after a Move) beats an earlier one, then a
//! longer transcript, then newer state. Rows carry the owner's revision, so
//! a duplicate or an older copy of a row never replaces a newer one,
//! whatever order they arrive in.
//!
//! **Deletion.** The owner deletes its chat and keeps a tombstone; every
//! device that hears of it keeps the tombstone too and passes it on. Which
//! copies a tombstone removes is decided by the caller, which checks the
//! signatures (`aitvaras-viewmodels`, `mirrors`).
//!
//! **Proofs.** Heads, rows and tombstones carry their owner's signature
//! and certificate, and a chat's Moves its handovers; this module stores
//! them as they came and passes them on untouched. Checking them is the
//! caller's job.

use aitvaras_model::{ChatId, Mode, ProjectId};
use rusqlite::{Connection, OptionalExtension, params};

use crate::chats::{self, ChatRecord, ChatStatus, StoredRow};
use crate::error::StoreError;
use crate::restricted::Mark;
use crate::store::{Change, WriteCtx};

/// A chat as devices announce it to each other: its owner, where its
/// transcript stands, and what the sidebar shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub chat: ChatId,
    /// The owner's mesh ID (hex).
    pub owner: String,
    /// The owner's name, for devices that don't know it.
    pub owner_name: String,
    /// How often the chat changed owners.
    pub hops: u32,
    pub project: ProjectId,
    pub agent: String,
    pub title: String,
    pub archived: Option<bool>,
    pub archive_sig: Option<Vec<u8>>,
    /// `None`: the owner didn't say ([`Mark::UNKNOWN`]).
    pub mark: Option<Mark>,
    pub mark_sig: Option<Vec<u8>>,
    /// The chat it stands under; the outer `None`: the owner didn't say.
    pub parent: Option<Option<ChatId>>,
    pub parent_sig: Option<Vec<u8>>,
    pub status: ChatStatus,
    pub mode: Mode,
    pub created_ms: u64,
    pub updated_ms: u64,
    /// The owner's transcript revision this head describes.
    pub rev: u64,
    /// Transcript rows.
    pub rows: u64,
    /// The branch the chat worked on, in a git project: its worktree's, or
    /// the one the owner's clone was on.
    pub branch: Option<String>,
    /// The chat this one continues, and the device that owned it.
    pub continued_from: Option<(ChatId, String)>,
    /// The owner's signature and the chat's handovers (empty for this
    /// device's own heads, which are signed when served).
    pub proof: Proof,
}

/// What proves a head, a row set or a tombstone: the owner's certificate
/// and signature, and the chat's handovers (JSON), as they arrived.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Proof {
    pub cert: Vec<u8>,
    pub sig: Vec<u8>,
    pub handovers: String,
}

/// A deleted chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tombstone {
    pub chat: ChatId,
    /// The deleting owner (hex); `None` for this device.
    pub owner: Option<String>,
    pub hops: u32,
    pub deleted_ms: u64,
    pub proof: Proof,
}

impl Head {
    // What an owner says only since it was updated upgrades a legacy head
    // even if the owner has not written to this chat since.
    fn key(&self) -> (u32, u64, u64, bool, bool) {
        (
            self.hops,
            self.rev,
            self.updated_ms,
            self.archived.is_some(),
            self.mark.is_some(),
        )
    }
}

/// A mirror as stored here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mirror {
    pub head: Head,
    /// This device's revision of the rows (for screens).
    pub local_rev: u64,
    /// The copy is from before restricted chats, so it isn't one.
    pub before_marks: bool,
}

impl Mirror {
    pub fn mark(&self) -> Mark {
        match self.head.mark {
            Some(mark) => mark,
            None if self.before_marks => Mark::default(),
            None => Mark::UNKNOWN,
        }
    }

    /// Whether the owner didn't say if the chat is restricted. Its text goes
    /// to no agent then: one that got it would be restricted for good, and
    /// maybe for nothing.
    pub fn unsaid(&self) -> bool {
        self.head.mark.is_none() && !self.before_marks
    }

    /// The mirror in the shape of a chat of this device's own, for
    /// screens that show either.
    pub fn record(&self) -> ChatRecord {
        let head = &self.head;
        ChatRecord {
            id: head.chat,
            project: head.project,
            agent: head.agent.clone(),
            title: head.title.clone(),
            glyph: "chat".into(),
            archived: head.archived.unwrap_or(false),
            automation_paused: false,
            stop_revision: 0,
            title_pending: false,
            title_rev: 0,
            session: None,
            status: head.status,
            unseen: false,
            created_ms: head.created_ms,
            updated_ms: head.updated_ms,
            rows: head.rows,
            rev: self.local_rev,
            mode: head.mode,
            own_mode: head.mode,
            // Only what counts here: that it is a subchat, and whose.
            parent: head.parent.flatten().map(|chat| crate::subchats::Parent {
                chat,
                device: None,
                state: crate::subchats::ParentState::UNKNOWN,
            }),
            user_started: true,
            // A mirror is read-only here; its model stays with its owner.
            model: String::new(),
            effort: String::new(),
            ran: head.agent.clone(),
            ran_model: String::new(),
            ran_effort: String::new(),
            full_access_until_ms: None,
            mode_before: None,
            full_access_for: Some(chats::FullAccessFor::Cli),
            full_access_open: false,
            mark: self.mark(),
        }
    }
}

/// A chat and the device (mesh ID, hex) that owns it.
pub type Link = (ChatId, String);

/// What to do about a head another device announced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Nothing: it's this device's own chat, a deleted one, or not newer.
    Ignore,
    /// Only the head changed (title, state).
    Head,
    /// Rows changed: fetch those with an owner revision above `since`.
    Rows { since: u64 },
}

/// One transcript row in transit, with the owner's revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirrorRow {
    pub seq: u64,
    pub owner_rev: u64,
    pub json: String,
    /// The owner's signature (empty for this device's own rows, signed
    /// when served).
    pub sig: Vec<u8>,
}

const MIRROR_COLUMNS: &str = "id, owner, owner_name, hops, project, agent, title, status, mode, \
     created_ms, updated_ms, owner_rev, rows, rev, branch, continued_from, continued_owner, \
     cert, sig, handovers, archived, archive_sig, restricted, web_answer, mark_sig, parent, parent_sig";

fn chat_id(bytes: &[u8]) -> Result<ChatId, StoreError> {
    ChatId::from_slice(bytes).ok_or_else(|| StoreError::Corrupt("chat id".into()))
}

fn link(bytes: Option<Vec<u8>>, owner: Option<String>) -> Option<(ChatId, String)> {
    let chat = ChatId::from_slice(&bytes?)?;
    Some((chat, owner.unwrap_or_default()))
}

fn mirror(row: &rusqlite::Row<'_>) -> Result<Mirror, StoreError> {
    let status: String = row.get(7)?;
    let mode: String = row.get(8)?;
    let project: Vec<u8> = row.get(4)?;
    Ok(Mirror {
        head: Head {
            chat: chat_id(&row.get::<_, Vec<u8>>(0)?)?,
            owner: row.get(1)?,
            owner_name: row.get(2)?,
            hops: row.get(3)?,
            project: ProjectId::from_slice(&project)
                .ok_or_else(|| StoreError::Corrupt("mirror project".into()))?,
            agent: row.get(5)?,
            title: row.get(6)?,
            archived: row.get(20)?,
            archive_sig: row.get(21)?,
            mark: match row.get(22)? {
                Some(restricted) => Some(Mark {
                    restricted,
                    web: row.get(23)?,
                }),
                None => None,
            },
            mark_sig: row.get(24)?,
            parent: match row.get::<_, Option<Vec<u8>>>(26)? {
                None => None,
                Some(_) => Some(
                    row.get::<_, Option<Vec<u8>>>(25)?
                        .as_deref()
                        .map(chat_id)
                        .transpose()?,
                ),
            },
            parent_sig: row.get(26)?,
            status: ChatStatus::parse(&status)?,
            mode: Mode::parse(&mode)
                .ok_or_else(|| StoreError::Corrupt(format!("mirror mode {mode:?}")))?,
            created_ms: row.get::<_, i64>(9)? as u64,
            updated_ms: row.get::<_, i64>(10)? as u64,
            rev: row.get::<_, i64>(11)? as u64,
            rows: row.get::<_, i64>(12)? as u64,
            branch: row.get(14)?,
            continued_from: link(row.get(15)?, row.get(16)?),
            proof: Proof {
                cert: row.get(17)?,
                sig: row.get(18)?,
                handovers: row.get(19)?,
            },
        },
        local_rev: row.get::<_, i64>(13)? as u64,
        before_marks: row.get(27)?,
    })
}

/// The mirror of `chat`, if this device holds one.
pub fn get(conn: &Connection, chat: ChatId) -> Result<Option<Mirror>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {MIRROR_COLUMNS}, before_marks FROM mirrors WHERE id = ?1"
    ))?;
    let mut rows = statement.query(params![chat.as_bytes().as_slice()])?;
    match rows.next()? {
        Some(row) => Ok(Some(mirror(row)?)),
        None => Ok(None),
    }
}

/// Every mirror held here, most recently active first.
pub fn list(conn: &Connection) -> Result<Vec<Mirror>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {MIRROR_COLUMNS}, before_marks FROM mirrors ORDER BY updated_ms DESC, id DESC"
    ))?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(mirror(row)?);
    }
    Ok(out)
}

/// Heads of this device's own chats. `branch` gives a project's current
/// branch, for git projects.
pub fn own_heads(
    conn: &Connection,
    owner: &str,
    owner_name: &str,
    branch: &dyn Fn(ChatId, ProjectId) -> Option<String>,
) -> Result<Vec<Head>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {}, hops, continued_from, continued_owner, handovers FROM chats \
         WHERE arriving IS NULL ORDER BY id",
        chats::COLUMNS
    ))?;
    let mut rows = statement.query([])?;
    let mut heads = Vec::new();
    while let Some(row) = rows.next()? {
        let record = chats::record(row)?;
        heads.push(Head {
            chat: record.id,
            owner: owner.to_owned(),
            owner_name: owner_name.to_owned(),
            hops: row.get("hops")?,
            project: record.project,
            agent: record.agent,
            title: record.title,
            archived: Some(record.archived),
            archive_sig: None,
            mark: Some(record.mark),
            mark_sig: None,
            parent: Some(record.parent.map(|parent| parent.chat)),
            parent_sig: None,
            status: record.status,
            mode: record.mode,
            created_ms: record.created_ms,
            updated_ms: record.updated_ms,
            rev: record.rev,
            rows: record.rows,
            branch: branch(record.id, record.project),
            continued_from: link(row.get("continued_from")?, row.get("continued_owner")?),
            proof: Proof {
                handovers: row
                    .get::<_, Option<String>>("handovers")?
                    .unwrap_or_else(|| "[]".into()),
                ..Proof::default()
            },
        });
    }
    Ok(heads)
}

const TOMBSTONE_COLUMNS: &str = "id, owner, hops, deleted_ms, cert, sig, handovers";

fn tombstone(row: &rusqlite::Row<'_>) -> Result<Tombstone, StoreError> {
    let owner: String = row.get(1)?;
    Ok(Tombstone {
        chat: chat_id(&row.get::<_, Vec<u8>>(0)?)?,
        owner: (!owner.is_empty()).then_some(owner),
        hops: row.get(2)?,
        deleted_ms: row.get::<_, i64>(3)? as u64,
        proof: Proof {
            cert: row.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default(),
            sig: row.get::<_, Option<Vec<u8>>>(5)?.unwrap_or_default(),
            handovers: row.get(6)?,
        },
    })
}

/// Every tombstone, by chat.
pub fn tombstones(conn: &Connection) -> Result<Vec<Tombstone>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {TOMBSTONE_COLUMNS} FROM chat_tombstones ORDER BY id, owner, hops"
    ))?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(tombstone(row)?);
    }
    Ok(out)
}

/// The tombstones of one chat.
pub fn tombstones_of(conn: &Connection, chat: ChatId) -> Result<Vec<Tombstone>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {TOMBSTONE_COLUMNS} FROM chat_tombstones WHERE id = ?1"
    ))?;
    let mut rows = statement.query(params![chat.as_bytes().as_slice()])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(tombstone(row)?);
    }
    Ok(out)
}

/// Whether any tombstone of `chat` is kept here.
pub fn is_deleted(conn: &Connection, chat: ChatId) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM chat_tombstones WHERE id = ?1",
            params![chat.as_bytes().as_slice()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Whether this device has the chat as its own, arriving ones included.
pub fn owns(conn: &Connection, chat: ChatId) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM chats WHERE id = ?1",
            params![chat.as_bytes().as_slice()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// What to do about `head`, announced by another device. The caller has
/// checked its proof and that no tombstone buries it.
pub fn plan(conn: &Connection, head: &Head) -> Result<Plan, StoreError> {
    if owns(conn, head.chat)? {
        return Ok(Plan::Ignore);
    }
    let Some(held) = get(conn, head.chat)? else {
        return Ok(Plan::Rows { since: 0 });
    };
    let before_marks = held.before_marks;
    let held = held.head;
    // Another owner at the same hops is no Move: keep the copy held.
    if head.key() <= held.key() || (head.hops == held.hops && head.owner != held.owner) {
        return Ok(Plan::Ignore);
    }
    if head.hops != held.hops {
        return Ok(Plan::Rows { since: 0 });
    }
    // Rows that come in pages are stored before their head. Those of a chat
    // restricted since wait for it, so none is here without the mark.
    if (held.mark != head.mark || before_marks) && head.rev > held.rev {
        return Ok(Plan::Rows { since: 0 });
    }
    if head.rev > held.rev {
        return Ok(Plan::Rows { since: held.rev });
    }
    Ok(Plan::Head)
}

/// Stores rows of `head` that are newer than the copies held here, and
/// with `complete` (every row changed up to `head.rev` arrived) the head
/// itself. A head with more hops than the held one replaces it entirely.
/// Returns whether anything changed.
pub fn apply(
    ctx: &mut WriteCtx<'_>,
    head: &Head,
    rows: &[MirrorRow],
    complete: bool,
) -> Result<bool, StoreError> {
    if owns(ctx.conn(), head.chat)? {
        return Ok(false);
    }
    let key = head.chat.as_bytes().as_slice().to_vec();
    let held = get(ctx.conn(), head.chat)?;
    let replaced = held.as_ref().is_some_and(|m| m.head.hops < head.hops);
    if held.as_ref().is_some_and(|m| m.head.hops > head.hops) {
        return Ok(false);
    }
    if replaced {
        ctx.conn()
            .execute("DELETE FROM mirror_rows WHERE chat = ?1", [&key])?;
    }
    let local_rev = held.as_ref().map_or(0, |m| m.local_rev) + 1;
    let mut changed = replaced;
    {
        let mut upsert = ctx.conn().prepare_cached(
            "INSERT INTO mirror_rows (chat, seq, owner_rev, rev, row, sig) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (chat, seq) DO UPDATE SET owner_rev = excluded.owner_rev, \
             rev = excluded.rev, row = excluded.row, sig = excluded.sig \
             WHERE excluded.owner_rev > owner_rev",
        )?;
        for row in rows {
            if row.seq == 0 || row.seq > head.rows {
                return Err(StoreError::Corrupt(format!(
                    "mirror row {} outside 1..={}",
                    row.seq, head.rows
                )));
            }
            changed |= upsert.execute(params![
                key,
                row.seq as i64,
                row.owner_rev as i64,
                local_rev as i64,
                row.json,
                row.sig
            ])? > 0;
        }
    }
    let held_key = held.as_ref().map(|m| m.head.key());
    let newer_head = replaced || held_key.is_none_or(|k| head.key() > k);
    if complete && newer_head {
        // A head is complete only with every row it counts.
        let present: i64 = ctx.conn().query_row(
            "SELECT COUNT(*) FROM mirror_rows WHERE chat = ?1 AND seq <= ?2",
            params![key, head.rows as i64],
            |row| row.get(0),
        )?;
        if present as u64 != head.rows {
            return Err(StoreError::Corrupt(format!(
                "mirror has {present} of {} rows",
                head.rows
            )));
        }
        // Rows stored by earlier, incomplete pages carry a newer local
        // revision than the held head: the head covers them now, so open
        // screens see them.
        let newest_row: i64 = ctx.conn().query_row(
            "SELECT COALESCE(MAX(rev), 0) FROM mirror_rows WHERE chat = ?1",
            [&key],
            |row| row.get(0),
        )?;
        let rev = (newest_row as u64).max(if changed { local_rev } else { local_rev - 1 });
        let (from, from_owner) = match &head.continued_from {
            Some((chat, owner)) => (Some(chat.as_bytes().to_vec()), Some(owner.clone())),
            None => (None, None),
        };
        ctx.conn().execute(
            &format!(
                "INSERT OR REPLACE INTO mirrors ({MIRROR_COLUMNS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
                 ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27)"
            ),
            params![
                key,
                head.owner,
                head.owner_name,
                head.hops,
                head.project.as_bytes().as_slice(),
                head.agent,
                head.title,
                head.status.as_str(),
                head.mode.as_str(),
                head.created_ms as i64,
                head.updated_ms as i64,
                head.rev as i64,
                head.rows as i64,
                rev as i64,
                head.branch,
                from,
                from_owner,
                head.proof.cert,
                head.proof.sig,
                head.proof.handovers,
                head.archived,
                head.archive_sig,
                head.mark.map(|mark| mark.restricted),
                head.mark.and_then(|mark| mark.web),
                head.mark_sig,
                head.parent.flatten().map(|chat| chat.as_bytes().to_vec()),
                head.parent_sig,
            ],
        )?;
        changed = true;
    }
    if changed {
        ctx.changed(Change::Chats);
        ctx.changed(Change::Chat(head.chat));
    }
    Ok(changed)
}

/// Rows of this device's own chat changed after the owner's revision
/// `since`, from `after_seq` on, at most `limit`, in order.
pub fn own_rows_since(
    conn: &Connection,
    chat: ChatId,
    since: u64,
    after_seq: u64,
    limit: usize,
) -> Result<Vec<MirrorRow>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT seq, rev, row FROM transcript WHERE chat = ?1 AND rev > ?2 AND seq > ?3 \
         ORDER BY seq LIMIT ?4",
    )?;
    let rows = statement.query_map(
        params![
            chat.as_bytes().as_slice(),
            since as i64,
            after_seq as i64,
            limit as i64
        ],
        |row| {
            Ok(MirrorRow {
                seq: row.get::<_, i64>(0)? as u64,
                owner_rev: row.get::<_, i64>(1)? as u64,
                json: row.get(2)?,
                sig: Vec::new(),
            })
        },
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Rows of a mirror held here whose owner revision is above `since`, from
/// `after_seq` on and within its complete head, at most `limit`.
pub fn mirror_rows_since(
    conn: &Connection,
    chat: ChatId,
    since: u64,
    after_seq: u64,
    limit: usize,
) -> Result<Vec<MirrorRow>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT r.seq, r.owner_rev, r.row, r.sig FROM mirror_rows r \
         JOIN mirrors m ON m.id = r.chat \
         WHERE r.chat = ?1 AND r.owner_rev > ?2 AND r.seq > ?3 AND r.seq <= m.rows ORDER BY r.seq LIMIT ?4",
    )?;
    let rows = statement.query_map(
        params![
            chat.as_bytes().as_slice(),
            since as i64,
            after_seq as i64,
            limit as i64
        ],
        |row| {
            Ok(MirrorRow {
                seq: row.get::<_, i64>(0)? as u64,
                owner_rev: row.get::<_, i64>(1)? as u64,
                json: row.get(2)?,
                sig: row.get(3)?,
            })
        },
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Rows `first..=last` of a mirror.
pub fn range(
    conn: &Connection,
    chat: ChatId,
    first: u64,
    last: u64,
) -> Result<Vec<StoredRow>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT seq, rev, row FROM mirror_rows WHERE chat = ?1 AND seq BETWEEN ?2 AND ?3 \
         ORDER BY seq",
    )?;
    stored(statement.query(params![
        chat.as_bytes().as_slice(),
        first as i64,
        last as i64
    ])?)
}

/// Rows of a mirror in `first..=last` that changed here after `rev`.
pub fn changed_since(
    conn: &Connection,
    chat: ChatId,
    rev: u64,
    first: u64,
    last: u64,
) -> Result<Vec<StoredRow>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT seq, rev, row FROM mirror_rows WHERE chat = ?1 AND rev > ?2 \
         AND seq BETWEEN ?3 AND ?4 ORDER BY seq",
    )?;
    stored(statement.query(params![
        chat.as_bytes().as_slice(),
        rev as i64,
        first as i64,
        last as i64
    ])?)
}

fn stored(mut rows: rusqlite::Rows<'_>) -> Result<Vec<StoredRow>, StoreError> {
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(StoredRow {
            seq: row.get::<_, i64>(0)? as u64,
            rev: row.get::<_, i64>(1)? as u64,
            json: row.get(2)?,
        });
    }
    Ok(out)
}

/// Keeps another device's tombstone, whose proof the caller checked, and
/// with `drop_held` removes the mirror it buries. Never touches a chat of
/// this device's own. Returns whether anything changed.
pub fn bury(ctx: &mut WriteCtx<'_>, tomb: &Tombstone, drop_held: bool) -> Result<bool, StoreError> {
    if owns(ctx.conn(), tomb.chat)? {
        return Ok(false);
    }
    let Some(owner) = tomb.owner.as_deref().filter(|o| !o.is_empty()) else {
        return Ok(false);
    };
    let added = ctx.conn().execute(
        &format!(
            "INSERT OR IGNORE INTO chat_tombstones ({TOMBSTONE_COLUMNS}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
        ),
        params![
            tomb.chat.as_bytes().as_slice(),
            owner,
            tomb.hops,
            tomb.deleted_ms as i64,
            tomb.proof.cert,
            tomb.proof.sig,
            tomb.proof.handovers,
        ],
    )?;
    let removed = drop_held && drop_mirror(ctx, tomb.chat)?;
    Ok(added > 0 || removed)
}

/// Removes the mirror of `chat` (the project's mirror setting excludes
/// this device, or the chat is this device's own now). Returns whether
/// there was one.
pub fn drop_mirror(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<bool, StoreError> {
    let key = chat.as_bytes().as_slice().to_vec();
    ctx.conn()
        .execute("DELETE FROM mirror_rows WHERE chat = ?1", [&key])?;
    let removed = ctx
        .conn()
        .execute("DELETE FROM mirrors WHERE id = ?1", [&key])?
        > 0;
    if removed {
        ctx.changed(Change::Chats);
        ctx.changed(Change::Chat(chat));
    }
    Ok(removed)
}

/// Deletes this device's own chat and leaves a tombstone. The caller
/// checks that no turn runs.
pub fn delete_own(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    crate::subchats::report_end(
        ctx,
        chat,
        aitvaras_model::conversation::Outcome::Deleted,
        None,
    )?;
    crate::subchats::close_asks(ctx, chat, None)?;
    crate::conversation::close(ctx, chat, crate::conversation::End::Deleted)?;
    crate::subchats::orphan_all(ctx, chat)?;
    let Some((hops, _)) = own_links(ctx.conn(), chat)? else {
        return Err(StoreError::NotFound("chat"));
    };
    let handovers = own_handovers(ctx.conn(), chat)?;
    let key = chat.as_bytes().as_slice().to_vec();
    let now = ctx.now_ms() as i64;
    ctx.conn()
        .execute("DELETE FROM transcript WHERE chat = ?1", [&key])?;
    ctx.conn()
        .execute("DELETE FROM chats WHERE id = ?1", [&key])?;
    crate::turns::discard(ctx, &key)?;
    crate::drafts::forget(ctx, crate::drafts::Place::Chat(chat))?;
    ctx.conn().execute(
        "INSERT OR IGNORE INTO chat_tombstones (id, owner, hops, deleted_ms, handovers) \
         VALUES (?1, '', ?2, ?3, ?4)",
        params![key, hops, now, handovers],
    )?;
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// Hands every chat and deletion of this device's own over to its new key
/// (`devices::replace_key`): one more change of owners, with the handovers
/// `hand_over` signs for it. Arriving chats aren't this device's yet.
pub(crate) fn hand_over_own(
    ctx: &mut WriteCtx<'_>,
    hand_over: &mut dyn FnMut(ChatId, u32, &str) -> Option<String>,
) -> Result<(), StoreError> {
    for (select, update) in [
        (
            "SELECT id, hops, handovers FROM chats WHERE arriving IS NULL",
            "UPDATE chats SET hops = ?2 + 1, handovers = ?3 WHERE id = ?1 AND hops = ?2",
        ),
        // The latest first: one chat's deletions stay apart.
        (
            "SELECT id, hops, handovers FROM chat_tombstones WHERE owner = '' \
             ORDER BY hops DESC",
            "UPDATE OR IGNORE chat_tombstones SET hops = ?2 + 1, handovers = ?3 \
             WHERE id = ?1 AND owner = '' AND hops = ?2",
        ),
    ] {
        let own: Vec<(Vec<u8>, u32, Option<String>)> = ctx
            .conn()
            .prepare_cached(select)?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        for (key, hops, held) in own {
            let held = held.as_deref().unwrap_or("[]");
            if let Some(handovers) = hand_over(chat_id(&key)?, hops, held) {
                ctx.conn().execute(update, params![key, hops, handovers])?;
            }
        }
    }
    ctx.changed(Change::Chats);
    Ok(())
}

/// Sets how often a chat of this device's own changed owners.
pub fn set_hops(ctx: &mut WriteCtx<'_>, chat: ChatId, hops: u32) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET hops = ?2 WHERE id = ?1",
        params![chat.as_bytes().as_slice(), hops],
    )?;
    ctx.changed(Change::Chats);
    Ok(())
}

/// How often a chat of this device's own changed owners, and the chat it
/// continues.
pub fn own_links(
    conn: &Connection,
    chat: ChatId,
) -> Result<Option<(u32, Option<Link>)>, StoreError> {
    conn.query_row(
        "SELECT hops, continued_from, continued_owner FROM chats WHERE id = ?1",
        params![chat.as_bytes().as_slice()],
        |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, Option<Vec<u8>>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )
    .optional()?
    .map(|(hops, from, owner)| Ok((hops, link(from, owner))))
    .transpose()
}

/// The handovers (JSON) of a chat of this device's own: `[]` when it
/// never moved.
pub fn own_handovers(conn: &Connection, chat: ChatId) -> Result<String, StoreError> {
    Ok(conn
        .query_row(
            "SELECT handovers FROM chats WHERE id = ?1",
            params![chat.as_bytes().as_slice()],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .unwrap_or_else(|| "[]".into()))
}

/// Sets the handovers (JSON) of a chat of this device's own.
pub fn set_own_handovers(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    handovers: &str,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET handovers = ?2 WHERE id = ?1",
        params![chat.as_bytes().as_slice(), handovers],
    )?;
    Ok(())
}

/// Marks a chat of this device's own as continuing `from` (owned by
/// `owner`).
pub fn set_continued_from(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    from: Option<(ChatId, &str)>,
) -> Result<(), StoreError> {
    let (bytes, owner) = match from {
        Some((from, owner)) => (Some(from.as_bytes().to_vec()), Some(owner.to_owned())),
        None => (None, None),
    };
    ctx.conn().execute(
        "UPDATE chats SET continued_from = ?2, continued_owner = ?3 WHERE id = ?1",
        params![chat.as_bytes().as_slice(), bytes, owner],
    )?;
    ctx.changed(Change::Chats);
    Ok(())
}

/// Chats, here or mirrored, that continue `chat`, with their owners
/// (`None` for this device).
pub fn continued_as(
    conn: &Connection,
    chat: ChatId,
) -> Result<Vec<(ChatId, Option<String>)>, StoreError> {
    let key = chat.as_bytes().as_slice();
    let mut out = Vec::new();
    let mut own =
        conn.prepare_cached("SELECT id FROM chats WHERE continued_from = ?1 AND arriving IS NULL")?;
    for id in own.query_map([key], |row| row.get::<_, Vec<u8>>(0))? {
        out.push((chat_id(&id?)?, None));
    }
    let mut mirrored =
        conn.prepare_cached("SELECT id, owner FROM mirrors WHERE continued_from = ?1")?;
    for row in mirrored.query_map([key], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
    })? {
        let (id, owner) = row?;
        out.push((chat_id(&id)?, Some(owner)));
    }
    Ok(out)
}

/// Sets the note the agent gets with its next turn (a catch-up).
pub fn set_catch_up(ctx: &mut WriteCtx<'_>, chat: ChatId, note: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET catch_up = ?2 WHERE id = ?1",
        params![chat.as_bytes().as_slice(), note],
    )?;
    Ok(())
}
