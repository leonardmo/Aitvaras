//! The append-only activity log (D14) and its full-text search.
//!
//! Entries are numbered by `seq`, starting at 1 and increasing by one with
//! no gaps (the table never deletes, and the triggers refuse every update or
//! delete). So the number of entries is the greatest `seq`, and any window
//! of the log is a plain `seq` range: both cost a single index lookup, no
//! matter how long the log gets.

use aitvaras_model::{
    ActivityEntry, ActivityId, InvocationId, Outcome, ProjectId, Provenance, Risk,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::StoreError;
use crate::ops::uuid_from;
use crate::store::{Change, WriteCtx};

/// An entry before the store numbers and stamps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewActivity {
    pub invocation: InvocationId,
    pub project: Option<ProjectId>,
    pub tool: String,
    pub risk: Risk,
    pub summary: String,
    pub detail: Option<String>,
    pub outcome: Outcome,
    pub provenance: Provenance,
}

const COLUMNS: &str =
    "seq, id, invocation, project, tool, risk, summary, detail, outcome, provenance, created_ms";

/// Appends an entry. An invocation can have only one entry; a second one is
/// refused by the database.
pub fn append(ctx: &mut WriteCtx<'_>, entry: NewActivity) -> Result<ActivityEntry, StoreError> {
    let id = ActivityId::new(ctx.ids());
    let created_ms = ctx.now_ms();
    ctx.conn().execute(
        "INSERT INTO activity (id, invocation, project, tool, risk, summary, detail, outcome,
             provenance, created_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id.as_bytes().as_slice(),
            entry.invocation.as_bytes().as_slice(),
            entry.project.map(|p| p.as_bytes().to_vec()),
            entry.tool,
            entry.risk.as_str(),
            entry.summary,
            entry.detail,
            serde_json::to_string(&entry.outcome)?,
            serde_json::to_string(&entry.provenance)?,
            i64::try_from(created_ms)
                .map_err(|_| StoreError::Corrupt("time out of range".into()))?,
        ],
    )?;
    let seq = u64::try_from(ctx.conn().last_insert_rowid())
        .map_err(|_| StoreError::Corrupt("negative seq".into()))?;
    ctx.changed(Change::Activity);
    Ok(ActivityEntry {
        id,
        seq,
        invocation: entry.invocation,
        project: entry.project,
        tool: entry.tool,
        risk: entry.risk,
        summary: entry.summary,
        detail: entry.detail,
        outcome: entry.outcome,
        provenance: entry.provenance,
        created_ms,
    })
}

/// How many entries the log has (the greatest `seq`).
pub fn count(conn: &Connection) -> Result<u64, StoreError> {
    let max: Option<i64> = conn.query_row("SELECT max(seq) FROM activity", [], |row| row.get(0))?;
    Ok(max.map_or(0, |max| max.max(0) as u64))
}

/// Entries with `first <= seq <= last`, oldest first.
pub fn range(conn: &Connection, first: u64, last: u64) -> Result<Vec<ActivityEntry>, StoreError> {
    if first > last {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM activity WHERE seq BETWEEN ?1 AND ?2 ORDER BY seq"
    ))?;
    let rows = statement.query_map(params![clamp(first), clamp(last)], raw_entry)?;
    let mut entries = Vec::new();
    for row in rows {
        entries.push(row?.into_entry()?);
    }
    Ok(entries)
}

pub fn by_invocation(
    conn: &Connection,
    invocation: InvocationId,
) -> Result<Option<ActivityEntry>, StoreError> {
    let row = conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM activity WHERE invocation = ?1"),
            [invocation.as_bytes().as_slice()],
            raw_entry,
        )
        .optional()?;
    row.map(RawEntry::into_entry).transpose()
}

/// Search results: the newest hits first, and how many there are in total.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHits {
    pub total: u64,
    pub hits: Vec<SearchHit>,
    /// The words searched for, for highlighting.
    pub terms: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub seq: u64,
    pub summary: String,
    pub created_ms: u64,
}

/// Searches summaries, details and tool names. Every word must match, as a
/// prefix, ignoring case and diacritics. At most `limit` hits are returned.
pub fn search(conn: &Connection, query: &str, limit: u32) -> Result<SearchHits, StoreError> {
    let terms = search_terms(query);
    let Some(expression) = fts_expression(&terms) else {
        return Ok(SearchHits {
            total: 0,
            hits: Vec::new(),
            terms,
        });
    };
    let total: i64 = conn.query_row(
        "SELECT count(*) FROM activity_fts WHERE activity_fts MATCH ?1",
        [&expression],
        |row| row.get(0),
    )?;
    let mut statement = conn.prepare_cached(
        "SELECT a.seq, a.summary, a.created_ms FROM activity_fts f
         JOIN activity a ON a.seq = f.rowid
         WHERE activity_fts MATCH ?1 ORDER BY f.rowid DESC LIMIT ?2",
    )?;
    let rows = statement.query_map(params![expression, limit], |row| {
        Ok(SearchHit {
            seq: row.get::<_, i64>(0)?.max(0) as u64,
            summary: row.get(1)?,
            created_ms: row.get::<_, i64>(2)?.max(0) as u64,
        })
    })?;
    let mut hits = Vec::new();
    for row in rows {
        hits.push(row?);
    }
    Ok(SearchHits {
        total: total.max(0) as u64,
        hits,
        terms,
    })
}

/// The words of a query: split on whitespace and FTS punctuation, so user
/// text can never form FTS syntax.
pub fn search_terms(query: &str) -> Vec<String> {
    query
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// An FTS5 expression: every term quoted, as a prefix, all required.
pub fn fts_expression(terms: &[String]) -> Option<String> {
    if terms.is_empty() {
        return None;
    }
    Some(
        terms
            .iter()
            .map(|term| format!("\"{}\"*", term.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn clamp(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

struct RawEntry {
    seq: i64,
    id: Vec<u8>,
    invocation: Vec<u8>,
    project: Option<Vec<u8>>,
    tool: String,
    risk: String,
    summary: String,
    detail: Option<String>,
    outcome: String,
    provenance: String,
    created_ms: i64,
}

fn raw_entry(row: &Row<'_>) -> rusqlite::Result<RawEntry> {
    Ok(RawEntry {
        seq: row.get(0)?,
        id: row.get(1)?,
        invocation: row.get(2)?,
        project: row.get(3)?,
        tool: row.get(4)?,
        risk: row.get(5)?,
        summary: row.get(6)?,
        detail: row.get(7)?,
        outcome: row.get(8)?,
        provenance: row.get(9)?,
        created_ms: row.get(10)?,
    })
}

impl RawEntry {
    fn into_entry(self) -> Result<ActivityEntry, StoreError> {
        let non_negative = |value: i64| {
            u64::try_from(value).map_err(|_| StoreError::Corrupt("negative number".into()))
        };
        Ok(ActivityEntry {
            id: ActivityId(uuid_from(&self.id)?),
            seq: non_negative(self.seq)?,
            invocation: InvocationId(uuid_from(&self.invocation)?),
            project: self
                .project
                .map(|p| uuid_from(&p).map(ProjectId))
                .transpose()?,
            tool: self.tool,
            risk: self
                .risk
                .parse()
                .map_err(|e: aitvaras_model::risk::UnknownRisk| {
                    StoreError::Corrupt(e.to_string())
                })?,
            summary: self.summary,
            detail: self.detail,
            outcome: serde_json::from_str(&self.outcome)?,
            provenance: serde_json::from_str(&self.provenance)?,
            created_ms: non_negative(self.created_ms)?,
        })
    }
}
