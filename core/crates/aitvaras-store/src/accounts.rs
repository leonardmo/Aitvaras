//! The agents set up on this device and their accounts (#344; agents.md,
//! "Account profiles"). An account's id is the backend name chats store
//! ([`crate::backends`]) and never changes or comes back.

use rusqlite::{Connection, OptionalExtension, params};

use crate::chats::ChatStatus;
use crate::{Change, StoreError, WriteCtx};

/// The longest account name, in characters.
pub const MAX_NAME: usize = 60;
/// The most accounts in use at once on a device.
pub const MAX_ACCOUNTS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    /// The backend name: `claude`, or `claude@1f3a…`.
    pub id: String,
    /// The CLI: `claude` or `codex`.
    pub kind: String,
    /// The user's name for it; empty for one they never named.
    pub name: String,
    pub removed: bool,
}

/// The kind in a backend name, and its account's own part, if any. `None`
/// for a name that couldn't be one: the part becomes a folder name.
pub fn split(id: &str) -> Option<(&str, Option<&str>)> {
    let (kind, own) = match id.split_once('@') {
        Some((kind, own)) => (kind, Some(own)),
        None => (id, None),
    };
    let plain = |text: &str| {
        !text.is_empty()
            && text.len() <= 32
            && text
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    (plain(kind) && own.is_none_or(plain)).then_some((kind, own))
}

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        kind: row.get(1)?,
        name: row.get(2)?,
        removed: row.get::<_, String>(3)? == "removed",
    })
}

/// The accounts in use, oldest first.
pub fn active(conn: &Connection) -> Result<Vec<Account>, StoreError> {
    let mut query = conn.prepare_cached(
        "SELECT id, kind, name, state FROM agent_accounts WHERE state = 'active' \
         ORDER BY created_ms, id",
    )?;
    let accounts = query.query_map([], read)?.collect::<Result<_, _>>()?;
    Ok(accounts)
}

/// The account that stands for `kind` where only the agent is named: its
/// oldest one in use. `kind` itself where none was ever set up, as with a
/// launcher the app brings; `None` when all of them were removed.
pub fn main(conn: &Connection, kind: &str) -> Result<Option<String>, StoreError> {
    if let Some(account) = active(conn)?.into_iter().find(|a| a.kind == kind) {
        return Ok(Some(account.id));
    }
    let known: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM agent_accounts WHERE kind = ?1)",
        [kind],
        |row| row.get(0),
    )?;
    Ok((!known).then(|| kind.to_owned()))
}

/// One account, also a removed one: its chats still name it.
pub fn get(conn: &Connection, id: &str) -> Result<Option<Account>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT id, kind, name, state FROM agent_accounts \
             WHERE id = ?1 AND state != 'unchecked'",
            [id],
            read,
        )
        .optional()?)
}

/// Kinds from before accounts, waiting for [`settle`].
pub fn unchecked(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let mut query = conn
        .prepare_cached("SELECT kind FROM agent_accounts WHERE state = 'unchecked' ORDER BY id")?;
    let kinds = query
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(kinds)
}

/// Keeps the unchecked accounts whose CLI is installed and drops the rest.
pub fn settle(ctx: &mut WriteCtx<'_>, installed: &[&str]) -> Result<(), StoreError> {
    for kind in unchecked(ctx.conn())? {
        let sql = if installed.contains(&kind.as_str()) {
            "UPDATE agent_accounts SET state = 'active' WHERE kind = ?1 AND state = 'unchecked'"
        } else {
            "DELETE FROM agent_accounts WHERE kind = ?1 AND state = 'unchecked'"
        };
        ctx.conn().execute(sql, [&kind])?;
    }
    ctx.changed(Change::Agents);
    Ok(())
}

/// A trimmed name that no other account of the kind in use has.
fn checked_name(
    conn: &Connection,
    kind: &str,
    name: &str,
    except: &str,
) -> Result<String, StoreError> {
    let name = name.trim();
    if name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(StoreError::Refused("that name can't be used"));
    }
    let taken = active(conn)?.iter().any(|other| {
        other.kind == kind && other.id != except && other.name.to_lowercase() == name.to_lowercase()
    });
    if taken {
        return Err(StoreError::Refused("another account has that name"));
    }
    Ok(name.to_owned())
}

/// Adds an account of `kind`. The first one ever takes the default home;
/// every later one gets `own` (random) as its id's part.
pub fn add(
    ctx: &mut WriteCtx<'_>,
    kind: &str,
    name: &str,
    own: &str,
) -> Result<Account, StoreError> {
    let name = checked_name(ctx.conn(), kind, name, "")?;
    if active(ctx.conn())?.len() >= MAX_ACCOUNTS {
        return Err(StoreError::Refused("too many accounts"));
    }
    let used: bool = ctx.conn().query_row(
        "SELECT EXISTS (SELECT 1 FROM agent_accounts WHERE id = ?1)",
        [kind],
        |row| row.get(0),
    )?;
    let id = if used {
        format!("{kind}@{own}")
    } else {
        kind.to_owned()
    };
    if split(&id).is_none() {
        return Err(StoreError::Refused("that account can't be added"));
    }
    let now = ctx.now_ms();
    ctx.conn().execute(
        "INSERT INTO agent_accounts (id, kind, name, state, created_ms) \
         VALUES (?1, ?2, ?3, 'active', ?4)",
        params![id, kind, name, now as i64],
    )?;
    ctx.changed(Change::Agents);
    Ok(Account {
        id,
        kind: kind.to_owned(),
        name,
        removed: false,
    })
}

pub fn rename(ctx: &mut WriteCtx<'_>, id: &str, name: &str) -> Result<(), StoreError> {
    let account = get(ctx.conn(), id)?
        .filter(|account| !account.removed)
        .ok_or(StoreError::NotFound("account"))?;
    let name = checked_name(ctx.conn(), &account.kind, name, id)?;
    ctx.conn().execute(
        "UPDATE agent_accounts SET name = ?2 WHERE id = ?1",
        params![id, name],
    )?;
    ctx.changed(Change::Agents);
    Ok(())
}

/// Takes the account out of use. Its row stays, so its chats keep their
/// name and nobody gets its id. The models it listed go with it.
pub fn remove(ctx: &mut WriteCtx<'_>, id: &str) -> Result<(), StoreError> {
    let mut chats = ctx
        .conn()
        .prepare("SELECT status FROM chats WHERE ran = ?1")?;
    let running = chats
        .query_map([id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .any(|status| ChatStatus::parse(status).is_ok_and(ChatStatus::is_active));
    drop(chats);
    if running {
        return Err(StoreError::Refused("a chat is running on this account"));
    }
    let changed = ctx.conn().execute(
        "UPDATE agent_accounts SET state = 'removed' WHERE id = ?1 AND state = 'active'",
        [id],
    )?;
    if changed == 0 {
        return Err(StoreError::NotFound("account"));
    }
    ctx.conn()
        .execute("DELETE FROM agent_models WHERE agent = ?1", [id])?;
    ctx.changed(Change::Agents);
    Ok(())
}
