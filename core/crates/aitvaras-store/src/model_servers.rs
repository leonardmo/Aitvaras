//! The model servers the user added on this device (#508; local-models.md,
//! "Model access"). What they answer isn't stored: it is read when it's
//! needed.

use aitvaras_model::model_server::ServerAddress;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::proposals::hides;
use crate::{Change, StoreError, WriteCtx};

/// The longest server name, in characters.
pub const MAX_NAME: usize = 60;
/// The most servers on a device.
pub const MAX_SERVERS: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelServer {
    pub id: Uuid,
    pub name: String,
    pub address: ServerAddress,
    /// What the server was, and where, when the user confirmed that it is
    /// their own machine. It holds only for that.
    pub confirmed: Option<String>,
}

type Row = (Uuid, String, String, Option<String>);

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let id: [u8; 16] = row.get(0)?;
    Ok((Uuid::from_bytes(id), row.get(1)?, row.get(2)?, row.get(3)?))
}

fn server((id, name, address, confirmed): Row) -> Result<ModelServer, StoreError> {
    let address =
        ServerAddress::parse(&address).map_err(|error| StoreError::Invalid(error.to_string()))?;
    Ok(ModelServer {
        id,
        name,
        address,
        confirmed,
    })
}

/// This device's servers, oldest first.
pub fn list(conn: &Connection) -> Result<Vec<ModelServer>, StoreError> {
    let mut query = conn.prepare_cached(
        "SELECT id, name, address, confirmed FROM model_servers ORDER BY created_ms, id",
    )?;
    let rows = query.query_map([], read)?.collect::<Result<Vec<_>, _>>()?;
    rows.into_iter().map(server).collect()
}

pub fn get(conn: &Connection, id: Uuid) -> Result<Option<ModelServer>, StoreError> {
    conn.query_row(
        "SELECT id, name, address, confirmed FROM model_servers WHERE id = ?1",
        [id.as_bytes().as_slice()],
        read,
    )
    .optional()?
    .map(server)
    .transpose()
}

/// A name a card and a list can show; for an empty one the address's host
/// and port.
pub fn checked_name(name: &str, address: &ServerAddress) -> Result<String, StoreError> {
    let address = address.to_string();
    let name = match name.trim() {
        "" => address.split_once("://").map_or("", |(_, host)| host),
        name => name,
    };
    if name.chars().any(|c| c.is_control() || hides(c)) {
        return Err(StoreError::Refused("that name can't be used"));
    }
    Ok(name.chars().take(MAX_NAME).collect())
}

/// Why a server with this name and address can't be added, if so.
pub fn conflict(
    conn: &Connection,
    name: &str,
    address: &ServerAddress,
) -> Result<Option<&'static str>, StoreError> {
    let servers = list(conn)?;
    Ok(if servers.iter().any(|other| other.address == *address) {
        Some("this server is already there")
    } else if servers
        .iter()
        .any(|other| other.name.to_lowercase() == name.to_lowercase())
    {
        Some("another server has that name")
    } else if servers.len() >= MAX_SERVERS {
        Some("there are too many servers")
    } else {
        None
    })
}

/// Adds a server. Nothing vouches for it yet, wherever it is.
pub fn add(
    ctx: &mut WriteCtx<'_>,
    name: &str,
    address: &ServerAddress,
) -> Result<ModelServer, StoreError> {
    let name = checked_name(name, address)?;
    if let Some(why) = conflict(ctx.conn(), &name, address)? {
        return Err(StoreError::Refused(why));
    }
    let id = ctx.ids().new_uuid();
    let now = ctx.now_ms();
    ctx.conn().execute(
        "INSERT INTO model_servers (id, name, address, created_ms) VALUES (?1, ?2, ?3, ?4)",
        params![
            id.as_bytes().as_slice(),
            name,
            address.to_string(),
            now as i64
        ],
    )?;
    ctx.changed(Change::ModelServers);
    Ok(ModelServer {
        id,
        name,
        address: address.clone(),
        confirmed: None,
    })
}

/// Where Ollama listens unless it is told otherwise.
pub const OLLAMA_PORT: u16 = 11434;
/// Set once this device's own Ollama was found, added or removed, and never
/// taken back: it is added by itself only once.
const OLLAMA_SEEN: &str = "modelServers.ollama";

/// In `meta`, once the user has read the first warning on local models.
const WARNING_READ: &str = "localModelWarningRead";

/// Whether this address is the one a found Ollama gets, in any spelling.
fn is_own_ollama(address: &ServerAddress) -> bool {
    let here = address.ip().map_or_else(
        || address.host().eq_ignore_ascii_case("localhost"),
        |ip| ip.is_loopback(),
    );
    here && address.port() == OLLAMA_PORT
}

/// Whether this device's own Ollama is still to be looked for.
pub fn seeks_ollama(conn: &Connection) -> Result<bool, StoreError> {
    let seen: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key = ?1)",
        [OLLAMA_SEEN],
        |row| row.get(0),
    )?;
    let servers = list(conn)?;
    Ok(!seen && servers.len() < MAX_SERVERS && !servers.iter().any(|s| is_own_ollama(&s.address)))
}

fn ollama_seen(ctx: &mut WriteCtx<'_>) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, x'01')",
        [OLLAMA_SEEN],
    )?;
    Ok(())
}

/// Whether the user still has to see what can go wrong with a local model
/// (local-models.md, "Warnings"): once, on each device they look from.
pub fn warning_unread(conn: &Connection) -> Result<bool, StoreError> {
    let read: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key = ?1)",
        [WARNING_READ],
        |row| row.get(0),
    )?;
    Ok(!read)
}

/// The user has read it.
pub fn warning_read(ctx: &mut WriteCtx<'_>) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, x'01')",
        [WARNING_READ],
    )?;
    Ok(())
}

/// Adds this device's own Ollama, which just answered at `address`, once in
/// the life of this profile. `None` when it isn't wanted any more.
pub fn add_found(
    ctx: &mut WriteCtx<'_>,
    name: &str,
    address: &ServerAddress,
) -> Result<Option<ModelServer>, StoreError> {
    if !seeks_ollama(ctx.conn())? {
        return Ok(None);
    }
    ollama_seen(ctx)?;
    // Where the user calls another server that, its address is its name.
    let taken = conflict(ctx.conn(), name, address)?.is_some();
    let name = if taken { "" } else { name };
    add(ctx, name, address).map(Some)
}

pub fn remove(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<(), StoreError> {
    if get(ctx.conn(), id)?.is_some_and(|server| is_own_ollama(&server.address)) {
        ollama_seen(ctx)?;
    }
    let changed = ctx.conn().execute(
        "DELETE FROM model_servers WHERE id = ?1",
        [id.as_bytes().as_slice()],
    )?;
    found(ctx, changed)
}

/// The user's word that the server is their own machine, for where it was
/// just now; `None` takes it back. Only the user's own action gets here
/// (D16): no proposal and no agent tool does.
pub fn set_confirmed(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    place: Option<&str>,
) -> Result<(), StoreError> {
    let changed = ctx.conn().execute(
        "UPDATE model_servers SET confirmed = ?2 WHERE id = ?1",
        params![id.as_bytes().as_slice(), place],
    )?;
    found(ctx, changed)
}

fn found(ctx: &mut WriteCtx<'_>, changed: usize) -> Result<(), StoreError> {
    if changed == 0 {
        return Err(StoreError::NotFound("model server"));
    }
    ctx.changed(Change::ModelServers);
    Ok(())
}
