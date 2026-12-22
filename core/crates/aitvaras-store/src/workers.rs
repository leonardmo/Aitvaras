//! Device-local worker drafts and durable delivery receipts.
use crate::{Change, StoreError, WriteCtx, chats};
use aitvaras_model::{ChatId, ProjectId, conversation};
use rusqlite::{Connection, OptionalExtension, params};

pub fn creator(c: &Connection, id: ChatId) -> Result<Option<ChatId>, StoreError> {
    let bytes: Option<Vec<u8>> = c
        .query_row(
            "SELECT creator FROM worker_starts WHERE worker=?1 AND started=1",
            [id.as_bytes().as_slice()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(bytes.as_deref().and_then(ChatId::from_slice))
}

pub fn started(c: &Connection, id: ChatId) -> Result<bool, StoreError> {
    Ok(outcome(c, id)? == Some(true))
}

pub fn outcome(c: &Connection, id: ChatId) -> Result<Option<bool>, StoreError> {
    Ok(c.query_row(
        "SELECT started FROM worker_starts WHERE worker=?1",
        [id.as_bytes().as_slice()],
        |r| r.get(0),
    )
    .optional()?)
}

pub fn record_rejection(
    ctx: &mut WriteCtx<'_>,
    creator: ChatId,
    id: ChatId,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT INTO worker_starts VALUES(?1,?2,0)",
        [id.as_bytes().as_slice(), creator.as_bytes().as_slice()],
    )?;
    Ok(())
}

pub fn record_start(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    creator: ChatId,
    id: ChatId,
    brief: &str,
) -> Result<uuid::Uuid, StoreError> {
    // A receipt must never outlive the only copy of the approved input.
    let queued = crate::turns::enqueue(ctx, id, brief)?;
    ctx.conn().execute(
        "INSERT INTO worker_starts VALUES(?1,?2,1)",
        [id.as_bytes().as_slice(), creator.as_bytes().as_slice()],
    )?;
    ctx.set_grant(&conversation::grants(project, creator, id)[0], true)?;
    Ok(queued)
}

/// The user's approved worker goes to the device `mesh_id`.
pub fn record_sent(
    ctx: &mut WriteCtx<'_>,
    creator: ChatId,
    worker: ChatId,
    mesh_id: &str,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT OR IGNORE INTO sent_workers (worker, creator, mesh_id) VALUES (?1, ?2, ?3)",
        params![
            worker.as_bytes().as_slice(),
            creator.as_bytes().as_slice(),
            mesh_id.to_ascii_lowercase()
        ],
    )?;
    Ok(())
}

/// Whether `creator` here started a worker on `mesh_id`: `worker`, or any.
pub fn sent_to(
    c: &Connection,
    creator: ChatId,
    worker: Option<ChatId>,
    mesh_id: &str,
) -> Result<bool, StoreError> {
    Ok(c.prepare_cached(
        "SELECT 1 FROM sent_workers WHERE creator = ?1 AND mesh_id = ?2 \
         AND (?3 IS NULL OR worker = ?3)",
    )?
    .exists(params![
        creator.as_bytes().as_slice(),
        mesh_id.to_ascii_lowercase(),
        worker.as_ref().map(|id| id.as_bytes().as_slice())
    ])?)
}

pub fn card(c: &Connection, creator: ChatId) -> Result<Option<String>, StoreError> {
    Ok(c.query_row(
        "SELECT card FROM worker_cards WHERE creator=?1",
        [creator.as_bytes().as_slice()],
        |r| r.get(0),
    )
    .optional()?)
}

pub fn pending(c: &Connection, creator: ChatId) -> Result<bool, StoreError> {
    Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM worker_cards WHERE creator=?1 AND json_extract(card,'$.state') IN ('draft','waiting','starting'))",[creator.as_bytes().as_slice()],|r|r.get(0))?)
}

pub fn waiting(c: &Connection) -> Result<Vec<String>, StoreError> {
    let mut q=c.prepare_cached("SELECT card FROM worker_cards WHERE json_extract(card,'$.state') IN ('waiting','starting')")?;
    Ok(q.query_map([], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn stage(
    ctx: &mut WriteCtx<'_>,
    creator: ChatId,
    worker: ChatId,
    card: String,
) -> Result<(), StoreError> {
    ctx.conn().execute("DELETE FROM worker_cards WHERE creator=?1 AND json_extract(card,'$.state') IN ('started','failed')",[creator.as_bytes().as_slice()])?;
    if self::card(ctx.conn(), creator)?.is_some() {
        return Err(StoreError::Refused(
            "Review the existing worker card first.",
        ));
    }
    ctx.conn().execute(
        "INSERT INTO worker_cards VALUES(?1,?2,?3)",
        params![
            creator.as_bytes().as_slice(),
            worker.as_bytes().as_slice(),
            card
        ],
    )?;
    ctx.changed(Change::Chat(creator));
    Ok(())
}

pub fn replace(
    ctx: &mut WriteCtx<'_>,
    creator: ChatId,
    before: &str,
    after: Option<String>,
) -> Result<(), StoreError> {
    if chats::get(ctx.conn(), creator)?.is_none_or(|r| r.status == chats::ChatStatus::Moving) {
        return Err(StoreError::Refused("Creator unavailable"));
    }
    let id = creator.as_bytes().as_slice();
    let n = match after {
        Some(next) => ctx.conn().execute(
            "UPDATE worker_cards SET card=?3 WHERE creator=?1 AND card=?2",
            params![id, before, next],
        )?,
        None => ctx.conn().execute(
            "DELETE FROM worker_cards WHERE creator=?1 AND card=?2",
            params![id, before],
        )?,
    };
    if n != 1 {
        return Err(StoreError::Refused("Worker card changed"));
    }
    ctx.changed(Change::Chat(creator));
    Ok(())
}
