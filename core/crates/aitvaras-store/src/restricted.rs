//! Restricted chats (D20; local-models.md, "Restricted chats"): the mark on a
//! chat whose text no cloud model may get, and the one check that every way
//! out of a chat passes.
//!
//! - The chat's own model: [`may_run`], before anything is sent to it.
//! - Another chat (reading, a message, a brief, going on from a copy):
//!   [`pass`], in the write that comes before the text is handed over. It
//!   refuses, or marks the chat that gets the text.
//! - The web: [`may_browse`], for every launch.
//! - Memories: [`pass`] before a chat gets a sensitive one, [`restrict`] in
//!   the write in which its agent saves one.
//! - Lists show [`HIDDEN_TITLE`] in place of the title.
//!
//! The mark is part of the chat: it goes with mirrors and Moves, and a device
//! that doesn't know it gets neither.

use aitvaras_model::ChatId;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

/// What lists show agents of a restricted chat.
pub const HIDDEN_TITLE: &str = "Hidden chat";

/// Why a restricted chat doesn't run on a cloud model.
pub const NEEDS_LOCAL: &str = "This chat has sensitive text, so it runs only on a model that counts \
     as local, and this one doesn't now. Check its server, pick another model or start a new chat.";

const HIDDEN: &str = "This chat is hidden from you.";

/// A chat's mark, as it travels with the chat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    /// No text of it reaches a cloud model.
    pub restricted: bool,
    /// The user's word on sensitive memories, and text of restricted chats,
    /// here although the chat has web access; `None` before they were asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<bool>,
}

impl Mark {
    /// What a subchat gets of it with its brief. The user's yes about the
    /// web was for the parent alone; their no holds here too.
    pub fn for_subchat(self) -> Self {
        Mark {
            web: self.web.filter(|yes| !yes),
            ..self
        }
    }
}

impl Mark {
    /// The mark of a copy whose owner didn't say.
    pub const UNKNOWN: Self = Mark {
        restricted: true,
        web: None,
    };
}

/// What a chat's agent runs with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reach {
    /// Its model counts as local.
    pub local: bool,
    /// It can search the web or open pages.
    pub web: bool,
}

/// What a chat may get of sensitive memories and restricted text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Its model counts as cloud.
    Never,
    /// The user said no. It holds for the chat, without web access too.
    Refused,
    /// Not now: its model's server doesn't answer.
    NotAllowed,
    /// Not before the user said yes: it has web access.
    Ask,
    Open,
}

/// What the chat with `mark` may get while its agent runs with `reach`.
pub fn access(mark: Mark, reach: Reach) -> Access {
    match (reach.local, reach.web, mark.web) {
        (false, _, _) => Access::Never,
        (true, _, Some(false)) => Access::Refused,
        (true, true, None) => Access::Ask,
        (true, false, None) | (true, _, Some(true)) => Access::Open,
    }
}

/// Whether a chat with `mark` may have web access: a restricted one only
/// with the user's yes.
pub fn may_browse(mark: Mark) -> bool {
    !mark.restricted || mark.web == Some(true)
}

/// Whether the chat's own text may go to its model.
pub fn may_run(mark: Mark, local: bool) -> Result<(), StoreError> {
    if mark.restricted && !local {
        return Err(StoreError::Refused(NEEDS_LOCAL));
    }
    Ok(())
}

/// The mark of a chat of this device's own, arriving ones included.
pub fn mark(conn: &rusqlite::Connection, chat: ChatId) -> Result<Mark, StoreError> {
    conn.prepare_cached("SELECT restricted, web_answer FROM chats WHERE id = ?1")?
        .query_row([chat.as_bytes().as_slice()], |row| {
            Ok(Mark {
                restricted: row.get(0)?,
                web: row.get(1)?,
            })
        })
        .optional()?
        .ok_or(StoreError::NotFound("chat"))
}

/// Before text of a chat goes to the chat `to`, whose agent runs with
/// `reach`: where the source is restricted, this refuses or restricts `to`.
/// Hand the text over only once the write is done.
pub fn pass(
    ctx: &mut WriteCtx<'_>,
    restricted: bool,
    to: ChatId,
    reach: Reach,
) -> Result<(), StoreError> {
    if !restricted {
        return Ok(());
    }
    if access(mark(ctx.conn(), to)?, reach) != Access::Open {
        return Err(StoreError::Refused(HIDDEN));
    }
    restrict(ctx, to)
}

/// Restricts a chat of this device's own.
pub fn restrict(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    let web = mark(ctx.conn(), chat)?.web;
    set(
        ctx,
        chat,
        Mark {
            restricted: true,
            web,
        },
    )
}

/// Stores the user's answer about sensitive text here. Only what they said on
/// the card gets here. The first answer holds for the chat.
pub fn answer(ctx: &mut WriteCtx<'_>, chat: ChatId, yes: bool) -> Result<(), StoreError> {
    let own = mark(ctx.conn(), chat)?;
    let web = own.web.or(Some(yes));
    set(ctx, chat, Mark { web, ..own })
}

/// Lifts the restriction, on the user's word only. Their answer about the web
/// stays, and sensitive text that comes in later restricts the chat again.
pub fn lift(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    let web = mark(ctx.conn(), chat)?.web;
    set(
        ctx,
        chat,
        Mark {
            restricted: false,
            web,
        },
    )
}

/// Gives the chat the mark of the one it continues, or never less than its
/// own.
pub fn inherit(ctx: &mut WriteCtx<'_>, chat: ChatId, from: Mark) -> Result<(), StoreError> {
    let own = mark(ctx.conn(), chat)?;
    set(
        ctx,
        chat,
        Mark {
            restricted: own.restricted || from.restricted,
            web: own.web.or(from.web),
        },
    )
}

/// Copies of the chat are ordered by when it last changed, so a new mark
/// makes it newer.
fn set(ctx: &mut WriteCtx<'_>, chat: ChatId, new: Mark) -> Result<(), StoreError> {
    if mark(ctx.conn(), chat)? == new {
        return Ok(());
    }
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "UPDATE chats SET restricted = ?2, web_answer = ?3, \
         updated_ms = MAX(updated_ms + 1, ?4) WHERE id = ?1",
        params![chat.as_bytes().as_slice(), new.restricted, new.web, now],
    )?;
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(chat));
    Ok(())
}
