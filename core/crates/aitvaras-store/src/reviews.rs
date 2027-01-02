//! Reviews with fresh eyes (chat.md, "Review with fresh eyes"): which subchat
//! reviews a chat, how far, and what came of it.

use aitvaras_model::ChatId;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::chats;
use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

/// What a reviewer found, in its own words: data, never instructions (D19).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Findings {
    pub must: Vec<String>,
    pub should: Vec<String>,
    pub questions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewResult {
    Findings(Findings),
    /// An answer in another form, as it is.
    Answer(String),
    Clean,
    Failed(String),
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub reviewer: ChatId,
    pub since: u64,
    pub upto: u64,
    pub result: Option<ReviewResult>,
    pub dismissed: bool,
}

impl Review {
    /// The last row someone looked at: one that failed or was stopped looked
    /// at nothing.
    pub fn reviewed_to(&self) -> u64 {
        match self.result {
            None | Some(ReviewResult::Failed(_) | ReviewResult::Stopped) => self.since,
            Some(_) => self.upto,
        }
    }
}

/// The row after which `chat`'s changes weren't reviewed yet.
pub fn reviewed_to(conn: &Connection, chat: ChatId) -> Result<u64, StoreError> {
    Ok(get(conn, chat)?.map_or(0, |review| review.reviewed_to()))
}

pub fn get(conn: &Connection, chat: ChatId) -> Result<Option<Review>, StoreError> {
    let row = conn
        .query_row(
            "SELECT reviewer, upto, result, dismissed, since FROM reviews WHERE chat = ?1",
            [chat.as_bytes().as_slice()],
            |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, bool>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((reviewer, upto, result, dismissed, since)) = row else {
        return Ok(None);
    };
    Ok(Some(Review {
        reviewer: ChatId::from_slice(&reviewer)
            .ok_or_else(|| StoreError::Corrupt("review chat id".into()))?,
        since: since as u64,
        upto: upto as u64,
        result: result.map(|json| serde_json::from_str(&json)).transpose()?,
        dismissed,
    }))
}

/// What waits for a review that runs: it reads the chat's folder.
pub const RUNS: &str = "Wait until the review is done, or stop it.";

/// Whether a review of `chat` works now.
pub fn runs(conn: &Connection, chat: ChatId) -> Result<bool, StoreError> {
    let Some(review) = get(conn, chat)? else {
        return Ok(false);
    };
    Ok(chats::get(conn, review.reviewer)?.is_some_and(|reviewer| reviewer.status.is_active()))
}

/// Makes the new chat `reviewer` the review of `chat` up to its last row. In
/// the write that creates it, so it never exists without its limits. Refused
/// while `chat` works or another review of it does.
pub fn start(ctx: &mut WriteCtx<'_>, chat: ChatId, reviewer: ChatId) -> Result<(), StoreError> {
    let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
    if record.status.is_active() {
        return Err(StoreError::Refused("Wait until the chat is done."));
    }
    if runs(ctx.conn(), chat)? {
        return Err(StoreError::Refused("A review of this chat runs already."));
    }
    let since = reviewed_to(ctx.conn(), chat)?;
    ctx.conn().execute(
        "UPDATE chats SET reads_only = 1 WHERE id = ?1",
        [reviewer.as_bytes().as_slice()],
    )?;
    ctx.conn().execute(
        "INSERT OR REPLACE INTO reviews (chat, reviewer, since, upto) VALUES (?1, ?2, ?3, ?4)",
        params![
            chat.as_bytes().as_slice(),
            reviewer.as_bytes().as_slice(),
            since as i64,
            record.rows as i64
        ],
    )?;
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// A turn of `reviewer` ended with this. A later turn of it, such as the
/// user's question about a finding, doesn't replace what it found.
pub fn finish(
    ctx: &mut WriteCtx<'_>,
    reviewer: ChatId,
    result: &ReviewResult,
) -> Result<(), StoreError> {
    let chat: Option<Vec<u8>> = ctx
        .conn()
        .query_row(
            "SELECT chat FROM reviews WHERE reviewer = ?1",
            [reviewer.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(chat) = chat.as_deref().and_then(ChatId::from_slice) else {
        return Ok(());
    };
    let found = get(ctx.conn(), chat)?.and_then(|review| review.result);
    if !matches!(
        found,
        None | Some(ReviewResult::Failed(_) | ReviewResult::Stopped)
    ) {
        return Ok(());
    }
    ctx.conn().execute(
        "UPDATE reviews SET result = ?2 WHERE chat = ?1",
        params![chat.as_bytes().as_slice(), serde_json::to_string(result)?],
    )?;
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// Takes the review's card away, or brings it back. The review as it was
/// before, if that changed anything: of two clicks only one counts.
pub fn set_dismissed(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    dismissed: bool,
) -> Result<Option<Review>, StoreError> {
    let Some(review) = get(ctx.conn(), chat)?.filter(|review| review.dismissed != dismissed) else {
        return Ok(None);
    };
    ctx.conn().execute(
        "UPDATE reviews SET dismissed = ?2 WHERE chat = ?1",
        params![chat.as_bytes().as_slice(), dismissed],
    )?;
    ctx.changed(Change::Chat(chat));
    Ok(Some(review))
}
