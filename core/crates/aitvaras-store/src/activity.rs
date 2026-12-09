//! The activity log (D14) and its full-text search.
//!
//! Sequence IDs are stable even after retention removes entries. A separate
//! dense index allows bounded window reads across gaps in those IDs.

use aitvaras_model::{
    ActivityEntry, ActivityId, ApprovalScope, DecidedBy, InvocationId, Outcome, ProjectId,
    Provenance, Risk,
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
    /// Warnings as the user reads them (D30).
    pub warnings: Vec<String>,
    pub outcome: Outcome,
    pub provenance: Provenance,
}

const COLUMNS: &str =
    "seq, id, invocation, project, tool, risk, summary, detail, outcome, provenance, created_ms,
     warnings";

/// Appends an entry. An invocation can have only one entry; a second one is
/// refused by the database.
pub fn append(ctx: &mut WriteCtx<'_>, entry: NewActivity) -> Result<ActivityEntry, StoreError> {
    let id = ActivityId::new(ctx.ids());
    let created_ms = ctx.now_ms();
    ctx.conn().execute(
        "INSERT INTO activity (id, invocation, project, tool, risk, summary, detail, outcome,
             provenance, created_ms, warnings)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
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
            serde_json::to_string(&entry.warnings)?,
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
        warnings: entry.warnings,
        outcome: entry.outcome,
        provenance: entry.provenance,
        created_ms,
    })
}

/// Clears entries strictly older than the chosen age and writes the audit
/// marker in the same writer transaction. The caller represents a direct
/// user confirmation.
pub fn clear_older_than(
    ctx: &mut WriteCtx<'_>,
    days: u32,
    invocation: InvocationId,
    device: String,
) -> Result<u64, StoreError> {
    if days == 0 {
        return Err(StoreError::Invalid(
            "Choose an age of at least one day.".into(),
        ));
    }
    let age = u64::from(days) * 86_400_000;
    let cutoff = clamp(ctx.now_ms().saturating_sub(age));
    let removed: i64 = ctx.conn().query_row(
        "SELECT count(*) FROM activity WHERE created_ms < ?1",
        [cutoff],
        |row| row.get(0),
    )?;
    let unit = if days == 1 { "day" } else { "days" };
    let noun = if removed == 1 { "entry" } else { "entries" };
    // Append first so SQLite cannot reuse any deleted sequence ID, even
    // when the clock has moved backwards and every old entry qualifies.
    let marker = append(
        ctx,
        NewActivity {
            invocation,
            project: None,
            tool: "activity.clear".into(),
            risk: Risk::Confirmable,
            summary: format!("Cleared {removed} {noun} older than {days} {unit}"),
            detail: None,
            warnings: Vec::new(),
            outcome: Outcome::Succeeded {
                decided_by: DecidedBy::User {
                    scope: ApprovalScope::Once,
                },
            },
            provenance: Provenance {
                device: Some(device),
                ..Provenance::default()
            },
        },
    )?;
    if removed != 0 {
        ctx.conn().execute(
            "INSERT INTO activity_retention_gate VALUES (1, ?1, ?2)",
            params![cutoff, clamp(marker.seq)],
        )?;
        let deleted = ctx.conn().execute(
            "DELETE FROM activity WHERE created_ms < ?1 AND seq < ?2",
            params![cutoff, clamp(marker.seq)],
        )?;
        if deleted as i64 != removed {
            return Err(StoreError::Corrupt(
                "activity retention count changed".into(),
            ));
        }
        ctx.conn().execute_batch(
            "DELETE FROM activity_retention_gate;
             DELETE FROM activity_positions;
             INSERT INTO activity_positions (position, seq)
             SELECT row_number() OVER (ORDER BY seq), seq FROM activity;
             UPDATE activity_retention SET generation = generation + 1 WHERE singleton = 1;",
        )?;
    }
    Ok(removed as u64)
}

/// How many entries the log has (the last position in its dense index).
pub fn count(conn: &Connection) -> Result<u64, StoreError> {
    let count: i64 = conn.query_row(
        "SELECT coalesce(max(position), 0) FROM activity_positions",
        [],
        |row| row.get(0),
    )?;
    Ok(count as u64)
}

/// Changes whenever a clear removes rows and shifts positions.
pub fn generation(conn: &Connection) -> Result<u64, StoreError> {
    let generation: i64 = conn.query_row(
        "SELECT generation FROM activity_retention WHERE singleton = 1",
        [],
        |row| row.get(0),
    )?;
    Ok(generation as u64)
}

/// The position of a stable ID, or the next retained ID if it was cleared.
pub fn position(conn: &Connection, seq: u64, total: u64) -> Result<u64, StoreError> {
    if let Ok(key) = i64::try_from(seq) {
        let position: Option<i64> = conn
            .query_row(
                "SELECT position FROM activity_positions WHERE seq >= ?1 ORDER BY seq LIMIT 1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(position) = position {
            return Ok(position as u64);
        }
    }
    let last: i64 = conn.query_row("SELECT coalesce(max(seq), 0) FROM activity", [], |row| {
        row.get(0)
    })?;
    Ok(total.saturating_add(seq.saturating_sub(last as u64)))
}

/// Entries by dense window position, oldest first.
pub fn position_range(
    conn: &Connection,
    first: u64,
    last: u64,
) -> Result<Vec<ActivityEntry>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM activity_positions p JOIN activity USING (seq)
         WHERE p.position BETWEEN ?1 AND ?2 ORDER BY p.position"
    ))?;
    let rows = statement.query_map(params![clamp(first), clamp(last)], raw_entry)?;
    rows.map(|row| row?.into_entry()).collect()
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
    warnings: String,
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
        warnings: row.get(11)?,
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
            warnings: serde_json::from_str(&self.warnings)?,
            outcome: serde_json::from_str(&self.outcome)?,
            provenance: serde_json::from_str(&self.provenance)?,
            created_ms: non_negative(self.created_ms)?,
        })
    }
}
