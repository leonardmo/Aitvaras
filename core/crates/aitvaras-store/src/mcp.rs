//! MCP settings (#123): server definitions, which projects a server is on
//! in, and the user's tool marks, all replicated (D8); plus the per-turn
//! read roll-ups, which are owned by this device.
//!
//! Server and setting values here never include secrets: those stay in the
//! OS secret store, named by the definition.

use std::collections::BTreeMap;

use aitvaras_model::{ChatId, DefinitionHash, Grant, McpServerDefinition, ProjectId, StoredMark};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::StoreError;
use crate::ops::{EntityKind, entities, field, field_value, project_is_live};
use crate::store::WriteCtx;

/// A server as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerRecord {
    pub id: Uuid,
    pub definition: McpServerDefinition,
    /// On in every project unless switched off there.
    pub all_projects: bool,
}

/// One tool's reads in one turn of one chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadRollup {
    pub turn: String,
    pub tool: String,
    pub count: u64,
    pub first_ms: u64,
    pub last_ms: u64,
}

impl WriteCtx<'_> {
    /// Adds a server (`id` is `None`) or replaces its definition. Names are
    /// unique among live servers: a collision is refused, never resolved
    /// silently (the caller asks the user).
    pub fn put_mcp_server(
        &mut self,
        id: Option<Uuid>,
        definition: &McpServerDefinition,
        all_projects: bool,
    ) -> Result<Uuid, StoreError> {
        definition
            .validate()
            .map_err(|error| StoreError::Invalid(error.to_string()))?;
        let taken = list_mcp_servers(self.conn())?
            .into_iter()
            .any(|server| server.definition.name == definition.name && Some(server.id) != id);
        if taken {
            return Err(StoreError::Refused("a server with this name exists"));
        }
        let id = match id {
            Some(id) if get_mcp_server(self.conn(), id)?.is_none() => {
                return Err(StoreError::NotFound("MCP server"));
            }
            Some(id) => id,
            None => self.ids().new_uuid(),
        };
        self.local_op(
            EntityKind::McpServer,
            id,
            field::DEFINITION,
            serde_json::to_value(definition)?,
        )?;
        self.local_op(
            EntityKind::McpServer,
            id,
            field::ALL_PROJECTS,
            Value::Bool(all_projects),
        )?;
        Ok(id)
    }

    pub fn delete_mcp_server(&mut self, id: Uuid) -> Result<(), StoreError> {
        if get_mcp_server(self.conn(), id)?.is_none() {
            return Err(StoreError::NotFound("MCP server"));
        }
        self.local_op(EntityKind::McpServer, id, field::DELETED, Value::Bool(true))?;
        Ok(())
    }

    /// Switches a server on or off in one project, overriding
    /// `all_projects` there.
    pub fn set_mcp_server_enabled(
        &mut self,
        server: Uuid,
        project: ProjectId,
        enabled: bool,
    ) -> Result<(), StoreError> {
        let entity = derived(&[server.as_bytes(), project.0.as_bytes()]);
        let kind = EntityKind::McpServerProject;
        self.local_op(kind, entity, field::SERVER, Value::from(server.to_string()))?;
        self.local_op(
            kind,
            entity,
            field::PROJECT,
            Value::from(project.to_string()),
        )?;
        self.local_op(kind, entity, field::ENABLED, Value::Bool(enabled))?;
        Ok(())
    }

    /// The user's mark for one tool of one server, for the definition they
    /// saw. Marks apply in every project.
    pub fn set_tool_mark(
        &mut self,
        server: Uuid,
        tool: &str,
        mark: &StoredMark,
    ) -> Result<(), StoreError> {
        let entity = derived(&[server.as_bytes(), tool.as_bytes()]);
        let kind = EntityKind::ToolMark;
        self.local_op(kind, entity, field::SERVER, Value::from(server.to_string()))?;
        self.local_op(kind, entity, field::TOOL, Value::from(tool))?;
        self.local_op(kind, entity, field::MARK, serde_json::to_value(mark)?)?;
        Ok(())
    }

    /// Turns off every grant for `tool` that was made for another
    /// definition: the server changed the tool, so they can never match
    /// again. Returns how many it turned off.
    pub fn retire_grants(
        &mut self,
        tool: &str,
        current: &DefinitionHash,
    ) -> Result<usize, StoreError> {
        let stale: Vec<Grant> = crate::ops::active_grants(self.conn())?
            .into_iter()
            .filter(|grant| grant.tool == tool && &grant.definition_hash != current)
            .collect();
        for grant in &stale {
            self.set_grant(grant, false)?;
        }
        Ok(stale.len())
    }

    /// Counts one read call. Reads of the user's own (no chat) aren't
    /// counted.
    pub fn record_read(&mut self, chat: ChatId, turn: &str, tool: &str) -> Result<(), StoreError> {
        let now = i64::try_from(self.now_ms()).unwrap_or(i64::MAX);
        self.conn().execute(
            "INSERT INTO read_rollups (chat, turn, tool, count, first_ms, last_ms)
             VALUES (?1, ?2, ?3, 1, ?4, ?4)
             ON CONFLICT (chat, turn, tool) DO UPDATE SET
                 count = count + 1, last_ms = excluded.last_ms",
            params![chat.0.as_bytes().as_slice(), turn, tool, now],
        )?;
        Ok(())
    }

    /// Deletes a chat's read roll-ups. The cleanup that calls it runs only
    /// after the chat was summarized into memory.
    pub fn drop_reads(&mut self, chat: ChatId) -> Result<usize, StoreError> {
        Ok(self.conn().execute(
            "DELETE FROM read_rollups WHERE chat = ?1",
            [chat.0.as_bytes().as_slice()],
        )?)
    }
}

/// Live servers, sorted by name.
pub fn list_mcp_servers(conn: &Connection) -> Result<Vec<McpServerRecord>, StoreError> {
    let mut servers = Vec::new();
    for (id, fields) in entities(conn, EntityKind::McpServer)? {
        if let Some(server) = record(id, &fields)? {
            servers.push(server);
        }
    }
    servers.sort_by(|a, b| a.definition.name.cmp(&b.definition.name));
    Ok(servers)
}

pub fn get_mcp_server(conn: &Connection, id: Uuid) -> Result<Option<McpServerRecord>, StoreError> {
    Ok(list_mcp_servers(conn)?
        .into_iter()
        .find(|server| server.id == id))
}

fn record(id: Uuid, fields: &crate::ops::Fields) -> Result<Option<McpServerRecord>, StoreError> {
    if field_value(fields, field::DELETED) == Some(&Value::Bool(true)) {
        return Ok(None);
    }
    let Some(definition) = field_value(fields, field::DEFINITION) else {
        return Ok(None);
    };
    Ok(Some(McpServerRecord {
        id,
        definition: serde_json::from_value(definition.clone())?,
        all_projects: field_value(fields, field::ALL_PROJECTS) != Some(&Value::Bool(false)),
    }))
}

/// The live servers that are on in `project`. A deleted project has none.
pub fn servers_in_project(
    conn: &Connection,
    project: ProjectId,
) -> Result<Vec<McpServerRecord>, StoreError> {
    if !project_is_live(conn, project)? {
        return Ok(Vec::new());
    }
    let mut switches: BTreeMap<Uuid, bool> = BTreeMap::new();
    for (_, fields) in entities(conn, EntityKind::McpServerProject)? {
        let text = |name| field_value(&fields, name).and_then(Value::as_str);
        if text(field::PROJECT) != Some(project.to_string().as_str()) {
            continue;
        }
        let (Some(server), Some(Value::Bool(enabled))) = (
            text(field::SERVER).and_then(|s| s.parse::<Uuid>().ok()),
            field_value(&fields, field::ENABLED),
        ) else {
            continue;
        };
        switches.insert(server, *enabled);
    }
    Ok(list_mcp_servers(conn)?
        .into_iter()
        .filter(|server| {
            switches
                .get(&server.id)
                .copied()
                .unwrap_or(server.all_projects)
        })
        .collect())
}

/// The user's marks for one server's tools, by tool name.
pub fn tool_marks(
    conn: &Connection,
    server: Uuid,
) -> Result<BTreeMap<String, StoredMark>, StoreError> {
    let server = server.to_string();
    let mut marks = BTreeMap::new();
    for (_, fields) in entities(conn, EntityKind::ToolMark)? {
        let text = |name| field_value(&fields, name).and_then(Value::as_str);
        if text(field::SERVER) != Some(server.as_str()) {
            continue;
        }
        let (Some(tool), Some(mark)) = (text(field::TOOL), field_value(&fields, field::MARK))
        else {
            continue;
        };
        marks.insert(tool.to_owned(), serde_json::from_value(mark.clone())?);
    }
    Ok(marks)
}

/// A chat's read roll-ups, oldest first.
pub fn reads(conn: &Connection, chat: ChatId) -> Result<Vec<ReadRollup>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT turn, tool, count, first_ms, last_ms FROM read_rollups
         WHERE chat = ?1 ORDER BY first_ms, turn, tool",
    )?;
    let rows = statement.query_map([chat.0.as_bytes().as_slice()], |row| {
        Ok(ReadRollup {
            turn: row.get(0)?,
            tool: row.get(1)?,
            count: row.get::<_, i64>(2)?.try_into().unwrap_or(0),
            first_ms: row.get::<_, i64>(3)?.try_into().unwrap_or(0),
            last_ms: row.get::<_, i64>(4)?.try_into().unwrap_or(0),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// How many ops the log holds for one kind, for budget tests.
pub fn op_count(conn: &Connection, kind: EntityKind) -> Result<u64, StoreError> {
    let count: Option<i64> = conn
        .query_row(
            "SELECT count(*) FROM ops WHERE kind = ?1",
            [kind.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(count.unwrap_or(0).try_into().unwrap_or(0))
}

/// An entity ID derived from what it describes, so the same switch or mark
/// made on two devices is one entity and merges.
fn derived(parts: &[&[u8]]) -> Uuid {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
        hasher.update([0]);
    }
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}
