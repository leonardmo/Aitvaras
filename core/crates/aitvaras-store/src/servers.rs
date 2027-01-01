//! The servers a chat may work on after the user's yes (D42). Per device,
//! never replicated. No other chat gets them: a fork, a subchat and a moved
//! chat start with none, unless the user said "Always in this project"
//! ([`ServerGrant::Always`]), which names this device.

use std::collections::BTreeSet;

use aitvaras_model::{ChatId, ProjectId, ServerGrant};
use rusqlite::{Connection, OptionalExtension, params};

use crate::agent_keys;
use crate::error::StoreError;
use crate::ops;
use crate::store::{Change, WriteCtx};

/// One server a chat may work on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Area {
    pub server: String,
    /// What the yes is bound to, as the chat layer writes it.
    pub place: String,
    /// Whether it may change anything there, or only look.
    pub changes: bool,
}

const CHAT: &str = "chat";
const PROJECT: &str = "project";

/// A chat's row for a server, with what it stands on.
fn row(
    conn: &Connection,
    chat: ChatId,
    server: &str,
) -> Result<Option<(Area, String)>, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT place, changes, basis FROM chat_servers WHERE chat = ?1 AND server = ?2",
        )?
        .query_row(params![chat.as_bytes().as_slice(), server], |row| {
            let area = Area {
                server: server.to_owned(),
                place: row.get(0)?,
                changes: row.get(1)?,
            };
            Ok((area, row.get(2)?))
        })
        .optional()?)
}

fn project(conn: &Connection, chat: ChatId) -> Result<Option<ProjectId>, StoreError> {
    Ok(crate::chats::get(conn, chat)?.map(|chat| chat.project))
}

/// What the user allowed for good about servers on the device `me`.
pub fn grants(conn: &Connection, me: &str) -> Result<Vec<(ProjectId, ServerGrant)>, StoreError> {
    let mut found = Vec::new();
    for grant in ops::active_grants(conn)? {
        if let Some(server) = ServerGrant::from_grant(&grant)
            && server.device() == me
            && ops::project_is_live(conn, grant.project)?
        {
            found.push((grant.project, server));
        }
    }
    Ok(found)
}

/// "Always in this project" for `server`.
fn always(
    conn: &Connection,
    me: &str,
    project: ProjectId,
    server: &str,
) -> Result<Option<Area>, StoreError> {
    let areas = grants(conn, me)?
        .into_iter()
        .filter(|(at, _)| *at == project)
        .filter_map(|(_, grant)| match grant {
            ServerGrant::Always {
                server: name,
                place,
                changes,
                ..
            } if name == server => Some(Area {
                server: name,
                place,
                changes,
            }),
            _ => None,
        });
    // The wider one, if there are two for a moment.
    Ok(areas.max_by_key(|area| area.changes))
}

/// Whether `chat` may work on `server` now: by the user's yes in it, or by
/// the project's as long as nobody ended it here.
pub fn get(
    conn: &Connection,
    me: &str,
    chat: ChatId,
    server: &str,
) -> Result<Option<Area>, StoreError> {
    match row(conn, chat, server)? {
        Some((area, basis)) if basis == CHAT => Ok(Some(area)),
        Some((_, basis)) if basis != PROJECT => Ok(None),
        _ => match project(conn, chat)? {
            Some(project) => always(conn, me, project, server),
            None => Ok(None),
        },
    }
}

/// All that `chat` works on, by name. One it may always work on is there
/// from the first time it does ([`join`]).
pub fn list(conn: &Connection, me: &str, chat: ChatId) -> Result<Vec<Area>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT server FROM chat_servers WHERE chat = ?1 AND basis != 'ended' ORDER BY server",
    )?;
    let names = statement
        .query_map([chat.as_bytes().as_slice()], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut areas = Vec::new();
    for name in names {
        areas.extend(get(conn, me, chat, &name)?);
    }
    Ok(areas)
}

fn put(ctx: &mut WriteCtx<'_>, chat: ChatId, area: &Area, basis: &str) -> Result<(), StoreError> {
    // For another place, or after an end, it starts anew.
    let count = ctx.conn().execute(
        "INSERT INTO chat_servers (chat, server, place, changes, basis)
         SELECT id, ?2, ?3, ?4, ?5 FROM chats
         WHERE id = ?1 AND NOT archived AND arriving IS NULL AND status != 'moving'
         ON CONFLICT (chat, server) DO UPDATE SET
             changes = CASE WHEN place = excluded.place AND basis = excluded.basis
                            THEN max(changes, excluded.changes)
                            ELSE excluded.changes END,
             place = excluded.place, basis = excluded.basis",
        params![
            chat.as_bytes().as_slice(),
            area.server,
            area.place,
            area.changes,
            basis
        ],
    )?;
    if count == 0 {
        return Err(StoreError::NotFound("editable chat"));
    }
    changed(ctx, chat);
    Ok(())
}

/// The user's yes in this chat. One to only looking never takes back a wider
/// one for the same place. An archived or leaving chat gets none.
pub fn allow(ctx: &mut WriteCtx<'_>, chat: ChatId, area: &Area) -> Result<(), StoreError> {
    put(ctx, chat, area, CHAT)
}

/// Notes that `chat` now works on a server by the project's yes, so the user
/// sees it there and can end it.
pub fn join(
    ctx: &mut WriteCtx<'_>,
    me: &str,
    chat: ChatId,
    server: &str,
) -> Result<(), StoreError> {
    if row(ctx.conn(), chat, server)?.is_none()
        && let Some(area) = get(ctx.conn(), me, chat, server)?
    {
        put(ctx, chat, &area, PROJECT)?;
    }
    Ok(())
}

/// Ends one here, also what the project's yes would allow this chat.
pub fn end(
    ctx: &mut WriteCtx<'_>,
    me: &str,
    chat: ChatId,
    server: &str,
) -> Result<bool, StoreError> {
    // Full access has approvals without a yes of the chat's own.
    agent_keys::drop_certificates(ctx, chat, Some(server))?;
    let Some(area) = get(ctx.conn(), me, chat, server)? else {
        return Ok(false);
    };
    ctx.conn().execute(
        "INSERT INTO chat_servers (chat, server, place, changes, basis)
         VALUES (?1, ?2, ?3, 0, 'ended')
         ON CONFLICT (chat, server) DO UPDATE SET changes = 0, basis = 'ended'",
        params![chat.as_bytes().as_slice(), server, area.place],
    )?;
    changed(ctx, chat);
    Ok(true)
}

/// Takes back every yes on this device for which `is_it` holds, in every
/// chat and project: its server isn't the one of the yes any more.
pub fn forget(
    ctx: &mut WriteCtx<'_>,
    me: &str,
    is_it: impl Fn(&Area) -> bool,
) -> Result<(), StoreError> {
    let rows: Vec<(ChatId, Area)> = {
        let mut statement = ctx
            .conn()
            .prepare_cached("SELECT chat, server, place, changes FROM chat_servers")?;
        let rows = statement.query_map([], |row| {
            let area = Area {
                server: row.get(1)?,
                place: row.get(2)?,
                changes: row.get(3)?,
            };
            Ok((ChatId(uuid::Uuid::from_bytes(row.get(0)?)), area))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    for (chat, area) in rows.iter().filter(|(_, area)| is_it(area)) {
        ctx.conn().execute(
            "DELETE FROM chat_servers WHERE chat = ?1 AND server = ?2",
            params![chat.as_bytes().as_slice(), area.server],
        )?;
        agent_keys::drop_certificates(ctx, *chat, Some(&area.server))?;
        changed(ctx, *chat);
    }
    for (project, grant) in grants(ctx.conn(), me)? {
        if let ServerGrant::Always {
            server,
            place,
            changes,
            ..
        } = &grant
            && is_it(&Area {
                server: server.clone(),
                place: place.clone(),
                changes: *changes,
            })
        {
            ctx.set_grant(&grant.grant(project), false)?;
        }
    }
    Ok(())
}

/// "Always in this project", in place of what it had for the same server.
pub fn allow_always(
    ctx: &mut WriteCtx<'_>,
    me: &str,
    chat: ChatId,
    shown: &str,
    area: &Area,
) -> Result<(), StoreError> {
    let project = project(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
    for (at, grant) in grants(ctx.conn(), me)? {
        if at == project
            && matches!(&grant, ServerGrant::Always { server, .. } if *server == area.server)
        {
            ctx.set_grant(&grant.grant(at), false)?;
        }
    }
    let grant = ServerGrant::Always {
        device: me.to_owned(),
        server: area.server.clone(),
        shown: shown.to_owned(),
        place: area.place.clone(),
        changes: area.changes,
    };
    ctx.set_grant(&grant.grant(project), true)
}

/// The keys the user said yes to for `address`. They count before the list of
/// `ssh` itself.
pub fn known(
    conn: &Connection,
    me: &str,
    address: &str,
) -> Result<Option<BTreeSet<String>>, StoreError> {
    let mut found: Option<BTreeSet<String>> = None;
    for (_, grant) in grants(conn, me)? {
        if let ServerGrant::Known {
            address: at, keys, ..
        } = grant
            && at == address
        {
            found.get_or_insert_default().extend(keys);
        }
    }
    Ok(found)
}

/// The user said that the server at `address` is theirs and shows `keys`:
/// these and no others from now on. That is about the device and not about a
/// project, so it stands in General, which can't be deleted.
pub fn know(
    ctx: &mut WriteCtx<'_>,
    me: &str,
    server: &str,
    shown: &str,
    address: &str,
    keys: &BTreeSet<String>,
) -> Result<(), StoreError> {
    for (at, grant) in grants(ctx.conn(), me)? {
        if matches!(&grant, ServerGrant::Known { address: known, .. } if known == address) {
            ctx.set_grant(&grant.grant(at), false)?;
        }
    }
    ctx.ensure_general()?;
    let grant = ServerGrant::Known {
        device: me.to_owned(),
        server: server.to_owned(),
        shown: shown.to_owned(),
        address: address.to_owned(),
        keys: keys.clone(),
    };
    ctx.set_grant(&grant.grant(ProjectId::GENERAL), true)
}

/// Ends all of a chat's.
pub(crate) fn end_all(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    ctx.conn().execute(
        "DELETE FROM chat_servers WHERE chat = ?1",
        [chat.as_bytes().as_slice()],
    )?;
    agent_keys::drop_certificates(ctx, chat, None)
}

fn changed(ctx: &mut WriteCtx<'_>, chat: ChatId) {
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(chat));
}
