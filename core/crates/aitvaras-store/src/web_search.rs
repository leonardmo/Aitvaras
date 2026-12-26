//! The search service set up on this device (#515; local-models.md, "Web
//! access"). This device only, never synced, and without its key, which is
//! in the secret store.

use aitvaras_model::search::{SearchProvider, SearchService};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{Change, StoreError, WriteCtx};

const KEY: &str = "webSearch.service";

#[derive(Serialize, Deserialize)]
struct Stored {
    provider: SearchProvider,
    address: Option<String>,
}

pub fn get(conn: &Connection) -> Result<Option<SearchService>, StoreError> {
    let stored: Option<Vec<u8>> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [KEY], |row| {
            row.get(0)
        })
        .optional()?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let invalid = || StoreError::Invalid("the search service can't be read".to_owned());
    let stored: Stored = serde_json::from_slice(&stored).map_err(|_| invalid())?;
    SearchService::new(stored.provider, &stored.address.unwrap_or_default())
        .map(Some)
        .map_err(|_| invalid())
}

/// Sets the one service, or takes it away.
pub fn set(ctx: &mut WriteCtx<'_>, service: Option<&SearchService>) -> Result<(), StoreError> {
    match service {
        Some(service) => {
            let stored = serde_json::to_vec(&Stored {
                provider: service.provider,
                address: service.address.as_ref().map(ToString::to_string),
            })
            .map_err(|error| StoreError::Invalid(error.to_string()))?;
            ctx.conn().execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                rusqlite::params![KEY, stored],
            )?;
        }
        None => {
            ctx.conn()
                .execute("DELETE FROM meta WHERE key = ?1", [KEY])?;
        }
    }
    ctx.changed(Change::WebSearch);
    Ok(())
}
