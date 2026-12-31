//! MCP settings (#123): server definitions, which projects a server is on
//! in, and the user's tool marks, all replicated (D8); plus the per-turn
//! read roll-ups, which are owned by this device.
//!
//! Server and setting values here never include secrets: those stay in the
//! OS secret store, named by the definition.

use std::collections::BTreeMap;

use aitvaras_model::{
    ChatId, DefinitionHash, Grant, McpServerDefinition, McpTransport, ProjectId, Risk, Setting,
    SettingValue, StoredMark, same_host,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::Change;
use crate::error::StoreError;
use crate::ops::{EntityKind, entities, field, field_value, project_is_live};
use crate::store::WriteCtx;

/// A server as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerRecord {
    pub id: Uuid,
    pub definition: McpServerDefinition,
    pub pending_review: bool,
    pub reviewed_definition: bool,
    pub runs_on_device: Option<String>,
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
        validate_definition(self.conn(), id, definition)?;
        let id = match id {
            Some(id) if get_mcp_server(self.conn(), id)?.is_none() => {
                return Err(StoreError::NotFound("MCP server"));
            }
            Some(id) => id,
            None => self.ids().new_uuid(),
        };
        self.publish_mcp_definition(id, definition, all_projects)?;
        Ok(id)
    }

    fn publish_mcp_definition(
        &mut self,
        id: Uuid,
        definition: &McpServerDefinition,
        all_projects: bool,
    ) -> Result<(), StoreError> {
        // Peers receive these registers in order. Write the default before
        // the definition so a partial sync cannot briefly enable it.
        self.local_op(
            EntityKind::McpServer,
            id,
            field::ALL_PROJECTS,
            Value::Bool(all_projects),
        )?;
        self.local_op(
            EntityKind::McpServer,
            id,
            field::DEFINITION,
            serde_json::to_value(definition)?,
        )?;
        Ok(())
    }

    pub(crate) fn reserve_mcp_server(
        &mut self,
        definition: &McpServerDefinition,
        owner: Option<&str>,
    ) -> Result<Uuid, StoreError> {
        validate_definition(self.conn(), None, definition)?;
        let id = self.ids().new_uuid();
        self.conn().execute(
            "INSERT INTO local_mcp_definition (server, definition, owner, pending) VALUES (?1, ?2, ?3, 1)",
            params![id.as_bytes().as_slice(), serde_json::to_string(definition)?, owner],
        )?;
        self.changed(Change::McpServers);
        Ok(id)
    }

    /// The user's key for a hosted server: for the secret header it has, or
    /// as `Authorization`. `save` puts it into this device's secret store.
    pub fn add_mcp_key(
        &mut self,
        id: Uuid,
        save: impl FnOnce(&str) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        const HEADER: &str = "Authorization";
        let record = get_mcp_server(self.conn(), id)?.ok_or(StoreError::NotFound("MCP server"))?;
        let mut definition = record.definition.clone();
        let McpTransport::Http { headers, .. } = &mut definition.transport else {
            return Err(StoreError::Refused("Only a web server takes a key here."));
        };
        // Its card compares it with what the user approved.
        if record.pending_review {
            return Err(StoreError::Refused(
                "Finish connecting this server on its card in the chat.",
            ));
        }
        // A server set up on another device already says what it takes; only
        // the value is missing here.
        let mut secret = headers
            .iter()
            .filter(|header| header.value == SettingValue::Secret);
        if let Some(header) = secret.next() {
            if secret.next().is_some() {
                return Err(StoreError::Refused(
                    "This server takes several keys. Remove it and ask in a chat to connect it \
                     again.",
                ));
            }
            let name = header.name.clone();
            if record.definition.is_unencrypted() {
                return Err(StoreError::Refused(
                    "A server with credentials needs HTTPS.",
                ));
            }
            return save(&name);
        }
        headers.retain(|header| !header.name.trim().eq_ignore_ascii_case(HEADER));
        headers.push(Setting {
            name: HEADER.into(),
            value: SettingValue::Secret,
        });
        if definition.is_unencrypted() {
            return Err(StoreError::Refused(
                "A server with credentials needs HTTPS.",
            ));
        }
        validate_definition(self.conn(), Some(id), &definition)?;
        if record.runs_on_device.is_some() {
            self.conn().execute(
                "UPDATE local_mcp_definition SET definition = ?2 WHERE server = ?1 AND deleted = 0",
                params![
                    id.as_bytes().as_slice(),
                    serde_json::to_string(&definition)?
                ],
            )?;
            self.changed(Change::McpServers);
        } else {
            self.publish_mcp_definition(id, &definition, record.all_projects)?;
        }
        save(HEADER)
    }

    /// Gives a web server the address the user typed, and says under which
    /// ID it goes on. With the same host it stays the server it is, with its
    /// key and sign-in on every device. Another host never gets the old
    /// one's, nor what the user always allowed: there it is a new server, on
    /// where the old one was, and what the user made stricter stays so.
    pub fn set_mcp_address(&mut self, id: Uuid, address: &str) -> Result<Uuid, StoreError> {
        let record = get_mcp_server(self.conn(), id)?.ok_or(StoreError::NotFound("MCP server"))?;
        if record.pending_review {
            return Err(StoreError::Refused(
                "Finish connecting this server on its card in the chat.",
            ));
        }
        let mut definition = record.definition.clone();
        let McpTransport::Http { url, headers } = &mut definition.transport else {
            return Err(StoreError::Refused("Only a web server has an address."));
        };
        let has_key = headers.iter().any(|h| h.value == SettingValue::Secret);
        let old = std::mem::replace(url, address.trim().to_owned());
        let stays = same_host(&old, url);
        validate_definition(self.conn(), Some(id), &definition)?;
        if definition == record.definition {
            return Ok(id);
        }
        if has_key && definition.is_unencrypted() {
            return Err(StoreError::Refused(
                "A server with credentials needs HTTPS.",
            ));
        }
        if record.runs_on_device.is_some() {
            if !stays {
                return Err(StoreError::Refused(
                    "This server is only on this device, and its key belongs to the old address. \
                     Remove it and add the new one.",
                ));
            }
            self.conn().execute(
                "UPDATE local_mcp_definition SET definition = ?2 WHERE server = ?1 AND deleted = 0",
                params![
                    id.as_bytes().as_slice(),
                    serde_json::to_string(&definition)?
                ],
            )?;
            self.changed(Change::McpServers);
            return Ok(id);
        }
        if stays {
            self.publish_mcp_definition(id, &definition, record.all_projects)?;
            return Ok(id);
        }
        let new = self.ids().new_uuid();
        // The definition comes last, so that a partial sync shows no server
        // that is on where the user switched it off, or asks too little.
        for project in crate::ops::list_projects(self.conn())? {
            let on = servers_in_project(self.conn(), project.id)?
                .iter()
                .any(|server| server.id == id);
            if on != record.all_projects {
                self.set_mcp_server_enabled(new, project.id, on)?;
            }
        }
        for (tool, mut mark) in tool_marks(self.conn(), id)? {
            match mark.risk {
                Risk::Read => continue,
                // A mark for no known version only makes a tool stricter:
                // one that says it reads asks like a change, and one that
                // is critical by itself stays so.
                Risk::ReversibleWrite => mark.definition_hash = DefinitionHash(String::new()),
                Risk::Confirmable => {}
            }
            self.set_tool_mark(new, &tool, &mark)?;
        }
        if record.reviewed_definition {
            // From a proposal: a tool the user hasn't marked is critical.
            self.local_op(
                EntityKind::McpServer,
                new,
                "pendingReview",
                Value::Bool(false),
            )?;
        }
        self.publish_mcp_definition(new, &definition, record.all_projects)?;
        self.delete_mcp_server(id)?;
        Ok(new)
    }

    /// Replaces the value of one of a server's secrets on this device.
    /// `save` puts it into the secret store.
    pub fn replace_mcp_secret(
        &mut self,
        id: Uuid,
        setting: &str,
        save: impl FnOnce(&McpServerDefinition) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let record = get_mcp_server(self.conn(), id)?.ok_or(StoreError::NotFound("MCP server"))?;
        if record.pending_review {
            return Err(StoreError::Refused(
                "Finish connecting this server on its card in the chat.",
            ));
        }
        if !secret_names(&record.definition)
            .iter()
            .any(|name| name == setting)
        {
            return Err(StoreError::NotFound("setting"));
        }
        if record.definition.is_unencrypted() {
            return Err(StoreError::Refused(
                "A server with credentials needs HTTPS.",
            ));
        }
        save(&record.definition)?;
        // A connection that failed with the old value is tried again.
        self.changed(Change::McpServers);
        Ok(())
    }

    /// Changes a definition that nothing uses yet.
    pub(crate) fn redefine_reserved(
        &mut self,
        id: Uuid,
        definition: &McpServerDefinition,
    ) -> Result<(), StoreError> {
        let changed = self.conn().execute(
            "UPDATE local_mcp_definition SET definition = ?2
             WHERE server = ?1 AND pending = 1 AND deleted = 0",
            params![id.as_bytes().as_slice(), serde_json::to_string(definition)?],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound("MCP server"));
        }
        self.changed(Change::McpServers);
        Ok(())
    }

    pub(crate) fn activate_mcp_definition(
        &mut self,
        record: &McpServerRecord,
        all_projects: bool,
    ) -> Result<(), StoreError> {
        if record.runs_on_device.is_some() {
            self.conn().execute(
                "UPDATE local_mcp_definition SET pending = 0 WHERE server = ?1",
                [record.id.as_bytes().as_slice()],
            )?;
            self.changed(Change::McpServers);
        } else {
            validate_definition(self.conn(), Some(record.id), &record.definition)?;
            self.conn().execute(
                "DELETE FROM local_mcp_definition WHERE server = ?1",
                [record.id.as_bytes().as_slice()],
            )?;
            self.local_op(
                EntityKind::McpServer,
                record.id,
                "pendingReview",
                Value::Bool(false),
            )?;
            self.publish_mcp_definition(record.id, &record.definition, all_projects)?;
        }
        Ok(())
    }

    pub(crate) fn set_mcp_local_scope(
        &mut self,
        server: Uuid,
        all_projects: bool,
    ) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO local_mcp_scope (server, all_projects) VALUES (?1, ?2)",
            rusqlite::params![server.as_bytes().as_slice(), all_projects],
        )?;
        self.changed(Change::McpServers);
        Ok(())
    }

    /// Its "Always allow" entries go with it: they name the server, not its
    /// ID, so the next one with this name would have them.
    pub fn delete_mcp_server(&mut self, id: Uuid) -> Result<(), StoreError> {
        let record = get_mcp_server(self.conn(), id)?.ok_or(StoreError::NotFound("MCP server"))?;
        let tools = format!("{}__", record.definition.name);
        for grant in crate::ops::active_grants(self.conn())? {
            if grant.tool.starts_with(&tools) {
                self.set_grant(&grant, false)?;
            }
        }
        let local = self.conn().execute(
            "UPDATE local_mcp_definition SET deleted = 1 WHERE server = ?1 AND deleted = 0",
            [id.as_bytes().as_slice()],
        )?;
        if local > 0 {
            self.changed(Change::McpServers);
            return Ok(());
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
        if get_mcp_server(self.conn(), server)?
            .is_some_and(|record| record.runs_on_device.is_some())
        {
            self.conn().execute(
                "INSERT INTO local_mcp_switch (server, project, enabled) VALUES (?1, ?2, ?3)
                 ON CONFLICT (server, project) DO UPDATE SET enabled = excluded.enabled",
                rusqlite::params![
                    server.as_bytes().as_slice(),
                    project.as_bytes().as_slice(),
                    enabled
                ],
            )?;
            self.changed(Change::McpServers);
            return Ok(());
        }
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

fn validate_definition(
    conn: &Connection,
    id: Option<Uuid>,
    definition: &McpServerDefinition,
) -> Result<(), StoreError> {
    definition
        .validate()
        .map_err(|error| StoreError::Invalid(error.to_string()))?;
    if list_mcp_servers(conn)?
        .into_iter()
        .any(|server| server.definition.name == definition.name && Some(server.id) != id)
    {
        return Err(StoreError::Refused("a server with this name exists"));
    }
    Ok(())
}

/// Live servers, sorted by name.
pub fn list_mcp_servers(conn: &Connection) -> Result<Vec<McpServerRecord>, StoreError> {
    let mut servers = Vec::new();
    for (id, fields) in entities(conn, EntityKind::McpServer)? {
        if let Some(server) = record(id, &fields)? {
            servers.push(server);
        }
    }
    let mut local = conn.prepare(
        "SELECT server, definition, owner, pending FROM local_mcp_definition WHERE deleted = 0",
    )?;
    let mut rows = local.query([])?;
    while let Some(row) = rows.next()? {
        let id: Vec<u8> = row.get(0)?;
        let id =
            Uuid::from_slice(&id).map_err(|_| StoreError::Corrupt("local server ID".into()))?;
        let definition: String = row.get(1)?;
        servers.push(McpServerRecord {
            id,
            definition: serde_json::from_str(&definition)?,
            runs_on_device: row.get(2)?,
            pending_review: row.get(3)?,
            reviewed_definition: true,
            all_projects: false,
        });
    }
    servers.sort_by(|a, b| a.definition.name.cmp(&b.definition.name));
    Ok(servers)
}

/// Servers that were deleted, here or on another device, each with the names
/// of the secrets it used.
pub fn deleted_mcp_servers(conn: &Connection) -> Result<Vec<(Uuid, Vec<String>)>, StoreError> {
    let mut gone: Vec<_> = entities(conn, EntityKind::McpServer)?
        .into_iter()
        .filter(|(_, fields)| field_value(fields, field::DELETED) == Some(&Value::Bool(true)))
        .map(|(id, fields)| {
            // One this version can't read has no names it could know.
            let definition = field_value(&fields, field::DEFINITION)
                .and_then(|definition| serde_json::from_value(definition.clone()).ok());
            (
                id,
                definition.as_ref().map(secret_names).unwrap_or_default(),
            )
        })
        .collect();
    let mut local =
        conn.prepare("SELECT server, definition FROM local_mcp_definition WHERE deleted = 1")?;
    let mut rows = local.query([])?;
    while let Some(row) = rows.next()? {
        let id: Vec<u8> = row.get(0)?;
        let id =
            Uuid::from_slice(&id).map_err(|_| StoreError::Corrupt("local server ID".into()))?;
        let definition = serde_json::from_str(&row.get::<_, String>(1)?).ok();
        gone.push((
            id,
            definition.as_ref().map(secret_names).unwrap_or_default(),
        ));
    }
    Ok(gone)
}

fn secret_names(definition: &McpServerDefinition) -> Vec<String> {
    let settings = match &definition.transport {
        McpTransport::Http { headers, .. } => headers,
        McpTransport::Stdio { env, .. } => env,
    };
    settings
        .iter()
        .filter(|setting| setting.value == SettingValue::Secret)
        .map(|setting| setting.name.clone())
        .collect()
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
        pending_review: field_value(fields, "pendingReview") == Some(&Value::Bool(true)),
        reviewed_definition: field_value(fields, "pendingReview").is_some(),
        runs_on_device: None,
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
    let mut servers = Vec::new();
    for mut server in list_mcp_servers(conn)? {
        if server.pending_review {
            continue;
        }
        let enabled = if server.runs_on_device.is_some() {
            let on = conn
                .query_row(
                    "SELECT coalesce(switch.enabled, scope.all_projects), scope.all_projects
                 FROM local_mcp_scope scope LEFT JOIN local_mcp_switch switch
                 ON switch.server = scope.server AND switch.project = ?2 WHERE scope.server = ?1",
                    rusqlite::params![
                        server.id.as_bytes().as_slice(),
                        project.as_bytes().as_slice()
                    ],
                    |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
                )
                .optional()?;
            server.all_projects = on.is_some_and(|(_, all)| all);
            on.is_some_and(|(enabled, _)| enabled)
        } else {
            switches
                .get(&server.id)
                .copied()
                .unwrap_or(server.all_projects)
        };
        if enabled {
            servers.push(server);
        }
    }
    Ok(servers)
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
