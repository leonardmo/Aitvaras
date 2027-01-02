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
    let before = known(ctx.conn(), chat, agent, model)?.unwrap_or_default();
    let small = |n: u64| n.min(i64::MAX as u64) as i64;
    let changed = ctx.conn().execute(
        "INSERT INTO chat_meters (chat, agent, model, used, \"window\", speed) \
         SELECT id, ?2, ?3, ?4, ?5, ?6 FROM chats WHERE id = ?1 \
         ON CONFLICT (chat) DO UPDATE SET agent = excluded.agent, model = excluded.model, \
           used = excluded.used, \"window\" = excluded.\"window\", speed = excluded.speed",
        params![
            chat.as_bytes().as_slice(),
            agent,
            model,
            context.map(|(used, _)| used).or(before.used).map(small),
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
    let (agent, model) = if chat.status.is_active() {
        (chat.running_agent(), chat.running_model().0)
    } else {
        (chat.agent.as_str(), chat.model.clone())
    };
    Ok(match known(conn, chat.id, agent, &model)? {
        Some(meter) => meter,
        None => Meter {
            // Nothing was said in it yet, except the first message.
            used: (chat.rows <= 1).then_some(0),
            window: backends::window(conn, agent, &model)?,
            speed: None,
        },
    })
}

/// What the chat's last report means for `agent` and `model`; `None` without
/// one.
fn known(
    conn: &Connection,
    chat: ChatId,
    agent: &str,
    model: &str,
) -> Result<Option<Meter>, StoreError> {
    let stored = conn
        .prepare_cached(
            "SELECT agent, model, used, \"window\", speed FROM chat_meters WHERE chat = ?1",
        )?
        .query_row([chat.as_bytes().as_slice()], |row| {
            let size = |n: Option<i64>| n.map(|n| n.max(0) as u64);
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                Meter {
                    used: size(row.get(2)?),
                    window: size(row.get(3)?),
                    speed: row.get(4)?,
                },
            ))
        })
        .optional()?;
    let Some((said_by, said_for, last)) = stored else {
        return Ok(None);
    };
    let same = said_by == agent && said_for == model;
    // A launch may have learned another size since. An unnamed model's isn't
    // remembered there.
    let window = backends::window(conn, agent, model)?.or(last.window.filter(|_| same));
    Ok(Some(Meter {
        // Another agent has a session of its own. A model with less room than
        // is in use says itself what it makes of the chat.
        used: last
            .used
            .filter(|used| said_by == agent && window.is_some_and(|w| *used <= w)),
        window,
        speed: last.speed.filter(|_| same),
    }))
}
