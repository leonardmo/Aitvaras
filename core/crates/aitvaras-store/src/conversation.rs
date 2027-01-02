//! Durable D34 mailbox. A delivery receipt lives with the chat it addresses,
//! even after Move. Never use mirrored or arriving rows as an inbox.
use crate::{StoreError, WriteCtx, chats, mirrors, ops, subchats};
use aitvaras_model::{
    ChatId, ProjectId,
    conversation::{Message, Status, Topic, UNDER, grants},
};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

const CLOSED: &str = "conversationClosed";

const FILTER: &str =
    "CASE WHEN json_valid(row) THEN json_extract(row,'$.row') = 'conversation' ELSE 0 END";

pub fn permission(
    conn: &Connection,
    project: ProjectId,
    a: ChatId,
    b: ChatId,
    expected: Option<&str>,
) -> Result<Option<String>, StoreError> {
    if expected.is_none_or(|version| version == UNDER)
        && (subchats::is_under(conn, a, b)? || subchats::is_under(conn, b, a)?)
    {
        return Ok(Some(UNDER.into()));
    }
    for grant in grants(project, a, b) {
        if ops::has_grant(conn, &grant)? {
            let entity = ops::grant_entity(&grant);
            let version:String=conn.query_row("SELECT printf('%s/%lld/%lld/%s',hex(entity),wall,counter,hex(device)) FROM registers WHERE kind='grant' AND entity=?1 AND field='active'",[entity.as_bytes().as_slice()],|r|r.get(0))?;
            if expected.is_none_or(|v| v == version) {
                return Ok(Some(version));
            }
        }
    }
    Ok(None)
}

pub fn find(
    conn: &Connection,
    chat: ChatId,
    id: Uuid,
) -> Result<Option<(u64, Message)>, StoreError> {
    let sql = format!(
        "SELECT seq,json_extract(row,'$.message') FROM transcript WHERE {FILTER} AND chat=?1 AND json_extract(row,'$.message.id')=?2"
    );
    let row: Option<(u64, String)> = conn
        .query_row(
            &sql,
            params![chat.as_bytes().as_slice(), id.to_string()],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)),
        )
        .optional()?;
    row.map(|(seq, json)| Ok((seq, serde_json::from_str(&json)?)))
        .transpose()
}

/// Only live mail needs retrying. The index excludes ordinary transcript rows.
pub fn pending(
    conn: &Connection,
    chat: Option<ChatId>,
) -> Result<Vec<(ChatId, Message)>, StoreError> {
    let sql=format!("SELECT chat,json_extract(row,'$.message') FROM transcript JOIN chats ON chats.id=transcript.chat
        WHERE {FILTER} AND arriving IS NULL AND status!='moving'
        AND (?1 IS NULL OR chat=?1) AND (json_extract(row,'$.message.reported')=0
        OR json_extract(row,'$.message.status') IN ('queued','delivered')) ORDER BY chat,seq");
    let mut statement = conn.prepare_cached(&sql)?;
    let mut rows = statement.query([chat.map(|id| id.as_bytes().to_vec())])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let chat = ChatId::from_slice(&row.get::<_, Vec<u8>>(0)?)
            .ok_or(StoreError::Refused("invalid mailbox"))?;
        out.push((chat, serde_json::from_str(&row.get::<_, String>(1)?)?));
    }
    Ok(out)
}

/// Inbox and outbox updates that can start a turn. A receipt is final
/// only when the agent accepted the input, not when the owner stored it.
pub fn wakes(chat: ChatId, m: &Message) -> bool {
    !m.reported
        && if m.source == chat {
            m.draft.wake_on_receipt && matches!(m.status, Status::Received | Status::Failed)
        } else {
            m.draft.chat == chat
                && m.status == Status::Delivered
                && m.draft.kind != aitvaras_model::conversation::Kind::Info
        }
}

pub fn ready(conn: &Connection, record: &chats::ChatRecord) -> Result<Option<Uuid>, StoreError> {
    let chat = record.id;
    if record.automation_paused
        || record.archived
        || record.status != chats::ChatStatus::Idle
        || crate::turns::next_ready(conn, chat)?.is_some()
    {
        return Ok(None);
    }
    for (_, m) in pending(conn, Some(chat))? {
        if wakes(chat, &m)
            && m.project == record.project
            && (m.source == chat || allowed(conn, &m)?)
        {
            return Ok(Some(m.id));
        }
    }
    Ok(None)
}

/// Incoming mail is not a new turn. Continue and Retry still name the
/// preceding stopped row even when messages arrived in the meantime.
pub fn last_turn_row(conn: &Connection, chat: ChatId) -> Result<u64, StoreError> {
    // A failed Move can append a notice after a usage limit. Look past
    // such notices only for an outstanding usage-limit stop. Launch
    // failures and restart notices are themselves actionable rows.
    let sql = format!(
        "SELECT seq, row FROM transcript WHERE chat=?1 AND NOT ({FILTER}) ORDER BY seq DESC"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    let mut rows = statement.query([chat.as_bytes().as_slice()])?;
    let mut last = None;
    while let Some(row) = rows.next()? {
        let seq = row.get::<_, i64>(0)? as u64;
        last.get_or_insert(seq);
        let json = row.get::<_, String>(1)?;
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&json) else {
            break;
        };
        if value["stopped"].get("usage_limit").is_some() {
            return Ok(seq);
        }
        if value.get("notice").is_none() {
            break;
        }
    }
    Ok(last.unwrap_or(0))
}

pub fn known_contact(conn: &Connection, a: ChatId, b: ChatId) -> Result<bool, StoreError> {
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM transcript WHERE {FILTER} AND chat=?1 AND
        (json_extract(row,'$.message.source')=?2 OR json_extract(row,'$.message.draft.chat')=?2))"
    );
    Ok(
        conn.query_row(&sql, params![a.as_bytes().as_slice(), b.to_string()], |r| {
            r.get(0)
        })?,
    )
}

/// A Move can beat the grant's sync operation. An unknown register is
/// neither authority to deliver nor evidence of revocation.
pub fn delivery_allowed(conn: &Connection, m: &Message) -> Result<Option<bool>, StoreError> {
    if allowed(conn, m)? {
        return Ok(Some(true));
    }
    let mut parts = m.permission.split('/');
    let (Some(entity), Some(wall), Some(counter), Some(device)) = (
        parts.next(),
        parts.next().and_then(|v| v.parse::<i64>().ok()),
        parts.next().and_then(|v| v.parse::<i64>().ok()),
        parts.next(),
    ) else {
        return Ok(Some(false));
    };
    let current: Option<bool> = conn
        .query_row(
            "SELECT (wall,counter,hex(device)) >= (?2,?3,?4) FROM registers
         WHERE kind='grant' AND hex(entity)=?1 AND field='active'",
            params![entity, wall, counter, device],
            |r| r.get(0),
        )
        .optional()?;
    Ok(current.unwrap_or(false).then_some(false))
}

pub fn allowed(conn: &Connection, m: &Message) -> Result<bool, StoreError> {
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM registers WHERE kind='toolMark' AND entity=?1 AND field=?2)",
        params![m.id.as_bytes().as_slice(), CLOSED],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(false);
    }
    // What the app wrote about a subchat outlives it.
    let report = matches!(m.draft.topic, Some(Topic::Report { .. }));
    for (id, other) in [(m.source, m.draft.chat), (m.draft.chat, m.source)] {
        let gone = report && id == m.source;
        // Mail waits for a parent until it is back from the archive.
        let stays = gone || (m.permission == UNDER && subchats::is_under(conn, other, id)?);
        if (!gone && mirrors::is_deleted(conn, id)?)
            || chats::get(conn, id)?
                // A review is asked by nobody, and tells nobody, but the user.
                .is_some_and(|c| c.reads_only || (!stays && c.archived) || c.project != m.project)
            || (!mirrors::owns(conn, id)?
                && mirrors::get(conn, id)?.is_some_and(|copy| {
                    (!stays && copy.head.archived == Some(true)) || copy.head.project != m.project
                }))
        {
            return Ok(false);
        }
    }
    Ok(permission(conn, m.project, m.source, m.draft.chat, Some(&m.permission))?.is_some())
}

fn write(ctx: &mut WriteCtx<'_>, chat: ChatId, seq: u64, m: &Message) -> Result<(), StoreError> {
    let json = serde_json::json!({"row":"conversation","message":m});
    chats::write_rows(ctx, chat, &[(seq, json.to_string())])?;
    Ok(())
}

pub fn insert(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    expected_rows: u64,
    m: &Message,
) -> Result<Status, StoreError> {
    let conn = ctx.conn();
    let record = chats::get(conn, chat)?.ok_or(StoreError::NotFound("chat"))?;
    let sending = chat == m.source;
    if record.status == chats::ChatStatus::Moving
        || record.project != m.project
        || record.rows != expected_rows
        || !m.draft.valid(m.source)
        || !allowed(conn, m)?
        || m.reported
        || (sending && (!record.status.is_active() || m.status != Status::Queued))
        || (!sending && (chat != m.draft.chat || m.status != Status::Delivered))
        // Only the app of a subchat's own device writes these, to its parent.
        || (m.draft.topic.is_some()
            && (sending || !subchats::is_under(conn, m.source, m.draft.chat)?))
    {
        return Err(StoreError::Refused("Conversation unavailable"));
    }
    if let Some((_, old)) = find(conn, chat, m.id)? {
        if old.source != m.source || old.draft != m.draft || old.permission != m.permission {
            return Err(StoreError::Refused("Conflicting message"));
        }
        return Ok(old.status);
    }
    if let Some(reply) = m.draft.reply_to {
        let (_, previous) =
            find(conn, chat, reply)?.ok_or(StoreError::NotFound("reply reference"))?;
        if previous.source != m.draft.chat
            || previous.draft.chat != m.source
            || matches!(previous.status, Status::Failed | Status::Cancelled)
        {
            return Err(StoreError::Refused("Invalid reply reference"));
        }
    }
    write(ctx, chat, record.rows + 1, m)?;
    Ok(m.status)
}

/// Advance only the copy read by this attempt. A late acknowledgement
/// cannot resurrect a cancelled message or overwrite a newer receipt.
pub fn advance(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    old: &Message,
    status: Status,
    reported: bool,
) -> Result<bool, StoreError> {
    if chats::get(ctx.conn(), chat)?.is_none_or(|r| r.status == chats::ChatStatus::Moving) {
        return Ok(false);
    }
    let Some((seq, mut m)) = find(ctx.conn(), chat, old.id)? else {
        return Ok(false);
    };
    if m.status != old.status || m.permission != old.permission {
        return Ok(false);
    }
    m.status = status;
    m.reported = reported;
    write(ctx, chat, seq, &m)?;
    if let (Some(Topic::Question { ask } | Topic::Proposal { ask }), Status::Received) =
        (m.draft.topic, status)
    {
        subchats::seen(ctx, chat, ask)?;
    }
    Ok(true)
}

/// How a chat ends for the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Archived,
    Deleted,
}

pub fn close(ctx: &mut WriteCtx<'_>, chat: ChatId, end: End) -> Result<(), StoreError> {
    for (owner, m) in pending(ctx.conn(), None)? {
        let other = if m.source == chat {
            m.draft.chat
        } else {
            m.source
        };
        // An archived parent keeps its mail, and a report its reader.
        if m.permission == UNDER
            && ((end == End::Archived && subchats::is_under(ctx.conn(), other, chat)?)
                || (m.source == chat && matches!(m.draft.topic, Some(Topic::Report { .. }))))
        {
            continue;
        }
        if (m.source == chat || m.draft.chat == chat)
            && matches!(m.status, Status::Queued | Status::Delivered)
        {
            // A local recipient can acknowledge between delivery polls.
            // Settle that receipt before archive or deletion hides the row.
            if owner == m.source
                && find(ctx.conn(), m.draft.chat, m.id)?.is_some_and(|(_, receipt)| {
                    receipt.status == Status::Received
                        && receipt.source == owner
                        && receipt.draft == m.draft
                        && receipt.permission == m.permission
                })
            {
                advance(ctx, owner, &m, Status::Received, false)?;
                continue;
            }
            // A project grant survives archive. The other owner may already
            // have the message even if its receipt hasn't arrived. Sync only
            // an opaque message tombstone, independent of transcript mirrors.
            if (m.dispatched || m.status == Status::Delivered) && owner == chat {
                ctx.local_op(ops::EntityKind::ToolMark, m.id, CLOSED, true.into())?;
            }
            advance(ctx, owner, &m, Status::Failed, false)?;
        }
    }
    for grant in ops::active_grants(ctx.conn())? {
        if grant
            .tool
            .starts_with(&format!("{}/", aitvaras_model::conversation::SEND))
            && grant.tool.split('/').skip(1).any(|s| s == chat.to_string())
        {
            ctx.set_grant(&grant, false)?;
        }
    }
    Ok(())
}

pub fn dispatch(ctx: &mut WriteCtx<'_>, m: &Message) -> Result<bool, StoreError> {
    if chats::get(ctx.conn(), m.source)?.is_none_or(|r| r.status == chats::ChatStatus::Moving) {
        return Ok(false);
    }
    let Some((seq, mut current)) = find(ctx.conn(), m.source, m.id)? else {
        return Ok(false);
    };
    if current != *m || m.status != Status::Queued {
        return Ok(false);
    }
    if !current.dispatched {
        current.dispatched = true;
        write(ctx, m.source, seq, &current)?;
    }
    Ok(true)
}
