//! How full a chat's context is and how fast its model answers, as its agent
//! said last (composer.md, "Usage").

use aitvaras_model::ChatId;
use rusqlite::{Connection, OptionalExtension, params};

use crate::chats::{self, ChatRecord};
use crate::{Change, StoreError, WriteCtx, backends};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meter {
    /// Tokens in use; `None` while nobody knows.
    pub used: Option<u64>,
    pub window: Option<u64>,
    /// Tokens per second, of a local model.
    pub speed: Option<u32>,
}

/// Stores one report of the agent. What it leaves out stays as the chat showed
/// it on this model.
pub fn report(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    (agent, model): (&str, &str),
    context: Option<(u64, u64)>,
    speed: Option<u32>,
) -> Result<(), StoreError> {
    if let Some((_, window)) = context {
        backends::save_window(ctx, agent, model, window)?;
    }
    let Some(record) = chats::get(ctx.conn(), chat)? else {
        return Ok(());
    };
    let last = last(ctx.conn(), chat)?;
    // As it was said, also where this model has less room: another one may
    // run after all.
    let used = (last.as_ref())
        .filter(|(by, ..)| by == agent)
        .and_then(|(.., last)| last.used);
    let before = meter(ctx.conn(), &record, last, agent, model)?;
    let small = |n: u64| n.min(i64::MAX as u64) as i64;
    let changed = ctx.conn().execute(
        "INSERT INTO chat_meters (chat, agent, model, used, \"window\", speed) \
         SELECT id, ?2, ?3, ?4, ?5, ?6 FROM chats WHERE id = ?1 \
         ON CONFLICT (chat) DO UPDATE SET agent = excluded.agent, model = excluded.model, \
           used = excluded.used, \"window\" = excluded.\"window\", speed = excluded.speed \
         WHERE (chat_meters.agent, chat_meters.model, chat_meters.used, \
             chat_meters.\"window\", chat_meters.speed) \
           IS NOT (excluded.agent, excluded.model, excluded.used, excluded.\"window\", \
             excluded.speed)",
        params![
            chat.as_bytes().as_slice(),
            agent,
            model,
            context.map(|(used, _)| used).or(used).map(small),
            context
                .map(|(_, window)| window)
                .or(before.window)
                .map(small),
            speed.or(before.speed)
        ],
    )?;
    if changed > 0 {
        ctx.changed(Change::Chat(chat));
    }
    Ok(())
}

/// The chat's agent runs on `model` from now on: a turn begins, or its
/// process started, with `window` where the launch knows it.
pub fn launched(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    (agent, model): (&str, &str),
    window: Option<u64>,
) -> Result<(), StoreError> {
    if let Some(window) = window {
        backends::save_window(ctx, agent, model, window)?;
    }
    report(ctx, chat, (agent, model), None, None)
}

/// The context was compacted: how much is left comes with the next report.
pub fn compacted(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chat_meters SET used = NULL WHERE chat = ?1",
        [chat.as_bytes().as_slice()],
    )?;
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// What the chat shows now: for what its turn runs on, and between turns for
/// what the next one will.
pub fn get(conn: &Connection, chat: &ChatRecord) -> Result<Meter, StoreError> {
    let last = last(conn, chat.id)?;
    if !chat.status.is_active() {
        return meter(conn, chat, last, &chat.agent, &chat.model);
    }
    // Another model picked meanwhile is for the next turn.
    let agent = chat.running_agent();
    let model = match &last {
        Some((by, model, _)) if by == agent => model.clone(),
        _ => chat.running_model().0,
    };
    meter(conn, chat, last, agent, &model)
}

/// A chat's last report: its agent, its model and what they said.
type Last = Option<(String, String, Meter)>;

fn last(conn: &Connection, chat: ChatId) -> Result<Last, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT agent, model, used, \"window\", speed FROM chat_meters WHERE chat = ?1",
        )?
        .query_row([chat.as_bytes().as_slice()], |row| {
            let size = |n: Option<i64>| n.map(|n| n.max(0) as u64);
            let meter = Meter {
                used: size(row.get(2)?),
                window: size(row.get(3)?),
                speed: row.get(4)?,
            };
            Ok((row.get(0)?, row.get(1)?, meter))
        })
        .optional()?)
}

/// What the last report means for `agent` and `model`.
fn meter(
    conn: &Connection,
    chat: &ChatRecord,
    last: Last,
    agent: &str,
    model: &str,
) -> Result<Meter, StoreError> {
    let window = backends::window(conn, agent, model)?;
    // Nothing was said in it yet, except the first message.
    let empty = (chat.rows <= 1).then_some(0);
    let Some((by, of, last)) = last else {
        return Ok(Meter {
            used: empty,
            window,
            speed: None,
        });
    };
    let same = by == agent && of == model;
    // A launch may have learned another size since. An unnamed model's isn't
    // remembered there.
    let window = window.or(last.window.filter(|_| same));
    // Another agent has a session of its own. A model with less room than is
    // in use says itself what it makes of the chat.
    let fits = |used: &u64| window.is_some_and(|window| *used <= window);
    Ok(Meter {
        used: (last.used)
            .filter(|used| by == agent && fits(used))
            .or(empty),
        window,
        speed: last.speed.filter(|_| same),
    })
}
