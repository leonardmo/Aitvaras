//! Approval cards (D14). A card is decided at most once: every decision is
//! a compare-and-set from `pending`, so an approval racing a Stop or a second
//! click has exactly one winner.

use aitvaras_model::{
    ApprovalCard, CardId, CardState, ChatId, CommandWarning, DefinitionHash, InvocationId,
    is_memory_call,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::StoreError;
use crate::ops::uuid_from;
use crate::store::{Change, WriteCtx};

/// The result of trying to decide a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decide {
    /// This decision won; the card as it is now.
    Decided(Box<ApprovalCard>),
    /// Someone decided first; the state they chose.
    AlreadyDecided(CardState),
    NotFound,
}

const COLUMNS: &str = "id, invocation, project, tool, tool_title, definition_hash, risk, summary,
    detail, provenance, created_ms, state_json, warnings, blocked, once_only";

pub fn insert(ctx: &mut WriteCtx<'_>, card: &ApprovalCard) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT INTO approvals (id, invocation, project, tool, tool_title, definition_hash, risk,
             summary, detail, provenance, created_ms, state, state_json, warnings, blocked, once_only)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            card.id.as_bytes().as_slice(),
            card.invocation.as_bytes().as_slice(),
            card.project.map(|p| p.as_bytes().to_vec()),
            card.tool,
            card.tool_title,
            card.definition_hash.0,
            card.risk.as_str(),
            card.summary,
            card.detail,
            serde_json::to_string(&card.provenance)?,
            ms(card.created_ms)?,
            state_tag(&card.state),
            serde_json::to_string(&card.state)?,
            serde_json::to_string(&card.warnings)?,
            card.blocked,
            i64::from(card.once_only),
        ],
    )?;
    ctx.changed(Change::Approvals);
    Ok(())
}

/// Decides the card with `id`, if it is still pending.
pub fn decide(ctx: &mut WriteCtx<'_>, id: CardId, state: &CardState) -> Result<Decide, StoreError> {
    decide_where(ctx, "id", id.as_bytes(), state)
}

/// Decides the card of an invocation (used when a call is stopped).
pub fn decide_by_invocation(
    ctx: &mut WriteCtx<'_>,
    invocation: InvocationId,
    state: &CardState,
) -> Result<Decide, StoreError> {
    decide_where(ctx, "invocation", invocation.as_bytes(), state)
}

fn decide_where(
    ctx: &mut WriteCtx<'_>,
    column: &str,
    key: &[u8; 16],
    state: &CardState,
) -> Result<Decide, StoreError> {
    if state.is_pending() {
        return Err(StoreError::Corrupt("a decision can't be `pending`".into()));
    }
    let updated = ctx.conn().execute(
        &format!(
            "UPDATE approvals SET state = ?1, state_json = ?2
             WHERE {column} = ?3 AND state = 'pending'"
        ),
        params![
            state_tag(state),
            serde_json::to_string(state)?,
            key.as_slice()
        ],
    )?;
    let mut card = get_where(ctx.conn(), column, key)?;
    if updated == 1
        && let Some(card) = &mut card
        && is_memory_call(&card.tool, &serde_json::Value::Null)
    {
        // The card showed a memory's text; it isn't kept (D20), nor the
        // Auto reviewer's reason, which may quote it (D33).
        card.detail.clear();
        card.blocked = None;
        ctx.conn().execute(
            "UPDATE approvals SET detail = '', blocked = NULL WHERE id = ?1",
            [card.id.as_bytes().as_slice()],
        )?;
    }
    match (updated, card) {
        (1, Some(card)) => {
            ctx.changed(Change::Approvals);
            Ok(Decide::Decided(Box::new(card)))
        }
        (_, Some(card)) => Ok(Decide::AlreadyDecided(card.state)),
        (_, None) => Ok(Decide::NotFound),
    }
}

pub fn get(conn: &Connection, id: CardId) -> Result<Option<ApprovalCard>, StoreError> {
    get_where(conn, "id", id.as_bytes())
}

/// The card of one invocation, if it asked.
pub fn by_invocation(
    conn: &Connection,
    invocation: InvocationId,
) -> Result<Option<ApprovalCard>, StoreError> {
    get_where(conn, "invocation", invocation.as_bytes())
}

fn get_where(
    conn: &Connection,
    column: &str,
    key: &[u8; 16],
) -> Result<Option<ApprovalCard>, StoreError> {
    let row = conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM approvals WHERE {column} = ?1"),
            [key.as_slice()],
            raw_card,
        )
        .optional()?;
    row.map(RawCard::into_card).transpose()
}

/// Pending cards in the order they were created.
pub fn pending(conn: &Connection) -> Result<Vec<ApprovalCard>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM approvals WHERE state = 'pending' ORDER BY seq"
    ))?;
    let rows = statement.query_map([], raw_card)?;
    let mut cards = Vec::new();
    for row in rows {
        cards.push(row?.into_card()?);
    }
    Ok(cards)
}

/// Whether a card waits for a call made in `chat`.
pub fn waits_in_chat(conn: &Connection, chat: ChatId) -> Result<bool, StoreError> {
    Ok(pending(conn)?
        .iter()
        .any(|card| card.provenance.chat == Some(chat)))
}

/// Marks every pending card as interrupted and returns them. Called once at
/// startup: the calls that waited for these cards ended with the last run.
pub fn interrupt_all_pending(ctx: &mut WriteCtx<'_>) -> Result<Vec<ApprovalCard>, StoreError> {
    let cards = pending(ctx.conn())?;
    let mut interrupted = Vec::with_capacity(cards.len());
    for card in cards {
        if let Decide::Decided(card) = decide(ctx, card.id, &CardState::Interrupted)? {
            interrupted.push(*card);
        }
    }
    Ok(interrupted)
}

fn state_tag(state: &CardState) -> &'static str {
    match state {
        CardState::Pending => "pending",
        CardState::Approved { .. } => "approved",
        CardState::Denied { .. } => "denied",
        CardState::Cancelled => "cancelled",
        CardState::Interrupted => "interrupted",
        CardState::Expired => "expired",
    }
}

fn ms(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::Corrupt("time out of range".into()))
}

struct RawCard {
    id: Vec<u8>,
    invocation: Vec<u8>,
    project: Option<Vec<u8>>,
    tool: String,
    tool_title: String,
    definition_hash: String,
    risk: String,
    summary: String,
    detail: String,
    provenance: String,
    created_ms: i64,
    state: String,
    warnings: String,
    blocked: Option<String>,
    once_only: bool,
}

fn raw_card(row: &Row<'_>) -> rusqlite::Result<RawCard> {
    Ok(RawCard {
        id: row.get(0)?,
        invocation: row.get(1)?,
        project: row.get(2)?,
        tool: row.get(3)?,
        tool_title: row.get(4)?,
        definition_hash: row.get(5)?,
        risk: row.get(6)?,
        summary: row.get(7)?,
        detail: row.get(8)?,
        provenance: row.get(9)?,
        created_ms: row.get(10)?,
        state: row.get(11)?,
        warnings: row.get(12)?,
        blocked: row.get(13)?,
        once_only: row.get::<_, i64>(14)? != 0,
    })
}

impl RawCard {
    fn into_card(self) -> Result<ApprovalCard, StoreError> {
        Ok(ApprovalCard {
            id: CardId(uuid_from(&self.id)?),
            invocation: InvocationId(uuid_from(&self.invocation)?),
            project: self
                .project
                .map(|p| uuid_from(&p).map(aitvaras_model::ProjectId))
                .transpose()?,
            tool: self.tool,
            tool_title: self.tool_title,
            definition_hash: DefinitionHash(self.definition_hash),
            risk: self
                .risk
                .parse()
                .map_err(|e: aitvaras_model::risk::UnknownRisk| {
                    StoreError::Corrupt(e.to_string())
                })?,
            summary: self.summary,
            detail: self.detail,
            warnings: CommandWarning::read_list(&mut serde_json::Deserializer::from_str(
                &self.warnings,
            ))?,
            blocked: self.blocked,
            once_only: self.once_only,
            provenance: serde_json::from_str(&self.provenance)?,
            created_ms: u64::try_from(self.created_ms)
                .map_err(|_| StoreError::Corrupt("negative time".into()))?,
            state: serde_json::from_str(&self.state)?,
        })
    }
}
