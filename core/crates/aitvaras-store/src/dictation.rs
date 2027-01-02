//! What a chat is about, for writing its terms right when the user dictates
//! (voice-and-meetings.md, "Terms"). Only ever asked for the chat that the
//! message is for: nothing of a chat, a restricted one above all, gets into
//! another one this way.

use aitvaras_model::{ChatId, ProjectId};
use rusqlite::{Connection, OptionalExtension, params};

use crate::StoreError;

/// The chat's project, and what the user and the agent wrote in its last
/// `last` messages, with the names of attached files; the newest first. Also
/// of another device's chat, from its copy here. `None` if neither is here.
pub fn said(
    conn: &Connection,
    chat: ChatId,
    last: u32,
) -> Result<Option<(ProjectId, Vec<String>)>, StoreError> {
    let id = chat.as_bytes().as_slice();
    let of = |table: &str| {
        conn.query_row(
            &format!("SELECT project FROM {table} WHERE id = ?1"),
            params![id],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .optional()
    };
    let (project, rows) = match of("chats")? {
        Some(project) => (
            project,
            "transcript t JOIN chats c ON c.id = t.chat WHERE t.seq <= c.rows",
        ),
        None => match of("mirrors")? {
            Some(project) => (
                project,
                "mirror_rows t JOIN mirrors m ON m.id = t.chat \
                 WHERE t.seq <= m.rows AND t.owner_rev <= m.owner_rev",
            ),
            None => return Ok(None),
        },
    };
    let mut statement = conn.prepare(&format!(
        "SELECT coalesce(json_extract(t.row, '$.text'), ''), \
                (SELECT group_concat(json_extract(value, '$.name'), ' ') \
                 FROM json_each(t.row, '$.attachments')) \
         FROM {rows} AND t.chat = ?1 AND json_extract(t.row, '$.row') IN ('user', 'assistant') \
         ORDER BY t.seq DESC LIMIT ?2"
    ))?;
    let mut texts = Vec::new();
    for row in statement.query_map(params![id, last], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })? {
        let (text, files) = row?;
        texts.push(text);
        texts.extend(files);
    }
    let project = ProjectId::from_slice(&project).ok_or(StoreError::Refused("Invalid project"))?;
    Ok(Some((project, texts)))
}
