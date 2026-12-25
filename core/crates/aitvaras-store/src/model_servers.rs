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

pub fn remove(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<(), StoreError> {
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
