//! Memories (D20, docs/features/memory-and-knowledge.md): short texts that
//! are general or belong to one project, replicated in the op log.
//!
//! A memory is an entity of kind [`EntityKind::Memory`], one register per
//! field. Every change also writes the field `change`: who did what, and
//! the fields' values before. Those ops are the memory's history, and what
//! Undo goes back to.
//!
//! **Erasing** writes the field `erased`, here and on each device that
//! receives it. "Delete permanently" removes every other op and register of
//! the memory, which then takes no op at all ([`refuses`]). The trash's end
//! names the trashing it acts on and removes the text (with its history)
//! that wasn't written again by a later restore. Either way a device that
//! was offline can't bring erased text back.
//!
//! **Sensitive** memories don't exist for agents on cloud models: every
//! lookup for an agent goes through an [`Access`], which decides what
//! exists before anything is searched, compared or counted.

use std::collections::{BTreeSet, HashSet};

use aitvaras_model::ProjectId;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::StoreError;
use crate::ops::{EntityKind, Fields, Op, entities, field, field_value, read_ops, uuid_from};
use crate::store::WriteCtx;

/// Active memories kept in one scope; beyond that, the one unused for
/// longest is archived.
pub const MAX_ACTIVE: usize = 50;
/// Characters of always-known memories in one scope.
pub const MAX_ALWAYS_KNOWN: usize = 2_000;
pub const MAX_TITLE: usize = 80;
pub const MAX_TEXT: usize = 600;
/// How long a memory stays in the trash.
pub const TRASH_DAYS: u64 = 30;
/// Agents ask after this many trashed memories in one chat, and again after
/// each further lot.
pub const TRASHED_BEFORE_ASKING: usize = 10;

const DAY_MS: u64 = 86_400_000;
/// Set while erased text may still be in the write-ahead log.
const ERASING: &str = "memoryErasing";

const RECORD: &str = "record";
/// The only record kind yet. Episodes, profiles and entities come later;
/// this version keeps and passes on kinds it doesn't know, unshown.
const MEMORY: &str = "memory";
const CONTENT: &str = "content";
const SCOPE: &str = "scope";
const SOURCE: &str = "source";
const STATE: &str = "state";
const ALWAYS_KNOWN: &str = "alwaysKnown";
const SENSITIVE: &str = "sensitive";
const END_MS: &str = "endMs";
const USED_MS: &str = "usedMs";
const CHANGE: &str = "change";
const ERASED: &str = "erased";
/// The fields that never hold a memory's text. Any other, also one this
/// version doesn't know, counts as text.
const NO_TEXT: [&str; 9] = [
    RECORD,
    field::CREATED_MS,
    SCOPE,
    SOURCE,
    STATE,
    ALWAYS_KNOWN,
    SENSITIVE,
    END_MS,
    USED_MS,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum State {
    #[default]
    Active,
    Archived,
    Trashed {
        at_ms: u64,
    },
}

/// Who changed a memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Actor {
    User,
    /// The agent (`claude`) in a chat (its ID).
    Agent {
        agent: String,
        chat: String,
    },
    /// Aitvaras itself: the cap, a passed end date, a deleted project.
    Cleanup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum What {
    Saved,
    Changed,
    Archived,
    Trashed,
    Restored,
    Undone,
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Memory {
    pub id: Uuid,
    pub title: String,
    pub text: String,
    /// [`ProjectId::GENERAL`] for a general memory.
    pub scope: ProjectId,
    /// Who saved it first.
    pub source: Actor,
    pub created_ms: u64,
    pub changed_ms: u64,
    /// The day it was last found or restored.
    pub used_ms: Option<u64>,
    /// When it goes to the trash by itself.
    pub end_ms: Option<u64>,
    pub state: State,
    pub always_known: bool,
    pub sensitive: bool,
    /// Its latest change, the only one Undo takes back.
    pub last_change: Uuid,
}

impl Memory {
    fn last_used(&self) -> u64 {
        self.used_ms.unwrap_or(0).max(self.changed_ms)
    }

    fn size(&self) -> usize {
        self.title.chars().count() + self.text.chars().count()
    }
}

/// One entry of a memory's history.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: Uuid,
    pub memory: Uuid,
    pub what: What,
    pub by: Actor,
    pub at_ms: u64,
    /// The device it happened on, as in [`crate::Store::device_hex`].
    pub device: String,
    /// The changed fields' earlier values.
    pub before: Map<String, Value>,
    /// Which change a user took back, even if a concurrent change sorts between them.
    pub undo_of: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredChange {
    id: Uuid,
    what: What,
    by: Actor,
    at_ms: u64,
    before: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    undo_of: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Content {
    title: String,
    text: String,
}

/// What an agent may see: one project's memories and the general ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    pub project: ProjectId,
    /// The agent's model runs on the user's devices, so it may see
    /// sensitive memories.
    pub local: bool,
}

impl Access {
    pub fn allows(&self, memory: &Memory) -> bool {
        (self.local || !memory.sensitive)
            && (memory.scope == ProjectId::GENERAL || memory.scope == self.project)
            && !matches!(memory.state, State::Trashed { .. })
    }
}

/// Who makes a change, and for an agent, what it may touch.
#[derive(Clone, Debug)]
pub struct By {
    pub actor: Actor,
    /// `None` for the user.
    pub access: Option<Access>,
}

impl By {
    pub fn user() -> Self {
        By {
            actor: Actor::User,
            access: None,
        }
    }

    fn cleanup() -> Self {
        By {
            actor: Actor::Cleanup,
            access: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NewMemory {
    pub title: String,
    pub text: String,
    pub scope: ProjectId,
    pub always_known: bool,
    pub sensitive: bool,
    pub end_ms: Option<u64>,
}

/// The fields an edit sets; `None` leaves one as it is.
#[derive(Clone, Debug, Default)]
pub struct Edit {
    pub title: Option<String>,
    pub text: Option<String>,
    pub scope: Option<ProjectId>,
    pub always_known: Option<bool>,
    pub sensitive: Option<bool>,
    pub end_ms: Option<Option<u64>>,
}

// Replication hooks for `ops`.

/// What was erased of a memory.
enum Erased {
    Nothing,
    /// "Delete permanently": everything, for good.
    Everything,
    /// The trash's end: the text written before this restore, or all of it.
    TextBefore(Option<Written>),
}

/// A write's place in the order of all writes.
type Written = (i64, u32, String);

/// What erasing at the trash's end says: the trashing it acts on, which is
/// when the state was written.
#[derive(Serialize, Deserialize)]
struct Trashing {
    trashing: Written,
}

fn written(op: &Op) -> Result<Written, StoreError> {
    let device = format!("{:032x}", op.ts.device.0);
    Ok((crate::ops::wall(op.ts)?, op.ts.counter, device))
}

/// Depends only on which ops are here, not on their order, so all devices
/// agree.
fn erased(conn: &Connection, id: Uuid) -> Result<Erased, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT value FROM ops WHERE kind = 'memory' AND entity = ?1 AND field = ?2",
    )?;
    let mut rows = statement.query(params![id.as_bytes().as_slice(), ERASED])?;
    let mut last: Option<Written> = None;
    while let Some(row) = rows.next()? {
        let value = row.get::<_, String>(0)?;
        match serde_json::from_str::<Trashing>(&value) {
            Ok(Trashing { trashing }) => last = last.max(Some(trashing)),
            Err(_) => return Ok(Erased::Everything),
        }
    }
    let Some(last) = last else {
        return Ok(Erased::Nothing);
    };
    // A restore writes `record` again, then the text.
    let restored = conn
        .query_row(
            "SELECT wall, counter, lower(hex(device)) AS device FROM (
                 SELECT wall, counter, device, kind, entity, field FROM ops
                 UNION ALL
                 SELECT wall, counter, device, kind, entity, field FROM quarantined_ops)
             WHERE kind = 'memory' AND entity = ?1 AND field = ?2
             AND (wall, counter, lower(hex(device))) > (?3, ?4, ?5)
             ORDER BY wall, counter, device LIMIT 1",
            params![id.as_bytes().as_slice(), RECORD, last.0, last.1, last.2],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    Ok(Erased::TextBefore(restored))
}

/// Whether the op is for a memory, or a text of one, that was erased.
pub(crate) fn refuses(conn: &Connection, op: &Op) -> Result<bool, StoreError> {
    if op.kind != EntityKind::Memory || op.field == ERASED {
        return Ok(false);
    }
    Ok(match erased(conn, op.entity)? {
        Erased::Nothing => false,
        Erased::Everything => true,
        Erased::TextBefore(restored) => {
            !NO_TEXT.contains(&op.field.as_str())
                && match restored {
                    Some(restored) => written(op)? < restored,
                    None => true,
                }
        }
    })
}

/// Whether only the newest op of this field stays: when a memory was last
/// used is no history.
pub(crate) fn only_newest(op: &Op) -> bool {
    op.kind == EntityKind::Memory && op.field == USED_MS
}

pub(crate) fn erases(op: &Op) -> bool {
    op.kind == EntityKind::Memory && op.field == ERASED
}

/// Removes what `op` erases, everywhere but in the write-ahead log.
pub(crate) fn remove_text(conn: &Connection, op: &Op) -> Result<(), StoreError> {
    let id = op.entity.as_bytes().as_slice();
    let no_text = serde_json::to_string(&NO_TEXT)?;
    for table in ["ops", "registers", "quarantined_ops"] {
        match erased(conn, op.entity)? {
            Erased::Nothing => {}
            Erased::Everything => {
                conn.execute(
                    &format!(
                        "DELETE FROM {table}
                         WHERE kind = 'memory' AND entity = ?1 AND field != ?2"
                    ),
                    params![id, ERASED],
                )?;
            }
            Erased::TextBefore(restored) => {
                let (wall, counter, device) =
                    restored.unwrap_or((i64::MAX, u32::MAX, String::new()));
                conn.execute(
                    &format!(
                        "DELETE FROM {table} WHERE kind = 'memory' AND entity = ?1
                         AND field != ?2
                         AND field NOT IN (SELECT value FROM json_each(?3))
                         AND (wall, counter, lower(hex(device))) < (?4, ?5, ?6)"
                    ),
                    params![id, ERASED, no_text, wall, counter, device],
                )?;
            }
        }
    }
    // A restore may already have written newer text. Keep only the
    // keywords that belong to the content surviving this erase.
    replace_keywords(conn, op.entity, &register(conn, op.entity, CONTENT)?)?;
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, x'01')",
        [ERASING],
    )?;
    Ok(())
}

fn state_written(conn: &Connection, id: Uuid) -> Result<Option<Written>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT wall, counter, lower(hex(device)) FROM registers
             WHERE kind = 'memory' AND entity = ?1 AND field = ?2",
            params![id.as_bytes().as_slice(), STATE],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

/// Before a trashed memory's state is restored: writes its text again, so
/// it stays when another device, not knowing, erases that trashing.
fn write_text_again(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<(), StoreError> {
    for name in [RECORD, CONTENT] {
        let value = register(ctx.conn(), id, name)?;
        ctx.local_op(EntityKind::Memory, id, name, value)?;
    }
    Ok(())
}

/// After an erasing commit: empties the write-ahead log, which still holds
/// the text. Best effort; while a reader is busy the mark stays, and the
/// next change of a memory or [`cleanup`] tries again.
pub(crate) fn finish_erasing(conn: &Connection) {
    let marked = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key = ?1)",
        [ERASING],
        |row| row.get::<_, bool>(0),
    );
    if !matches!(marked, Ok(true)) {
        return;
    }
    let busy = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        row.get::<_, bool>(0)
    });
    if matches!(busy, Ok(false)) {
        let _ = conn.execute("DELETE FROM meta WHERE key = ?1", [ERASING]);
    }
}

// Reading.

fn parse<T: serde::de::DeserializeOwned>(fields: &Fields, name: &str) -> Option<T> {
    field_value(fields, name).and_then(|value| T::deserialize(value).ok())
}

/// The memory these fields make, or `None` for one that is erased, only
/// partly here yet, or of a kind this version doesn't know.
fn memory(id: Uuid, fields: &Fields) -> Option<Memory> {
    if parse::<String>(fields, RECORD)? != MEMORY {
        return None;
    }
    let content: Content = parse(fields, CONTENT)?;
    let change: StoredChange = parse(fields, CHANGE)?;
    Some(Memory {
        id,
        title: content.title,
        text: content.text,
        scope: parse::<String>(fields, SCOPE)?.parse().ok()?,
        source: parse(fields, SOURCE)?,
        created_ms: parse(fields, field::CREATED_MS)?,
        changed_ms: change.at_ms,
        used_ms: parse(fields, USED_MS),
        end_ms: parse(fields, END_MS),
        state: parse(fields, STATE).unwrap_or_default(),
        always_known: parse(fields, ALWAYS_KNOWN).unwrap_or_default(),
        // Unreadable counts as sensitive: never shown by mistake.
        sensitive: match field_value(fields, SENSITIVE) {
            None => false,
            Some(value) => value.as_bool().unwrap_or(true),
        },
        last_change: change.id,
    })
}

/// Every memory, newest change first. For the user's own screens.
pub fn all(conn: &Connection) -> Result<Vec<Memory>, StoreError> {
    let mut memories: Vec<Memory> = entities(conn, EntityKind::Memory)?
        .iter()
        .filter_map(|(id, fields)| memory(*id, fields))
        .collect();
    memories.sort_by_key(|m| std::cmp::Reverse((m.changed_ms, m.id)));
    Ok(memories)
}

pub fn get(conn: &Connection, id: Uuid) -> Result<Option<Memory>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT field, value FROM registers
         WHERE kind = 'memory' AND entity = ?1 ORDER BY field",
    )?;
    let rows = statement.query_map([id.as_bytes().as_slice()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let fields = rows
        .map(|row| {
            let (field, json) = row?;
            Ok((field, serde_json::from_str(&json)?))
        })
        .collect::<Result<Fields, StoreError>>()?;
    Ok(memory(id, &fields))
}

/// What exists for an agent.
pub fn visible(conn: &Connection, access: Access) -> Result<Vec<Memory>, StoreError> {
    let mut memories = all(conn)?;
    memories.retain(|memory| access.allows(memory));
    Ok(memories)
}

/// A winning content write changes the per-device keyword index in the
/// same transaction as the register, whether the op was local or received.
pub(crate) fn index_content_op(conn: &Connection, op: &Op) -> Result<(), StoreError> {
    if op.kind == EntityKind::Memory && op.field == CONTENT {
        replace_keywords(conn, op.entity, &op.value)?;
    }
    Ok(())
}

pub(crate) fn backfill_keywords(conn: &Connection) -> Result<(), StoreError> {
    let mut statement =
        conn.prepare("SELECT entity, value FROM registers WHERE kind = 'memory' AND field = ?1")?;
    let mut rows = statement.query([CONTENT])?;
    while let Some(row) = rows.next()? {
        let entity = row.get::<_, Vec<u8>>(0)?;
        let value = row.get::<_, String>(1)?;
        replace_keywords(conn, uuid_from(&entity)?, &serde_json::from_str(&value)?)?;
    }
    Ok(())
}

fn replace_keywords(conn: &Connection, id: Uuid, value: &Value) -> Result<(), StoreError> {
    let key = id.as_bytes().as_slice();
    conn.execute("DELETE FROM memory_keywords WHERE memory = ?1", [key])?;
    let Ok(content) = Content::deserialize(value) else {
        return Ok(());
    };
    let title = words(&content.title);
    let text = words(&content.text);
    let mut insert =
        conn.prepare_cached("INSERT INTO memory_keywords (memory, keyword) VALUES (?1, ?2)")?;
    for word in title.union(&text) {
        insert.execute(params![key, word.as_bytes()])?;
    }
    Ok(())
}

/// Candidate rows for the user's Memory page, newest first. Apply the
/// page's filters and score these candidates before showing them.
pub fn keyword_candidates(conn: &Connection, query: &str) -> Result<Vec<Memory>, StoreError> {
    matching_words(conn, &words(query), true)
}

fn matching_words(
    conn: &Connection,
    wanted: &BTreeSet<String>,
    prefixes: bool,
) -> Result<Vec<Memory>, StoreError> {
    let mut ids = HashSet::new();
    let mut exact = conn.prepare_cached("SELECT memory FROM memory_keywords WHERE keyword = ?1")?;
    let mut prefix = conn.prepare_cached(
        "SELECT memory FROM memory_keywords WHERE keyword >= ?1 AND keyword < ?2",
    )?;
    for word in wanted {
        let lower = word.as_bytes();
        let mut upper = lower.to_vec();
        // 0xff cannot occur in UTF-8. BLOB comparison therefore finds
        // exactly the stored words that start with this UTF-8 prefix.
        upper.push(0xff);
        let mut matches = if prefixes && word.len() >= 3 {
            prefix.query(params![lower, upper])?
        } else {
            exact.query([lower])?
        };
        while let Some(row) = matches.next()? {
            ids.insert(uuid_from(&row.get::<_, Vec<u8>>(0)?)?);
        }
    }

    let mut memories = Vec::new();
    for id in ids {
        if let Some(memory) = get(conn, id)? {
            memories.push(memory);
        }
    }
    memories.sort_by_key(|memory| std::cmp::Reverse((memory.changed_ms, memory.id)));
    Ok(memories)
}

/// The memories matching a keyword search, best first: active ones, or
/// archived ones when no active one matches. Without words, the latest.
pub fn search(
    conn: &Connection,
    access: Access,
    query: &str,
    limit: usize,
) -> Result<Vec<Memory>, StoreError> {
    let wanted = words(query);
    let candidates = if wanted.is_empty() {
        all(conn)?
    } else {
        matching_words(conn, &wanted, true)?
    };
    let mut found: Vec<(usize, Memory)> = candidates
        .into_iter()
        .filter(|memory| access.allows(memory))
        .filter_map(|memory| {
            let score = score(&wanted, &memory);
            (wanted.is_empty() || score > 0).then_some((score, memory))
        })
        .collect();
    if found
        .iter()
        .any(|(_, memory)| memory.state == State::Active)
    {
        found.retain(|(_, memory)| memory.state == State::Active);
    }
    // Stable: equal scores stay newest first.
    found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    found.truncate(limit);
    Ok(found.into_iter().map(|(_, memory)| memory).collect())
}

/// How well a memory matches what the user typed on the Memory page, by
/// the same keywords as [`search`]; 0 when it doesn't match.
pub fn score_for(query: &str, memory: &Memory) -> usize {
    score(&words(query), memory)
}

fn score(wanted: &BTreeSet<String>, memory: &Memory) -> usize {
    let title = words(&memory.title);
    let text = words(&memory.text);
    let hit = |set: &BTreeSet<String>, word: &String| {
        set.contains(word) || (word.len() >= 3 && set.iter().any(|w| w.starts_with(word.as_str())))
    };
    wanted
        .iter()
        .map(|word| {
            if hit(&title, word) {
                12
            } else if hit(&text, word) {
                10
            } else {
                0
            }
        })
        .sum()
}

/// Memories that may say the same, for an agent that just saved `id`.
pub fn similar(conn: &Connection, access: Access, id: Uuid) -> Result<Vec<Memory>, StoreError> {
    let Some(own) = get(conn, id)?.filter(|memory| access.allows(memory)) else {
        return Ok(Vec::new());
    };
    let long = |memory: &Memory| -> BTreeSet<String> {
        words(&format!("{} {}", memory.title, memory.text))
            .into_iter()
            .filter(|word| word.chars().count() > 3)
            .collect()
    };
    let mine = long(&own);
    let mut found: Vec<(usize, Memory)> = matching_words(conn, &mine, false)?
        .into_iter()
        .filter(|memory| memory.id != id && access.allows(memory))
        .filter_map(|memory| {
            let theirs = long(&memory);
            let shared = mine.intersection(&theirs).count();
            let smaller = mine.len().min(theirs.len());
            (shared >= 2 && shared * 5 >= smaller * 2).then_some((shared, memory))
        })
        .collect();
    found.sort_by_key(|(shared, _)| std::cmp::Reverse(*shared));
    found.truncate(3);
    Ok(found.into_iter().map(|(_, memory)| memory).collect())
}

/// The words of a text, lowercase and without accents.
fn words(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.chars().map(plain).collect())
        .collect()
}

fn plain(c: char) -> char {
    match c {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' => 'o',
        'ù'..='ü' => 'u',
        other => other,
    }
}

/// The always-known memories of one scope that `access` may see, oldest
/// first, within the limit. Two devices can exceed it together; then the
/// newest ones wait.
fn known_in(memories: &[Memory], access: Access, scope: ProjectId) -> Vec<Memory> {
    let mut known: Vec<&Memory> = memories
        .iter()
        .filter(|m| m.always_known && m.state == State::Active && m.scope == scope)
        .filter(|m| access.allows(m))
        .collect();
    known.sort_by_key(|m| (m.created_ms, m.id));
    let mut size = 0;
    known
        .into_iter()
        .take_while(|m| {
            size += m.size();
            size <= MAX_ALWAYS_KNOWN
        })
        .cloned()
        .collect()
}

/// The always-known memories for a chat: general ones, then its project's.
pub fn always_known(conn: &Connection, access: Access) -> Result<Vec<Memory>, StoreError> {
    let memories = all(conn)?;
    let mut known = known_in(&memories, access, ProjectId::GENERAL);
    if access.project != ProjectId::GENERAL {
        known.extend(known_in(&memories, access, access.project));
    }
    Ok(known)
}

/// How many memories deleting this project moves to the trash.
pub fn count_in_project(conn: &Connection, project: ProjectId) -> Result<usize, StoreError> {
    Ok(project_trash_targets(conn, project)?.len())
}

/// The exact memories a project deletion moves to the trash, stable across
/// changes to their text or display order.
pub fn project_trash_targets(
    conn: &Connection,
    project: ProjectId,
) -> Result<Vec<Uuid>, StoreError> {
    let mut ids: Vec<_> = all(conn)?
        .into_iter()
        .filter(|m| m.scope == project && !matches!(m.state, State::Trashed { .. }))
        .map(|m| m.id)
        .collect();
    ids.sort_unstable();
    Ok(ids)
}

/// The winning register versions, including any independently synced
/// fields whose history marker has not arrived yet.
#[derive(Debug, PartialEq, Eq)]
pub struct Revision(Vec<(String, i64, i64, Vec<u8>)>);

pub fn revision(conn: &Connection, id: Uuid) -> Result<Revision, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT field, wall, counter, device FROM registers
         WHERE kind = 'memory' AND entity = ?1 ORDER BY field",
    )?;
    let fields = statement
        .query_map([id.as_bytes().as_slice()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok(Revision(fields))
}

/// The latest changes of all memories, or of one (its history), newest
/// first.
pub fn changes(
    conn: &Connection,
    memory: Option<Uuid>,
    limit: usize,
) -> Result<Vec<Entry>, StoreError> {
    let ops = read_ops(
        conn,
        "SELECT id, wall, counter, device, kind, entity, field, value FROM ops
         WHERE kind = 'memory' AND field = ?1 AND (?2 IS NULL OR entity = ?2)
         ORDER BY wall DESC, counter DESC, device DESC LIMIT ?3",
        params![
            CHANGE,
            memory.map(|id| id.as_bytes().to_vec()),
            i64::try_from(limit).unwrap_or(i64::MAX)
        ],
    )?;
    Ok(ops
        .into_iter()
        .filter_map(|op| {
            let change: StoredChange = serde_json::from_value(op.value).ok()?;
            Some(Entry {
                id: change.id,
                memory: op.entity,
                what: change.what,
                by: change.by,
                at_ms: change.at_ms,
                device: format!("{:032x}", op.ts.device.0),
                before: change.before,
                undo_of: change.undo_of,
            })
        })
        .collect())
}

/// How many memories the agents of this chat trashed, or changed the end
/// date of, which trashes them later. From the replicated history, so it holds when
/// the chat moves.
pub fn trashed_in_chat(conn: &Connection, chat: &str) -> Result<usize, StoreError> {
    let count: i64 = conn.query_row(
        "SELECT count(*) FROM ops WHERE kind = 'memory' AND field = ?1
         AND (json_extract(value, '$.what') = 'trashed'
              OR json_type(value, '$.before.endMs') IS NOT NULL)
         AND json_extract(value, '$.by.kind') = 'agent'
         AND json_extract(value, '$.by.chat') = ?2",
        params![CHANGE, chat],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count).unwrap_or(usize::MAX))
}

// Changing.

fn clean(text: &str, what: &str, max: usize) -> Result<String, StoreError> {
    let text: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    let length = text.chars().count();
    if length == 0 {
        return Err(StoreError::Invalid(format!("The {what} is empty.")));
    }
    if length > max {
        return Err(StoreError::Invalid(format!(
            "The {what} has {length} characters; at most {max} fit."
        )));
    }
    Ok(text)
}

fn content(title: &str, text: &str) -> Result<Value, StoreError> {
    Ok(serde_json::to_value(Content {
        title: clean(&title.replace('\n', " "), "title", MAX_TITLE)?,
        text: clean(text, "text", MAX_TEXT)?,
    })?)
}

/// The memory, if it exists for whoever asks. What an agent can't see and
/// what doesn't exist are the same error.
fn reach(conn: &Connection, id: Uuid, by: &By) -> Result<Memory, StoreError> {
    get(conn, id)?
        .filter(|memory| by.access.is_none_or(|access| access.allows(memory)))
        .ok_or(StoreError::NotFound("memory"))
}

fn check_scope(scope: ProjectId, by: &By) -> Result<(), StoreError> {
    match by.access {
        Some(access) if scope != ProjectId::GENERAL && scope != access.project => {
            Err(StoreError::NotFound("project"))
        }
        _ => Ok(()),
    }
}

/// Refuses an always-known memory of this size if the scope has no room.
fn check_room(
    conn: &Connection,
    scope: ProjectId,
    size: usize,
    except: Uuid,
    by: &By,
) -> Result<(), StoreError> {
    // An agent hears only about what it can see.
    let access = by.access.unwrap_or(Access {
        project: scope,
        local: true,
    });
    let used: usize = all(conn)?
        .iter()
        .filter(|m| m.always_known && m.state == State::Active && m.scope == scope)
        .filter(|m| m.id != except && access.allows(m))
        .map(Memory::size)
        .sum();
    if used + size > MAX_ALWAYS_KNOWN {
        return Err(StoreError::Invalid(format!(
            "The always-known list is full: {used} of {MAX_ALWAYS_KNOWN} characters are used \
             and this one needs {size}. Merge or remove some first."
        )));
    }
    Ok(())
}

/// Writes the fields that differ, and the change that records it. Returns
/// the change's ID, or `None` when nothing differs.
fn write(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    what: What,
    by: &Actor,
    fields: Vec<(&str, Value)>,
) -> Result<Option<Uuid>, StoreError> {
    write_change(ctx, id, what, by, fields, None)
}

fn write_change(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    what: What,
    by: &Actor,
    fields: Vec<(&str, Value)>,
    undo_of: Option<Uuid>,
) -> Result<Option<Uuid>, StoreError> {
    let mut before = Map::new();
    for (name, value) in fields {
        let old = register(ctx.conn(), id, name)?;
        if old == value {
            continue;
        }
        before.insert(name.to_owned(), old);
        ctx.local_op(EntityKind::Memory, id, name, value)?;
    }
    if before.is_empty() {
        return Ok(None);
    }
    let change = StoredChange {
        id: ctx.ids().new_uuid(),
        what,
        by: by.clone(),
        at_ms: ctx.now_ms(),
        before,
        undo_of,
    };
    let value = serde_json::to_value(&change)?;
    ctx.local_op(EntityKind::Memory, id, CHANGE, value)?;
    Ok(Some(change.id))
}

/// A register's value; null when it isn't set.
fn register(conn: &Connection, id: Uuid, name: &str) -> Result<Value, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT value FROM registers WHERE kind = 'memory' AND entity = ?1 AND field = ?2",
    )?;
    let mut rows = statement.query(params![id.as_bytes().as_slice(), name])?;
    match rows.next()? {
        Some(row) => Ok(serde_json::from_str(&row.get::<_, String>(0)?)?),
        None => Ok(Value::Null),
    }
}

pub fn save(ctx: &mut WriteCtx<'_>, new: &NewMemory, by: &By) -> Result<Uuid, StoreError> {
    check_scope(new.scope, by)?;
    let content = content(&new.title, &new.text)?;
    let id = ctx.ids().new_uuid();
    if new.always_known {
        let size = new.title.chars().count() + new.text.chars().count();
        check_room(ctx.conn(), new.scope, size, id, by)?;
    }
    let created = ctx.now_ms();
    for (name, value) in [
        (RECORD, Value::from(MEMORY)),
        (field::CREATED_MS, Value::from(created)),
        (SOURCE, serde_json::to_value(&by.actor)?),
        (SCOPE, Value::from(new.scope.to_string())),
        // Before the text, so no device ever has the text without it.
        (SENSITIVE, Value::Bool(new.sensitive)),
        (ALWAYS_KNOWN, Value::Bool(new.always_known)),
        (END_MS, Value::from(new.end_ms)),
    ] {
        ctx.local_op(EntityKind::Memory, id, name, value)?;
    }
    write(
        ctx,
        id,
        What::Saved,
        &by.actor,
        vec![
            (CONTENT, content),
            (STATE, serde_json::to_value(State::Active)?),
        ],
    )?;
    enforce_cap(ctx, new.scope, Some(id))?;
    Ok(id)
}

/// Changes a memory. An archived one becomes active again.
pub fn edit(ctx: &mut WriteCtx<'_>, id: Uuid, edit: &Edit, by: &By) -> Result<(), StoreError> {
    edit_with_change(ctx, id, edit, by).map(drop)
}

pub fn edit_with_change(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    edit: &Edit,
    by: &By,
) -> Result<Option<Uuid>, StoreError> {
    let old = reach(ctx.conn(), id, by)?;
    let scope = edit.scope.unwrap_or(old.scope);
    check_scope(scope, by)?;
    // Only the user lifts the sensitive flag.
    if edit.sensitive == Some(false) && by.access.is_some() && old.sensitive {
        return Err(StoreError::Refused("only the user can do that"));
    }
    let title = edit.title.as_deref().unwrap_or(&old.title);
    let text = edit.text.as_deref().unwrap_or(&old.text);
    let content = content(title, text)?;
    let always_known = edit.always_known.unwrap_or(old.always_known);
    if always_known {
        let size = title.chars().count() + text.chars().count();
        let grows = !old.always_known || scope != old.scope || size > old.size();
        if grows {
            check_room(ctx.conn(), scope, size, id, by)?;
        }
    }
    // The sensitive flag first, as in `save`.
    let mut fields = vec![
        (
            SENSITIVE,
            Value::Bool(edit.sensitive.unwrap_or(old.sensitive)),
        ),
        (CONTENT, content),
        (SCOPE, Value::from(scope.to_string())),
        (ALWAYS_KNOWN, Value::Bool(always_known)),
    ];
    if let Some(end) = edit.end_ms {
        fields.push((END_MS, Value::from(end)));
    }
    if old.state == State::Archived {
        fields.push((STATE, serde_json::to_value(State::Active)?));
    }
    let change = write(ctx, id, What::Changed, &by.actor, fields)?;
    enforce_cap(ctx, scope, Some(id))?;
    Ok(change)
}

pub fn trash(ctx: &mut WriteCtx<'_>, id: Uuid, by: &By) -> Result<(), StoreError> {
    trash_with_change(ctx, id, by).map(drop)
}

pub fn trash_with_change(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    by: &By,
) -> Result<Option<Uuid>, StoreError> {
    let old = reach(ctx.conn(), id, by)?;
    if matches!(old.state, State::Trashed { .. }) {
        return Ok(None);
    }
    write_trash(ctx, id, by, What::Trashed, None)
}

fn write_trash(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    by: &By,
    what: What,
    undo_of: Option<Uuid>,
) -> Result<Option<Uuid>, StoreError> {
    let state = State::Trashed {
        at_ms: ctx.now_ms(),
    };
    write_change(
        ctx,
        id,
        what,
        &by.actor,
        vec![(STATE, serde_json::to_value(state)?)],
        undo_of,
    )
}

/// Makes a trashed or archived memory active again.
pub fn restore(ctx: &mut WriteCtx<'_>, id: Uuid, by: &By) -> Result<(), StoreError> {
    let old = reach(ctx.conn(), id, by)?;
    if matches!(old.state, State::Trashed { .. }) {
        write_text_again(ctx, id)?;
    }
    write(
        ctx,
        id,
        What::Restored,
        &by.actor,
        vec![(STATE, serde_json::to_value(State::Active)?)],
    )?;
    stay(ctx, &old)
}

/// Takes back `change` if it's the memory's latest one; undoing the save
/// moves the memory to the trash.
pub fn undo(ctx: &mut WriteCtx<'_>, id: Uuid, change: Uuid, by: &By) -> Result<(), StoreError> {
    let old = reach(ctx.conn(), id, by)?;
    if old.last_change != change {
        return Err(StoreError::Refused("the memory changed again since"));
    }
    let entry: StoredChange = serde_json::from_value(register(ctx.conn(), id, CHANGE)?)?;
    if entry.what == What::Saved {
        return write_trash(ctx, id, by, What::Undone, Some(change)).map(drop);
    }
    // A trashed memory's latest change can also be an edit made elsewhere.
    let leaves_trash = matches!(old.state, State::Trashed { .. })
        && entry
            .before
            .get(STATE)
            .is_some_and(|state| !matches!(State::deserialize(state), Ok(State::Trashed { .. })));
    if leaves_trash {
        write_text_again(ctx, id)?;
    }
    let mut fields: Vec<(&str, Value)> = entry
        .before
        .iter()
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    for (name, value) in &mut fields {
        let trashed =
            |value: &Value| matches!(State::deserialize(value), Ok(State::Trashed { .. }));
        if *name == STATE && trashed(value) {
            // Back in the trash, for the full time.
            let at_ms = ctx.now_ms();
            *value = serde_json::to_value(State::Trashed { at_ms })?;
        }
    }
    write_change(ctx, id, What::Undone, &by.actor, fields, Some(change))?;
    match get(ctx.conn(), id)? {
        Some(now) if leaves_trash || (now.state == State::Active && old.state != State::Active) => {
            stay(ctx, &now)
        }
        _ => Ok(()),
    }
}

/// Keeps the next cleanup from undoing a restore: the memory counts as just
/// used, a passed end date goes, and so does a deleted project.
fn stay(ctx: &mut WriteCtx<'_>, memory: &Memory) -> Result<(), StoreError> {
    mark_used(ctx, &[memory.id])?;
    if memory.end_ms.is_some_and(|end| end <= ctx.now_ms()) {
        ctx.local_op(EntityKind::Memory, memory.id, END_MS, Value::Null)?;
    }
    let scope = if deleted_projects(ctx.conn())?.contains(&memory.scope) {
        let general = ProjectId::GENERAL;
        ctx.local_op(
            EntityKind::Memory,
            memory.id,
            SCOPE,
            Value::from(general.to_string()),
        )?;
        general
    } else {
        memory.scope
    };
    enforce_cap(ctx, scope, Some(memory.id))
}

/// Removes the memory's text for good, on every device. The user only.
pub fn erase(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<(), StoreError> {
    reach(ctx.conn(), id, &By::user())?;
    ctx.local_op(EntityKind::Memory, id, ERASED, Value::Bool(true))?;
    Ok(())
}

/// Records that these memories were used today.
pub fn mark_used(ctx: &mut WriteCtx<'_>, ids: &[Uuid]) -> Result<(), StoreError> {
    let today = ctx.now_ms() / DAY_MS * DAY_MS;
    for id in ids {
        // Once a day at most, so finding memories hardly writes.
        if register(ctx.conn(), *id, USED_MS)? != today {
            ctx.local_op(EntityKind::Memory, *id, USED_MS, Value::from(today))?;
        }
    }
    Ok(())
}

/// Archives what is over the cap in one scope, never `keep`, the memory
/// just written.
fn enforce_cap(
    ctx: &mut WriteCtx<'_>,
    scope: ProjectId,
    keep: Option<Uuid>,
) -> Result<(), StoreError> {
    let mut active: Vec<Memory> = all(ctx.conn())?
        .into_iter()
        .filter(|m| m.scope == scope && m.state == State::Active)
        .collect();
    let over = active.len().saturating_sub(MAX_ACTIVE);
    active.retain(|m| !m.always_known && Some(m.id) != keep);
    active.sort_by_key(|m| (m.last_used(), m.id));
    for memory in active.into_iter().take(over) {
        write(
            ctx,
            memory.id,
            What::Archived,
            &Actor::Cleanup,
            vec![(STATE, serde_json::to_value(State::Archived)?)],
        )?;
    }
    Ok(())
}

fn deleted_projects(conn: &Connection) -> Result<HashSet<ProjectId>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT entity FROM registers WHERE kind = 'project' AND field = ?1 AND value = 'true'",
    )?;
    let rows = statement.query_map([field::DELETED], |row| row.get::<_, Vec<u8>>(0))?;
    rows.map(|row| Ok(ProjectId(uuid_from(&row?)?))).collect()
}

/// Moves a deleted project's memories to the trash.
pub(crate) fn trash_project(ctx: &mut WriteCtx<'_>, project: ProjectId) -> Result<(), StoreError> {
    for memory in all(ctx.conn())? {
        if memory.scope == project {
            trash(ctx, memory.id, &By::cleanup())?;
        }
    }
    Ok(())
}

/// What runs at startup and now and then: passed end dates and deleted
/// projects go to the trash, the cap holds, and what was in the trash for
/// [`TRASH_DAYS`] is erased.
pub fn cleanup(ctx: &mut WriteCtx<'_>) -> Result<(), StoreError> {
    let now = ctx.now_ms();
    let deleted = deleted_projects(ctx.conn())?;
    let mut scopes = BTreeSet::new();
    for memory in all(ctx.conn())? {
        match memory.state {
            State::Trashed { at_ms } => {
                if at_ms.saturating_add(TRASH_DAYS * DAY_MS) <= now {
                    let Some(trashing) = state_written(ctx.conn(), memory.id)? else {
                        continue;
                    };
                    let value = serde_json::to_value(Trashing { trashing })?;
                    ctx.local_op(EntityKind::Memory, memory.id, ERASED, value)?;
                }
            }
            _ if deleted.contains(&memory.scope) || memory.end_ms.is_some_and(|end| end <= now) => {
                trash(ctx, memory.id, &By::cleanup())?;
            }
            _ => {
                scopes.insert(memory.scope);
            }
        }
    }
    for scope in scopes {
        enforce_cap(ctx, scope, None)?;
    }
    let erasing: bool = ctx.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key = ?1)",
        [ERASING],
        |row| row.get(0),
    )?;
    if erasing {
        // Has the writer try again to empty the write-ahead log.
        ctx.changed(crate::store::Change::Memories);
    }
    Ok(())
}
