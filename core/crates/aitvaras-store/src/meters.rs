//! How full a chat's context is and how fast its model answers, as its agent
//! said last (composer.md, "Usage").

use aitvaras_model::ChatId;
use rusqlite::{Connection, OptionalExtension, params};

use crate::chats::ChatRecord;
use crate::{Change, StoreError, WriteCtx, backends};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meter {
    /// Tokens in use; `None` while nobody knows.
    pub used: Option<u64>,
    pub window: Option<u64>,
    /// Tokens per second, of a local model.
    pub speed: Option<u32>,
}

/// Stores one report of the agent. What it leaves out stays as it was, except
/// another model's speed.
pub fn report(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    (agent, model): (&str, &str),
    context: Option<(u64, u64)>,
    speed: Option<u32>,
) -> Result<(), StoreError> {
    let small = |n: u64| n.min(i64::MAX as u64) as i64;
    let changed = ctx.conn().execute(
        "INSERT INTO chat_meters (chat, agent, model, used, \"window\", speed) \
         SELECT id, ?2, ?3, ?4, ?5, ?6 FROM chats WHERE id = ?1 \
         ON CONFLICT (chat) DO UPDATE SET \
           used = COALESCE(excluded.used, used), \
           \"window\" = COALESCE(excluded.\"window\", \"window\"), \
           speed = CASE WHEN agent = excluded.agent AND model = excluded.model \
             THEN COALESCE(excluded.speed, speed) ELSE excluded.speed END, \
           agent = excluded.agent, model = excluded.model",
        params![
            chat.as_bytes().as_slice(),
            agent,
            model,
            context.map(|(used, _)| small(used)),
            context.map(|(_, window)| small(window)),
            speed
        ],
    )?;
    if let Some((_, window)) = context {
        backends::save_window(ctx, agent, model, window)?;
    }
    if changed > 0 {
        ctx.changed(Change::Chat(chat));
    }
    Ok(())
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

/// What the chat shows now, for the agent and the model it runs on.
pub fn get(conn: &Connection, chat: &ChatRecord) -> Result<Meter, StoreError> {
    let agent = chat.running_agent();
    let (model, _) = chat.running_model();
    let stored = conn
        .prepare_cached(
            "SELECT agent, model, used, \"window\", speed FROM chat_meters WHERE chat = ?1",
        )?
        .query_row([chat.id.as_bytes().as_slice()], |row| {
            let size = |n: Option<i64>| n.map(|n| n.max(0) as u64);
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                Meter {
                    used: size(row.get(2)?),
                    window: size(row.get(3)?),
                    speed: row.get(4)?,
                },
            ))
        })
        .optional()?;
    match stored {
        Some((ran, meter)) if ran == (agent.to_owned(), model.clone()) => Ok(meter),
        stored => {
            let window = backends::window(conn, agent, &model)?;
            let used = match stored {
                // Another model may have less room than is in use; then only
                // its own report says what it makes of the chat.
                Some((_, meter)) => meter.used.filter(|used| window.is_some_and(|w| *used <= w)),
                // Nothing was said in it yet, except the first message.
                None => (chat.rows <= 1).then_some(0),
            };
            Ok(Meter {
                used,
                window,
                speed: None,
            })
        }
    }
}
