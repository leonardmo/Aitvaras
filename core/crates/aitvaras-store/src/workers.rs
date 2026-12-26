//! Start cards of subchats and durable delivery receipts.
use crate::{Change, StoreError, WriteCtx, chats};
use aitvaras_model::ChatId;
use rusqlite::{Connection, OptionalExtension, params};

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

/// Queues the brief of a subchat that was just created and puts it under
/// its parent, which is on `device` (`None`: here) and stands as in `state`.
pub fn record_start(
    ctx: &mut WriteCtx<'_>,
    creator: ChatId,
    id: ChatId,
    brief: &str,
    device: Option<&str>,
    state: Option<&crate::subchats::ParentState>,
) -> Result<uuid::Uuid, StoreError> {
    // A receipt must never outlive the only copy of the approved input.
    let queued = crate::turns::enqueue(ctx, id, brief)?;
    ctx.conn().execute(
        "INSERT INTO worker_starts VALUES(?1,?2,1)",
        [id.as_bytes().as_slice(), creator.as_bytes().as_slice()],
    )?;
    crate::subchats::attach(ctx, id, creator, device, state)?;
    Ok(queued)
}

/// At most this many cards of a chat wait at once.
pub const MAX_CARDS: usize = 8;

/// The chat's cards, the oldest first.
pub fn cards(c: &Connection, creator: ChatId) -> Result<Vec<String>, StoreError> {
    let mut q = c.prepare_cached(
        "SELECT card FROM subchat_cards WHERE creator=?1 ORDER BY created_ms, worker",
    )?;
    Ok(q.query_map([creator.as_bytes().as_slice()], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub fn card(c: &Connection, creator: ChatId, worker: ChatId) -> Result<Option<String>, StoreError> {
    Ok(c.query_row(
        "SELECT card FROM subchat_cards WHERE creator=?1 AND worker=?2",
        [creator.as_bytes().as_slice(), worker.as_bytes().as_slice()],
        |r| r.get(0),
    )
    .optional()?)
}

pub fn pending(c: &Connection, creator: ChatId) -> Result<bool, StoreError> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM subchat_cards WHERE creator=?1 \
         AND json_extract(card,'$.state') IN ('draft','waiting','starting'))",
        [creator.as_bytes().as_slice()],
        |r| r.get(0),
    )?)
}

pub fn waiting(c: &Connection) -> Result<Vec<String>, StoreError> {
    let mut q = c.prepare_cached(
        "SELECT card FROM subchat_cards \
         WHERE json_extract(card,'$.state') IN ('waiting','starting') \
         ORDER BY created_ms, worker",
    )?;
    Ok(q.query_map([], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

/// Takes back every approved start its device hasn't claimed yet.
pub fn cancel_waiting(ctx: &mut WriteCtx<'_>, creator: ChatId) -> Result<(), StoreError> {
    ctx.conn().execute(
        "DELETE FROM subchat_cards WHERE creator=?1 AND json_extract(card,'$.state')='waiting'",
        [creator.as_bytes().as_slice()],
    )?;
    ctx.changed(Change::Chat(creator));
    Ok(())
}

pub fn stage(
    ctx: &mut WriteCtx<'_>,
    creator: ChatId,
    worker: ChatId,
    card: String,
) -> Result<(), StoreError> {
    if crate::subchats::parent(ctx.conn(), creator)?.is_some() {
        return Err(StoreError::Refused("A subchat can't start subchats."));
    }
    ctx.conn().execute(
        "DELETE FROM subchat_cards WHERE creator=?1 \
         AND json_extract(card,'$.state') IN ('started','failed')",
        [creator.as_bytes().as_slice()],
    )?;
    if cards(ctx.conn(), creator)?.len() >= MAX_CARDS {
        return Err(StoreError::Refused(
            "Eight subchats already wait for their start. The user has to answer those first.",
        ));
    }
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "INSERT INTO subchat_cards (worker, creator, card, created_ms) VALUES (?1, ?2, ?3, ?4)",
        params![
            worker.as_bytes().as_slice(),
            creator.as_bytes().as_slice(),
            card,
            now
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
        return Err(StoreError::Refused("The chat is moving or gone."));
    }
    let id = creator.as_bytes().as_slice();
    let n = match after {
        Some(next) => ctx.conn().execute(
            "UPDATE subchat_cards SET card=?3 WHERE creator=?1 AND card=?2",
            params![id, before, next],
        )?,
        None => ctx.conn().execute(
            "DELETE FROM subchat_cards WHERE creator=?1 AND card=?2",
            params![id, before],
        )?,
    };
    if n != 1 {
        return Err(StoreError::Refused("The start card changed."));
    }
    ctx.changed(Change::Chat(creator));
    Ok(())
}
