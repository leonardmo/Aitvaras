//! The files the user's devices send each other (D51): what waits here for
//! another device, and what arrived. This device only, never synced. The
//! files themselves are in Aitvaras's state folder.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::devices::{self, Standing};
use crate::ops::uuid_from;
use crate::{Change, StoreError, WriteCtx};

/// Why a file can't arrive. It isn't sent again by itself then.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileProblem {
    /// "Receive files" is off there.
    NotTaken,
    NoSpace,
    /// Too many files of this device wait there to be opened.
    TooMany,
    /// That device doesn't know files yet. The one problem that is tried
    /// again by itself.
    NeedsUpdate,
    /// The copy here is gone or changed.
    Broken,
}

impl FileProblem {
    fn stored(self) -> &'static str {
        match self {
            FileProblem::NotTaken => "notTaken",
            FileProblem::NoSpace => "noSpace",
            FileProblem::TooMany => "tooMany",
            FileProblem::NeedsUpdate => "needsUpdate",
            FileProblem::Broken => "broken",
        }
    }

    fn read(text: &str) -> Self {
        match text {
            "notTaken" => FileProblem::NotTaken,
            "noSpace" => FileProblem::NoSpace,
            "tooMany" => FileProblem::TooMany,
            "needsUpdate" => FileProblem::NeedsUpdate,
            _ => FileProblem::Broken,
        }
    }
}

/// What both sides know about a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFacts {
    pub id: Uuid,
    /// The other device's mesh ID (hex): where it goes, or came from.
    pub device: String,
    pub name: String,
    pub bytes: u64,
    /// The sender's words about it.
    pub note: Option<String>,
    /// The chat and agent that sent it; neither when the user did.
    pub chat_title: Option<String>,
    pub agent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentFile {
    pub file: FileFacts,
    pub sha256: String,
    pub created_ms: u64,
    pub problem: Option<FileProblem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceivedFile {
    pub file: FileFacts,
    /// What the device was called when it arrived.
    pub device_name: String,
    pub received_ms: u64,
    pub opened: bool,
}

const SENT: &str = "SELECT id, device, name, bytes, note, chat_title, agent, \
     sha256, created_ms, problem FROM sent_files";
const RECEIVED: &str = "SELECT id, device, name, bytes, note, chat_title, agent, \
     device_name, received_ms, opened FROM received_files";

fn facts(row: &Row<'_>) -> Result<FileFacts, StoreError> {
    Ok(FileFacts {
        id: uuid_from(&row.get::<_, Vec<u8>>(0)?)?,
        device: row.get(1)?,
        name: row.get(2)?,
        bytes: number(row.get(3)?),
        note: row.get(4)?,
        chat_title: row.get(5)?,
        agent: row.get(6)?,
    })
}

fn number(stored: i64) -> u64 {
    u64::try_from(stored).unwrap_or(0)
}

fn sent_row(row: &Row<'_>) -> Result<SentFile, StoreError> {
    Ok(SentFile {
        file: facts(row)?,
        sha256: row.get(7)?,
        created_ms: number(row.get(8)?),
        problem: row
            .get::<_, Option<String>>(9)?
            .map(|text| FileProblem::read(&text)),
    })
}

/// What waits here, oldest first.
pub fn sent(conn: &Connection) -> Result<Vec<SentFile>, StoreError> {
    let mut statement = conn.prepare_cached(&format!("{SENT} ORDER BY created_ms, rowid"))?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(sent_row(row)?);
    }
    Ok(out)
}

pub fn sent_one(conn: &Connection, id: Uuid) -> Result<Option<SentFile>, StoreError> {
    let mut statement = conn.prepare_cached(&format!("{SENT} WHERE id = ?1"))?;
    let mut rows = statement.query([id.as_bytes().as_slice()])?;
    rows.next()?.map(sent_row).transpose()
}

/// What arrived here and wasn't deleted, newest first.
pub fn received(conn: &Connection) -> Result<Vec<ReceivedFile>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "{RECEIVED} WHERE deleted = 0 ORDER BY received_ms DESC, rowid DESC"
    ))?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(ReceivedFile {
            file: facts(row)?,
            device_name: row.get(7)?,
            received_ms: number(row.get(8)?),
            opened: row.get(9)?,
        });
    }
    Ok(out)
}

/// Whether the file arrived before, also when it was deleted since.
pub fn has_received(conn: &Connection, device: &str, id: Uuid) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM received_files WHERE device = ?1 AND id = ?2")?
        .exists(params![device, id.as_bytes().as_slice()])?)
}

/// How many files of `device` nobody opened yet.
pub fn unopened_from(conn: &Connection, device: &str) -> Result<u32, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT count(*) FROM received_files WHERE device = ?1 AND opened = 0 AND deleted = 0",
        )?
        .query_row([device], |row| row.get(0))?)
}

/// How many files of one device can wait to be opened, and how many can wait
/// on a device to be sent to one other.
pub const MAX_WAITING: u32 = 50;

/// Puts a file in line for its device, which must be one of the user's.
/// False when too many wait for it.
pub fn add_sent(
    ctx: &mut WriteCtx<'_>,
    file: &FileFacts,
    sha256: &str,
) -> Result<bool, StoreError> {
    if devices::standing(ctx.conn(), &file.device)? != Standing::Paired {
        return Err(StoreError::NotFound("device"));
    }
    let waiting: u32 = ctx
        .conn()
        .prepare_cached("SELECT count(*) FROM sent_files WHERE device = ?1")?
        .query_row([&file.device], |row| row.get(0))?;
    if waiting >= MAX_WAITING {
        return Ok(false);
    }
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "INSERT INTO sent_files \
         (id, device, name, bytes, sha256, note, chat_title, agent, created_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            file.id.as_bytes().as_slice(),
            file.device,
            file.name,
            file.bytes as i64,
            sha256,
            file.note,
            file.chat_title,
            file.agent,
            now,
        ],
    )?;
    ctx.changed(Change::Files);
    Ok(true)
}

/// Says why a file can't arrive, or with `None` that it may be tried again.
/// False when it isn't there any more.
pub fn set_problem(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    problem: Option<FileProblem>,
) -> Result<bool, StoreError> {
    let changed = ctx.conn().execute(
        "UPDATE sent_files SET problem = ?2 WHERE id = ?1",
        params![id.as_bytes().as_slice(), problem.map(FileProblem::stored)],
    )?;
    ctx.changed(Change::Files);
    Ok(changed == 1)
}

/// It arrived, or the user deleted it. False when it wasn't there.
pub fn remove_sent(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<bool, StoreError> {
    let removed = ctx.conn().execute(
        "DELETE FROM sent_files WHERE id = ?1",
        [id.as_bytes().as_slice()],
    )?;
    ctx.changed(Change::Files);
    Ok(removed == 1)
}

/// Removes what waits for devices that are none of the user's any more.
pub fn drop_unpaired(ctx: &mut WriteCtx<'_>) -> Result<Vec<Uuid>, StoreError> {
    let mut gone = Vec::new();
    for waiting in sent(ctx.conn())? {
        if devices::standing(ctx.conn(), &waiting.file.device)? != Standing::Paired {
            remove_sent(ctx, waiting.file.id)?;
            gone.push(waiting.file.id);
        }
    }
    Ok(gone)
}

/// Notes a file that is whole and in its place. Only from a device that is
/// one of the user's at that moment. False when it arrived before.
pub fn add_received(
    ctx: &mut WriteCtx<'_>,
    file: &FileFacts,
    device_name: &str,
) -> Result<bool, StoreError> {
    if devices::standing(ctx.conn(), &file.device)? != Standing::Paired {
        return Err(StoreError::NotFound("device"));
    }
    let now = ctx.now_ms() as i64;
    let added = ctx.conn().execute(
        "INSERT OR IGNORE INTO received_files \
         (device, id, device_name, name, bytes, note, chat_title, agent, received_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            file.device,
            file.id.as_bytes().as_slice(),
            device_name,
            file.name,
            file.bytes as i64,
            file.note,
            file.chat_title,
            file.agent,
            now,
        ],
    )?;
    ctx.changed(Change::Files);
    Ok(added == 1)
}

pub fn set_opened(ctx: &mut WriteCtx<'_>, device: &str, id: Uuid) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE received_files SET opened = 1 WHERE device = ?1 AND id = ?2",
        params![device, id.as_bytes().as_slice()],
    )?;
    ctx.changed(Change::Files);
    Ok(())
}

/// Only its ID stays. False when it wasn't there.
pub fn delete_received(ctx: &mut WriteCtx<'_>, device: &str, id: Uuid) -> Result<bool, StoreError> {
    let deleted = ctx.conn().execute(
        "UPDATE received_files SET deleted = 1, name = '', note = NULL, chat_title = NULL, \
         agent = NULL, device_name = '' WHERE device = ?1 AND id = ?2 AND deleted = 0",
        params![device, id.as_bytes().as_slice()],
    )?;
    ctx.changed(Change::Files);
    Ok(deleted == 1)
}

/// The device a received file came from, by the file's ID.
pub fn received_one(
    conn: &Connection,
    device: &str,
    id: Uuid,
) -> Result<Option<ReceivedFile>, StoreError> {
    let found = conn
        .prepare_cached(&format!(
            "{RECEIVED} WHERE device = ?1 AND id = ?2 AND deleted = 0"
        ))?
        .query_row(params![device, id.as_bytes().as_slice()], |row| {
            Ok(facts(row).map(|file| (file, row.get(7), row.get(8), row.get(9))))
        })
        .optional()?;
    let Some(found) = found else {
        return Ok(None);
    };
    let (file, device_name, received_ms, opened) = found?;
    Ok(Some(ReceivedFile {
        file,
        device_name: device_name?,
        received_ms: number(received_ms?),
        opened: opened?,
    }))
}
