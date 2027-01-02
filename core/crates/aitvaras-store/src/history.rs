//! D34. A derived, local projection. Never index a raw transcript blob:
//! search, ranking and reads use exactly the same allow-listed fields.

use crate::{StoreError, activity, find, restricted::HIDDEN_TITLE, settings};
use aitvaras_model::{ChatId, ProjectId, handed, settings::id};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{Duration, Instant};

/// How long one step of [`catch_up`] goes on taking rows. A write that
/// arrives meanwhile waits for it.
const STEP: Duration = Duration::from_millis(50);

/// Makes sure the index exists. What it has to read again only goes on the
/// backlog, so the app starts at once however long its chats are, and what
/// was found before is found meanwhile. An update that must hide something
/// from agents deletes it from `history_docs` here.
pub(crate) fn ensure(conn: &mut Connection) -> Result<(), StoreError> {
    let state = |conn: &Connection| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='history_index_v3'),
                    EXISTS(SELECT 1 FROM sqlite_schema WHERE name='history_fts'),
                    EXISTS(SELECT 1 FROM history_dirty)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    };
    if state(conn)? == (true, true, false) {
        return Ok(());
    }
    // A store that is still closing may be writing: a transaction that reads
    // first fails then, and this one waits.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (current, exists, _): (bool, bool, bool) = state(&tx)?;
    if !exists {
        tx.execute_batch("CREATE VIRTUAL TABLE history_fts USING fts5(
          body,files,message,output,thinking,names,content='history_content',content_rowid='id',tokenize='unicode61 remove_diacritics 2');
          INSERT INTO history_fts(history_fts,rank) VALUES('secure-delete',1);
          INSERT INTO history_fts(history_fts) VALUES('rebuild');")?;
    }
    if !(current && exists) {
        tx.execute_batch(
            "INSERT OR IGNORE INTO history_backlog SELECT 0,id,0 FROM chats;
             INSERT OR IGNORE INTO history_backlog SELECT 1,id,0 FROM mirrors;
             INSERT OR IGNORE INTO history_backlog SELECT 0,chat,seq FROM transcript;
             INSERT OR IGNORE INTO history_backlog SELECT 1,chat,seq FROM mirror_rows;
             INSERT OR REPLACE INTO meta(key,value) VALUES ('history_index_v3',x'01');",
        )?;
        // An earlier version called these the user's words (D19): not found
        // until they are read again.
        tx.execute(
            "DELETE FROM history_docs WHERE kind='user'
             AND (body=?1 OR substr(body,1,length(?2))=?2)",
            [handed::CONTINUE, handed::START],
        )?;
    }
    // Every commit empties it, so these are rows a migration changed.
    tx.execute_batch(
        "INSERT OR IGNORE INTO history_backlog SELECT mirror,chat,seq FROM history_dirty;
         DELETE FROM history_dirty;",
    )?;
    tx.commit()?;
    Ok(())
}

/// Whether [`catch_up`] has something to do.
pub(crate) fn behind(conn: &Connection) -> Result<bool, StoreError> {
    Ok(
        conn.query_row("SELECT EXISTS(SELECT 1 FROM history_backlog)", [], |r| {
            r.get(0)
        })?,
    )
}

/// Reads a part of the backlog again, in a transaction of its own. In the
/// order of each chat, as a message's attachments decide about the tool
/// calls after it.
pub(crate) fn catch_up(conn: &mut Connection) -> Result<(), StoreError> {
    let started = Instant::now();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    while started.elapsed() < STEP {
        let next: Option<(bool, Vec<u8>, i64)> = tx
            .prepare_cached(
                "SELECT mirror,chat,seq FROM history_backlog ORDER BY mirror,chat,seq LIMIT 1",
            )?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        let Some((mirror, chat, seq)) = next else {
            break;
        };
        index_row(&tx, mirror, &chat, seq)?;
        tx.prepare_cached("DELETE FROM history_backlog WHERE mirror=? AND chat=? AND seq=?")?
            .execute(params![mirror, chat, seq])?;
    }
    tx.commit()?;
    Ok(())
}

/// Brings the index up to what the open transaction changed.
pub(crate) fn refresh(conn: &Connection) -> Result<(), StoreError> {
    let mut dirty = conn.prepare_cached("SELECT mirror,chat,seq FROM history_dirty")?;
    let mut rows = dirty.query([])?;
    let mut changed = false;
    while let Some(row) = rows.next()? {
        changed = true;
        index_row(conn, row.get(0)?, &row.get::<_, Vec<u8>>(1)?, row.get(2)?)?;
    }
    if changed {
        conn.execute("DELETE FROM history_dirty", [])?;
    }
    Ok(())
}

/// What agents may find of one row: kind, body and files.
type Doc = (&'static str, String, String);

/// Brings what the index has of one row, or of a title (`seq` 0), up to
/// date. What is right already stays ([`find::put`]).
fn index_row(conn: &Connection, mirror: bool, chat: &[u8], seq: i64) -> Result<(), StoreError> {
    let sql = match (mirror, seq == 0) {
        (false, true) => "SELECT title FROM chats WHERE id=?1 AND ?2=0",
        (true, true) => "SELECT title FROM mirrors WHERE id=?1 AND ?2=0",
        (false, false) => "SELECT row FROM transcript WHERE chat=?1 AND seq=?2",
        (true, false) => "SELECT row FROM mirror_rows WHERE chat=?1 AND seq=?2",
    };
    let raw: Option<String> = conn
        .prepare_cached(sql)?
        .query_row(params![chat, seq], |r| r.get(0))
        .optional()?;
    let row: Option<Value> = raw
        .as_deref()
        .filter(|_| seq != 0)
        .and_then(|raw| serde_json::from_str(raw).ok());
    find::put(conn, mirror, chat, seq, row.as_ref().and_then(find::entry))?;
    let attaches = row.as_ref().is_some_and(|row| {
        row["row"] == "user" && row["attachments"].as_array().is_some_and(|a| !a.is_empty())
    });
    conn.prepare_cached("DELETE FROM history_attachments WHERE mirror=? AND chat=? AND seq=?")?
        .execute(params![mirror, chat, seq])?;
    if attaches {
        conn.prepare_cached("INSERT INTO history_attachments VALUES(?,?,?)")?
            .execute(params![mirror, chat, seq])?;
        conn.prepare_cached(
            "DELETE FROM history_docs WHERE mirror=? AND chat=? AND seq>? AND kind='tool'",
        )?
        .execute(params![mirror, chat, seq])?;
    }
    let doc = match (raw, row) {
        (Some(title), _) if seq == 0 => Some(("title", title, String::new())),
        (Some(raw), Some(row)) => {
            let hidden = row["row"] == "tool"
                && (raw.contains("attachments/")
                    || conn
                        .prepare_cached(
                            "SELECT EXISTS(SELECT 1 FROM history_attachments
                             WHERE mirror=? AND chat=? AND seq<?)",
                        )?
                        .query_row(params![mirror, chat, seq], |r| r.get::<_, bool>(0))?);
            if hidden { None } else { project_row(&row) }
        }
        _ => None,
    };
    put(conn, mirror, chat, seq, doc)
}

/// [`find::put`] for the text agents may find.
fn put(
    conn: &Connection,
    mirror: bool,
    chat: &[u8],
    seq: i64,
    doc: Option<Doc>,
) -> Result<(), StoreError> {
    let now: Option<(String, String, String)> = conn
        .prepare_cached(
            "SELECT kind,body,files FROM history_docs WHERE mirror=? AND chat=? AND seq=?",
        )?
        .query_row(params![mirror, chat, seq], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let same = match (&now, &doc) {
        (Some(now), Some(doc)) => now.0 == doc.0 && now.1 == doc.1 && now.2 == doc.2,
        (None, None) => true,
        _ => false,
    };
    if same {
        return Ok(());
    }
    if now.is_some() {
        conn.prepare_cached("DELETE FROM history_docs WHERE mirror=? AND chat=? AND seq=?")?
            .execute(params![mirror, chat, seq])?;
    }
    if let Some((kind, body, files)) = doc {
        conn.prepare_cached(
            "INSERT INTO history_docs(mirror,chat,seq,kind,body,files) VALUES(?,?,?,?,?,?)",
        )?
        .execute(params![mirror, chat, seq, kind, body, files])?;
    }
    Ok(())
}

fn project_row(row: &Value) -> Option<Doc> {
    let text = || row["text"].as_str().map(str::to_owned);
    match row["row"].as_str()? {
        "user" if row["accepted"] == true => {
            let text = text()?;
            match handed::read(&text) {
                // Not the user's words for the agent that reads them (D19).
                Some(handed) if handed.text.is_empty() => None,
                Some(handed) => Some(("task", handed.text.to_owned(), String::new())),
                None => Some(("user", text, String::new())),
            }
        }
        "assistant" if row["commentary"] == false => Some(("assistant", text()?, String::new())),
        "tool" if matches!(row["state"].as_str(), Some("succeeded" | "failed")) => {
            let name = row["name"].as_str()?;
            let input = row.get("input")?;
            // Only ordinary native tools. In particular no gateway, memory,
            // proposal, reasoning, nested agent or unknown tool payloads.
            let mut files = Vec::new();
            match name {
                "Write" | "Edit" | "MultiEdit" => files.extend(input["file_path"].as_str()),
                "NotebookEdit" => files.extend(input["notebook_path"].as_str()),
                "edit" => {
                    for change in input["changes"].as_array()? {
                        files.extend(change["path"].as_str());
                        for key in ["movePath", "move_path"] {
                            files.extend(change[key].as_str());
                            files.extend(change["kind"][key].as_str());
                        }
                    }
                }
                "Read" | "Bash" | "Glob" | "Grep" | "shell" | "web_search" | "WebSearch"
                | "WebFetch" => {}
                _ => return None,
            }
            if row["state"] != "succeeded" {
                files.clear();
            }
            let output = row["output"].as_str()?;
            let output = &output
                [output.ceil_char_boundary(output.len().saturating_sub(find::MAX_TOOL_OUTPUT))..];
            let body =
                serde_json::json!({"name":name,"input":input,"output":output,"state":row["state"]})
                    .to_string();
            Some(("tool", body, files.join("\n")))
        }
        _ => None,
    }
}

pub fn permitted(conn: &Connection, project: ProjectId) -> Result<bool, StoreError> {
    Ok(project != ProjectId::GENERAL || settings::value(conn, id::GENERAL_HISTORY, None)? == true)
}

/// Snapshot of heads eligible for this read. Never use global FTS corpus
/// statistics: another project's vocabulary must not affect the scores.
///
/// A restricted chat (1) has no text here unless the read is open (?4), and
/// a mirror whose owner didn't say (2) never has any.
const HEADS: &str = "WITH heads AS (
 SELECT id,0 mirror,'' owner,title,archived,updated_ms,rows,rev,status,agent,restricted FROM chats WHERE project=?1 AND arriving IS NULL
 UNION ALL
 SELECT id,1,owner,title,coalesce(archived,1) archived,updated_ms,rows,owner_rev,status,agent,
  CASE WHEN before_marks AND restricted IS NULL THEN 0 ELSE coalesce(restricted,2) END FROM mirrors
 WHERE project=?1 AND ?2 AND NOT EXISTS(SELECT 1 FROM chats c WHERE c.id=mirrors.id)
), eligible AS NOT MATERIALIZED (
 SELECT h.*,d.seq,d.id doc FROM heads h JOIN history_docs d ON h.mirror=d.mirror AND h.id=d.chat
 WHERE (?3 OR NOT h.archived) AND h.restricted<=?4 AND d.seq<=h.rows AND
 (NOT h.mirror OR d.seq=0 OR EXISTS (SELECT 1 FROM mirror_rows r WHERE r.chat=h.id AND r.seq=d.seq AND r.owner_rev<=h.rev))
) ";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Hit {
    pub chat: ChatId,
    pub owner: String,
    pub title: String,
    pub archived: bool,
    pub updated_ms: u64,
    pub status: String,
    pub agent: String,
    pub matching_rows: u32,
    pub title_match: bool,
    pub file_matches: u32,
    pub first_match: Option<u64>,
    /// Its text is a restricted chat's: [`crate::restricted::pass`] comes
    /// before it reaches an agent. A version that doesn't know this refuses
    /// the whole answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restricted: bool,
}

/// What one read covers.
#[derive(Clone, Copy, Debug)]
pub struct Scope {
    pub project: ProjectId,
    pub mirrors: bool,
    pub archived: bool,
    /// Restricted chats too. Without it a list says only that there is one.
    pub restricted: bool,
}

pub fn search(
    conn: &Connection,
    scope: Scope,
    query: &str,
    file: &str,
) -> Result<Vec<Hit>, StoreError> {
    if !permitted(conn, scope.project)? {
        return Err(StoreError::Refused("History in General is off"));
    }
    let terms = activity::search_terms(query);
    let mut expressions = Vec::new();
    for term in terms.iter().take(24) {
        if let Some(expr) = activity::fts_expression(std::slice::from_ref(term)) {
            expressions.push(expr);
        }
    }
    let mut file_terms = expressions.join(" OR ");
    if !file.is_empty() {
        let terms = activity::search_terms(file);
        file_terms =
            activity::fts_expression(&terms).ok_or(StoreError::Refused("Enter a file name"))?;
    }
    let mut words = expressions.join(" OR ");
    if words.is_empty() && file_terms.is_empty() && !query.trim().is_empty() {
        return Err(StoreError::Refused("Enter search terms"));
    }
    let listing = words.is_empty() && file_terms.is_empty();
    if words.is_empty() {
        words = "\"\"".into();
    }
    if file_terms.is_empty() {
        file_terms = "\"\"".into();
    }
    // Materialize the two posting lists once. A virtual-table LEFT JOIN
    // would repeat the FTS scan for every transcript entry in the project.
    let sql = format!(
        "{HEADS}, matches AS MATERIALIZED (
           SELECT rowid AS doc,1 AS file_hit FROM history_fts WHERE NOT ?5 AND history_fts MATCH ?6
           UNION ALL
           SELECT rowid,0 FROM history_fts WHERE NOT ?5 AND history_fts MATCH ?7
         ), hits AS (
           SELECT e.*,m.file_hit FROM (SELECT doc,max(file_hit) file_hit FROM matches GROUP BY doc) m
           JOIN eligible e ON e.doc=m.doc
           UNION ALL
           SELECT e.*,0 FROM eligible e WHERE ?5 AND e.seq=0
         )
         SELECT id,owner,substr(title,1,160),archived,updated_ms,
           sum(seq>0),max(seq=0 AND NOT ?5),sum(file_hit),
           min(CASE WHEN seq>0 THEN seq END),status,agent,max(restricted)
         FROM hits GROUP BY id,mirror"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query(params![
        scope.project.as_bytes().as_slice(),
        scope.mirrors,
        scope.archived,
        scope.restricted,
        listing,
        format!("files : ({file_terms})"),
        format!("body : ({words})")
    ])?;
    let mut result = Vec::new();
    while let Some(r) = rows.next()? {
        result.push(Hit {
            chat: ChatId::from_slice(&r.get::<_, Vec<u8>>(0)?)
                .ok_or(StoreError::Refused("Invalid chat"))?,
            owner: r.get(1)?,
            title: r.get(2)?,
            archived: r.get(3)?,
            updated_ms: r.get::<_, i64>(4)? as u64,
            status: r.get(9)?,
            agent: r.get(10)?,
            matching_rows: r.get(5)?,
            title_match: r.get(6)?,
            file_matches: r.get(7)?,
            first_match: r.get::<_, Option<i64>>(8)?.map(|x| x as u64),
            restricted: r.get(11)?,
        });
    }
    if listing {
        hidden(conn, scope, &mut result)?;
    }
    Ok(result)
}

/// The chats a list only counts.
fn hidden(conn: &Connection, scope: Scope, hits: &mut Vec<Hit>) -> Result<(), StoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "{HEADS} SELECT id,owner,archived,updated_ms FROM heads
         WHERE restricted>?4 AND (?3 OR NOT archived)"
    ))?;
    let mut rows = stmt.query(params![
        scope.project.as_bytes().as_slice(),
        scope.mirrors,
        scope.archived,
        scope.restricted
    ])?;
    while let Some(r) = rows.next()? {
        hits.push(Hit {
            chat: ChatId::from_slice(&r.get::<_, Vec<u8>>(0)?)
                .ok_or(StoreError::Refused("Invalid chat"))?,
            owner: r.get(1)?,
            title: HIDDEN_TITLE.into(),
            archived: r.get(2)?,
            updated_ms: r.get::<_, i64>(3)? as u64,
            status: String::new(),
            agent: String::new(),
            matching_rows: 0,
            title_match: false,
            file_matches: 0,
            first_match: None,
            restricted: false,
        });
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    pub seq: u64,
    pub kind: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Page {
    pub chat: ChatId,
    pub owner: String,
    pub title: String,
    pub entries: Vec<Entry>,
    pub next: Option<(u64, u64)>,
    /// As [`Hit::restricted`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restricted: bool,
}

pub fn read(
    conn: &Connection,
    scope: Scope,
    chat: ChatId,
    start: u64,
    offset: u64,
) -> Result<Option<Page>, StoreError> {
    if !permitted(conn, scope.project)? {
        return Err(StoreError::Refused("History in General is off"));
    }
    let sql = format!(
        "{HEADS} SELECT owner,substr(title,1,160),e.seq,kind,body,restricted
         FROM eligible e JOIN history_docs d ON d.id=e.doc
         WHERE e.id=?5 AND (e.seq=0 OR e.seq>=?6) ORDER BY e.seq LIMIT 22"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query(params![
        scope.project.as_bytes().as_slice(),
        scope.mirrors,
        scope.archived,
        scope.restricted,
        chat.as_bytes().as_slice(),
        i64::try_from(start).map_err(|_| StoreError::Refused("Invalid sequence"))?
    ])?;
    let Some(head) = rows.next()? else {
        let mut hits = Vec::new();
        hidden(conn, scope, &mut hits)?;
        let found = hits.into_iter().find(|hit| hit.chat == chat);
        return Ok(found.map(|hit| Page {
            chat,
            owner: hit.owner,
            title: hit.title,
            entries: Vec::new(),
            next: None,
            restricted: false,
        }));
    };
    let mut page = Page {
        chat,
        owner: head.get(0)?,
        title: head.get(1)?,
        entries: Vec::new(),
        next: None,
        restricted: head.get(5)?,
    };
    let mut remaining = 24 * 1024;
    while let Some(row) = rows.next()? {
        let seq = row.get::<_, i64>(2)? as u64;
        if remaining == 0 || page.entries.len() == 20 {
            page.next = Some((seq, 0));
            break;
        }
        let text: String = row.get(4)?;
        let from = if seq == start { offset as usize } else { 0 };
        let text = text
            .get(from..)
            .ok_or(StoreError::Refused("Invalid page offset"))?;
        let end = text.floor_char_boundary(remaining.min(text.len()));
        if end > 0 || text.is_empty() {
            page.entries.push(Entry {
                seq,
                kind: row.get(3)?,
                text: text[..end].into(),
            });
        }
        if end < text.len() {
            page.next = Some((seq, (from + end) as u64));
            break;
        }
        remaining -= end;
    }
    Ok(Some(page))
}
