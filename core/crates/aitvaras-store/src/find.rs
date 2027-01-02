//! User-facing search. Never used by the project history tools (D34).
use crate::{StoreError, activity};
use aitvaras_model::ChatId;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

pub const MAX_TOOL_OUTPUT: usize = 16 * 1024;

/// Keep words after a newline searchable. JSON escaping would turn the
/// first word on every subsequent line into a word starting with "n".
fn arguments(input: &Value, message: &mut String) {
    message.push(' ');
    match input {
        Value::Array(values) => {
            for value in values {
                arguments(value, message);
            }
        }
        Value::Object(fields) => {
            for (name, value) in fields {
                message.push(' ');
                message.push_str(name);
                arguments(value, message);
            }
        }
        Value::String(value) => message.push_str(value),
        value => message.push_str(&value.to_string()),
    }
}

/// What the search has of one row: message, output, thinking and names.
pub(crate) type Entry = [String; 4];

pub(crate) fn entry(row: &Value) -> Option<Entry> {
    let mut names = String::new();
    let mut output = "";
    let mut thinking = row["thinking"].as_str().unwrap_or_default();
    let text = row["text"].as_str().unwrap_or_default();
    let message = match row["row"].as_str() {
        Some("user") => {
            names = row["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|file| file["name"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            text.to_owned()
        }
        Some("assistant") => text.to_owned(),
        Some("thinking") => {
            thinking = text;
            String::new()
        }
        Some("tool" | "command") => {
            let full = row["output"].as_str().unwrap_or_default();
            output = &full[full.ceil_char_boundary(full.len().saturating_sub(MAX_TOOL_OUTPUT))..];
            match row["command"].as_str() {
                Some(command) => command.to_owned(),
                None => {
                    let mut message = row["name"].as_str().unwrap_or_default().to_owned();
                    arguments(&row["input"], &mut message);
                    message
                }
            }
        }
        _ if !thinking.is_empty() => String::new(),
        _ => return None,
    };
    // Reserve the snippet marker in the derived text only. Like a space,
    // the control character already separates words for unicode61.
    Some([&message, output, thinking, &names].map(|text| text.replace('\u{1}', " ")))
}

/// Makes `entry` what the search has of a row. An entry that is right
/// already stays: replacing one costs far more than reading it.
pub(crate) fn put(
    conn: &Connection,
    mirror: bool,
    chat: &[u8],
    seq: i64,
    entry: Option<Entry>,
) -> Result<(), StoreError> {
    let now = conn
        .prepare_cached(
            "SELECT message,output,thinking,names FROM find_docs WHERE mirror=? AND chat=? AND seq=?",
        )?
        .query_row(params![mirror, chat, seq], |r| {
            Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?])
        })
        .optional()?;
    if now == entry {
        return Ok(());
    }
    if now.is_some() {
        conn.prepare_cached("DELETE FROM find_docs WHERE mirror=? AND chat=? AND seq=?")?
            .execute(params![mirror, chat, seq])?;
    }
    if let Some([message, output, thinking, names]) = entry {
        conn.prepare_cached(
            "INSERT INTO find_docs(mirror,chat,seq,message,output,thinking,names)
             VALUES(?,?,?,?,?,?,?)",
        )?
        .execute(params![mirror, chat, seq, message, output, thinking, names])?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub output: bool,
    pub thinking: bool,
    pub names: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Matches {
    pub chat: ChatId,
    pub rows: Vec<u64>,
    pub preview: String,
    pub count: u64,
}

/// One hit per row. Across chats only return the first row and count.
/// Fetch an excerpt for a selected row without loading a transcript blob.
pub fn search(
    conn: &Connection,
    chat: Option<ChatId>,
    query: &str,
    options: Options,
    selected: Option<u64>,
) -> Result<Vec<Matches>, StoreError> {
    // Decomposed accents must not split a word before unicode61 sees it.
    let terms =
        activity::search_terms(&query.replace(|c| ('\u{300}'..='\u{36f}').contains(&c), ""));
    let Some(words) = activity::fts_expression(&terms) else {
        return Ok(Vec::new());
    };
    let mut fields = vec!["message"];
    if options.output {
        fields.push("output");
    }
    if options.thinking {
        fields.push("thinking");
    }
    if options.names {
        fields.push("names");
    }
    let expression = format!("{{{}}} : ({words})", fields.join(" "));
    let mut stmt = conn.prepare_cached(
        "SELECT d.chat,d.seq,CASE WHEN d.seq=?3 THEN snippet(history_fts,-1,char(1),'','…',14) ELSE '' END
         FROM history_fts JOIN find_docs d ON d.id=-history_fts.rowid
         WHERE history_fts MATCH ?1 AND (?2 IS NULL OR d.chat=?2)
         AND CASE WHEN d.mirror THEN
            NOT EXISTS (SELECT 1 FROM chats c WHERE c.id=d.chat)
            AND EXISTS (SELECT 1 FROM mirrors m JOIN mirror_rows r ON r.chat=m.id AND r.seq=d.seq
                        WHERE m.id=d.chat AND d.seq<=m.rows AND r.owner_rev<=m.owner_rev)
         ELSE EXISTS (SELECT 1 FROM chats c WHERE c.id=d.chat AND c.arriving IS NULL AND d.seq<=c.rows) END
         ORDER BY d.chat,d.seq")?;
    let mut rows = stmt.query(params![
        expression,
        chat.as_ref().map(|id| id.as_bytes().as_slice()),
        selected.and_then(|seq| i64::try_from(seq).ok())
    ])?;
    let mut matches: Vec<Matches> = Vec::new();
    while let Some(row) = rows.next()? {
        let id = ChatId::from_slice(&row.get::<_, Vec<u8>>(0)?)
            .ok_or(StoreError::Refused("Invalid chat"))?;
        if matches.last().is_none_or(|m| m.chat != id) {
            matches.push(Matches {
                chat: id,
                rows: Vec::new(),
                count: 0,
                preview: String::new(),
            });
        }
        if let Some(hit) = matches.last_mut() {
            let seq = row.get::<_, i64>(1)? as u64;
            hit.count += 1;
            if chat.is_some() || hit.rows.is_empty() {
                hit.rows.push(seq);
            }
            if Some(seq) == selected {
                // FTS limits tokens, not characters. Keep the match visible
                // even after a very long token in a tool argument.
                let snippet: String = row.get(2)?;
                let before = snippet.split_once('\x01').map_or("", |(text, _)| text);
                let start = before.char_indices().rev().nth(99).map_or(0, |(i, _)| i);
                hit.preview = snippet[start..]
                    .chars()
                    .filter(|c| *c != '\x01')
                    .take(400)
                    .collect();
            }
        }
    }
    Ok(matches)
}
