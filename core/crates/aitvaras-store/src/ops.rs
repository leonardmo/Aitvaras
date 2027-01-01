//! The replicated op log (D8) and what it materializes: projects, grants,
//! MCP servers, their per-project switches and tool marks.
//!
//! Every change is an [`Op`] that sets one field of one entity, stamped with
//! a hybrid-logical-clock timestamp. A field's value is the one from the op
//! with the greatest timestamp (per-field last-writer-wins), so applying the
//! same ops in any order, any number of times, gives the same registers.
//! Deleting an entity sets its `deleted` field to `true`: a tombstone that
//! merges like any other field.
//!
//! **Bounded size.** For settings kinds ([`EntityKind::keeps_history`] is
//! false) only the newest op per field is kept: under last-writer-wins an
//! older op can never change a register again, so a peer that gets only the
//! newest converges all the same. Their op count grows with the number of
//! servers, tools and grants, never with how long the app is used.

use aitvaras_model::{
    DefinitionHash, Grant, MirrorSetting, Project, ProjectCode, ProjectId, ProjectSettings, RunsOn,
    StorageMode,
};
use aitvaras_sync::{ClockError, DeviceId, Timestamp};
use rusqlite::{Connection, OptionalExtension, Params, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::devices;
use crate::error::StoreError;
use crate::replication::sync_wall_limit;
use crate::store::{Change, WriteCtx};

/// The kinds of replicated entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntityKind {
    Project,
    Grant,
    McpServer,
    /// One server's switch in one project.
    McpServerProject,
    /// The user's mark for one MCP tool. Device records
    /// ([`crate::devices`]) and setting values ([`crate::settings`]) use
    /// this kind too, told apart by their fields:
    /// a version that doesn't know a kind refuses the whole batch it is
    /// in, so a new kind would stop sync with every older device.
    ToolMark,
    /// A memory ([`crate::memory`]).
    Memory,
}

impl EntityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EntityKind::Project => "project",
            EntityKind::Grant => "grant",
            EntityKind::McpServer => "mcpServer",
            EntityKind::McpServerProject => "mcpServerProject",
            EntityKind::ToolMark => "toolMark",
            EntityKind::Memory => "memory",
        }
    }

    /// Whether every op stays in the log (history, D8), or only the newest
    /// per field. Projects and memories keep their history; settings don't
    /// need it.
    pub fn keeps_history(self) -> bool {
        matches!(self, EntityKind::Project | EntityKind::Memory)
    }

    pub fn parse(text: &str) -> Result<Self, StoreError> {
        match text {
            "project" => Ok(EntityKind::Project),
            "grant" => Ok(EntityKind::Grant),
            "mcpServer" => Ok(EntityKind::McpServer),
            "mcpServerProject" => Ok(EntityKind::McpServerProject),
            "toolMark" => Ok(EntityKind::ToolMark),
            "memory" => Ok(EntityKind::Memory),
            other => Err(StoreError::Corrupt(format!(
                "unknown entity kind {other:?}"
            ))),
        }
    }

    fn change(self) -> Change {
        match self {
            EntityKind::Project => Change::Projects,
            EntityKind::Grant => Change::Grants,
            EntityKind::McpServer | EntityKind::McpServerProject | EntityKind::ToolMark => {
                Change::McpServers
            }
            EntityKind::Memory => Change::Memories,
        }
    }
}

/// One immutable change to one field.
#[derive(Clone, Debug, PartialEq)]
pub struct Op {
    pub id: Uuid,
    pub ts: Timestamp,
    pub kind: EntityKind,
    pub entity: Uuid,
    pub field: String,
    pub value: Value,
}

impl Op {
    fn change(&self) -> Change {
        match (self.kind, self.field.as_str()) {
            (EntityKind::ToolMark, name) if field::OF_DEVICES.contains(&name) => Change::Devices,
            (
                EntityKind::ToolMark,
                field::SETTING | field::SETTING_PROJECT | field::SETTING_VALUE,
            ) => Change::Settings,
            (EntityKind::ToolMark, field::LINK_ON) => Change::Projects,
            (kind, _) => kind.change(),
        }
    }
}

/// Field names. Kept in one place so a typo can't create a second field.
pub(crate) mod field {
    /// The fields of device records ([`crate::devices`]).
    pub const OF_DEVICES: [&str; 9] = [
        MESH_ID,
        PAIRED_MS,
        REVOKED_MS,
        KNOWN,
        REPLACED_BY,
        ADDRS,
        SIGNED,
        REMOVED_BY,
        AGENT_KEYS,
    ];
    pub const DELETED: &str = "deleted";
    pub const NAME: &str = "name";
    pub const CREATED_MS: &str = "createdMs";
    pub const PROJECT: &str = "project";
    pub const TOOL: &str = "tool";
    pub const DEFINITION_HASH: &str = "definitionHash";
    pub const ACTIVE: &str = "active";
    pub const DEFINITION: &str = "definition";
    pub const ALL_PROJECTS: &str = "allProjects";
    pub const SERVER: &str = "server";
    pub const ENABLED: &str = "enabled";
    pub const MARK: &str = "mark";
    pub const STORAGE: &str = "storage";
    pub const RUNS_ON: &str = "runsOn";
    pub const CREATED_ON: &str = "createdOn";
    pub const CODE: &str = "code";
    pub const MIRRORS: &str = "mirrors";
    pub const INSTRUCTIONS: &str = "instructions";
    /// The icon the user chose, and the one an agent picked. Two fields, so
    /// an agent's pick on one device never beats the user's on another.
    pub const GLYPH: &str = "glyph";
    pub const GLYPH_PICKED: &str = "glyphPicked";
    /// Where the user put a project among the others; none until they do.
    pub const ORDER: &str = "order";
    pub const MESH_ID: &str = "meshId";
    pub const PAIRED_MS: &str = "pairedMs";
    pub const REVOKED_MS: &str = "revokedMs";
    pub const KNOWN: &str = "known";
    pub const REPLACED_BY: &str = "replacedBy";
    pub const ADDRS: &str = "addrs";
    pub const SIGNED: &str = "signed";
    pub const REMOVED_BY: &str = "removedBy";
    /// What a device says about the agents' SSH keys ([`crate::agent_keys`]).
    pub const AGENT_KEYS: &str = "agentKeys";
    pub const SETTING: &str = "setting";
    pub const SETTING_PROJECT: &str = "settingProject";
    pub const SETTING_VALUE: &str = "settingValue";
    /// Whether one project may read another ([`crate::links`]).
    pub const LINK_ON: &str = "projectLink";
}

/// Stores `op` and updates its register if it's the newest write to that
/// field. Idempotent: applying an op twice changes nothing the second time.
/// Returns whether the register changed, or a memory was erased.
///
/// An erased memory takes no op that would bring its text back
/// ([`crate::memory`]).
pub fn apply_op(conn: &Connection, op: &Op) -> Result<bool, StoreError> {
    if crate::memory::refuses(conn, op)? {
        return Ok(false);
    }
    let value = serde_json::to_string(&op.value)?;
    let device = device_bytes(op.ts.device);
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO ops (id, wall, counter, device, kind, entity, field, value)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            op.id.as_bytes().as_slice(),
            wall(op.ts)?,
            op.ts.counter,
            device.as_slice(),
            op.kind.as_str(),
            op.entity.as_bytes().as_slice(),
            op.field,
            value,
        ],
    )?;
    if inserted == 0 {
        return Ok(false);
    }
    if op.kind == EntityKind::Project && op.field == field::STORAGE {
        // What this device's user said about who gets every file of the
        // project ends with any word about where it lives, from any device
        // and in whatever order they arrive. Saying it here writes it anew.
        conn.execute(
            "DELETE FROM project_files_shares WHERE project = ?1",
            [op.entity.as_bytes().as_slice()],
        )?;
    }
    // Row-value comparison orders by (wall, counter, device), the same
    // order as `Timestamp`; the device blob is big-endian so memcmp agrees.
    let updated = conn.execute(
        "INSERT INTO registers (kind, entity, field, value, wall, counter, device)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (kind, entity, field) DO UPDATE SET
             value = excluded.value, wall = excluded.wall,
             counter = excluded.counter, device = excluded.device
         WHERE (excluded.wall, excluded.counter, excluded.device)
             > (registers.wall, registers.counter, registers.device)",
        params![
            op.kind.as_str(),
            op.entity.as_bytes().as_slice(),
            op.field,
            value,
            wall(op.ts)?,
            op.ts.counter,
            device.as_slice(),
        ],
    )?;
    if !op.kind.keeps_history() || crate::memory::only_newest(op) {
        // Only the newest op per field stays: the one the register holds.
        if updated > 0 {
            conn.execute(
                "DELETE FROM ops WHERE kind = ?1 AND entity = ?2 AND field = ?3 AND id != ?4",
                params![
                    op.kind.as_str(),
                    op.entity.as_bytes().as_slice(),
                    op.field,
                    op.id.as_bytes().as_slice(),
                ],
            )?;
        } else {
            conn.execute(
                "DELETE FROM ops WHERE id = ?1",
                [op.id.as_bytes().as_slice()],
            )?;
        }
    }
    if crate::memory::erases(op) {
        crate::memory::remove_text(conn, op)?;
        // Also one that isn't the newest, so the writer empties the
        // write-ahead log.
        return Ok(true);
    }
    if updated > 0 {
        crate::memory::index_content_op(conn, op)?;
    }
    Ok(updated > 0)
}

impl WriteCtx<'_> {
    /// Creates, stores and applies a local op.
    pub fn local_op(
        &mut self,
        kind: EntityKind,
        entity: Uuid,
        field: &str,
        value: Value,
    ) -> Result<Op, StoreError> {
        let op = Op {
            id: self.ids().new_uuid(),
            ts: self.next_timestamp()?,
            kind,
            entity,
            field: field.to_owned(),
            value,
        };
        self.apply_received(&op)?;
        Ok(op)
    }

    /// Applies ops received from another peer. Far-ahead ops are stored
    /// separately and the rest of the batch continues. Returns how many
    /// of the incoming ops changed a register.
    pub fn merge_remote(&mut self, ops: &[Op]) -> Result<usize, StoreError> {
        let mut changed = 0;
        for op in ops {
            let pending = self.conn().query_row(
                "SELECT EXISTS(SELECT 1 FROM quarantined_ops WHERE id = ?1)",
                [op.id.as_bytes().as_slice()],
                |row| row.get::<_, bool>(0),
            )?;
            if !pending && self.merge_one(op)? {
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// Rechecks eligible quarantined ops against the local HLC and applies
    /// them atomically with removing them from quarantine.
    pub fn retry_quarantined(&mut self) -> Result<(), StoreError> {
        let ops = read_ops(
            self.conn(),
            "SELECT id, wall, counter, device, kind, entity, field, value FROM quarantined_ops
             WHERE wall <= ?1 ORDER BY wall, counter, device",
            [sync_wall_limit(self.now_ms())],
        )?;
        for op in &ops {
            match self.observe_timestamp(op.ts) {
                Ok(()) => {
                    self.conn().execute(
                        "DELETE FROM quarantined_ops WHERE id = ?1",
                        [op.id.as_bytes().as_slice()],
                    )?;
                    self.apply_received(op)?;
                    self.changed(Change::SyncClock);
                }
                // The system clock may have moved back since the SELECT.
                Err(StoreError::Clock(ClockError::RemoteTooFarAhead { .. })) => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn merge_one(&mut self, op: &Op) -> Result<bool, StoreError> {
        match self.observe_timestamp(op.ts) {
            Ok(()) => self.apply_received(op),
            Err(StoreError::Clock(ClockError::RemoteTooFarAhead { .. })) => {
                if crate::memory::refuses(self.conn(), op)? {
                    return Ok(false);
                }
                let inserted = self.conn().execute(
                    "INSERT INTO quarantined_ops (id, wall, counter, device, kind, entity, field, value)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
                     WHERE NOT EXISTS (SELECT 1 FROM ops WHERE id = ?1)",
                    params![
                        op.id.as_bytes().as_slice(),
                        wall(op.ts)?,
                        op.ts.counter,
                        device_bytes(op.ts.device).as_slice(),
                        op.kind.as_str(),
                        op.entity.as_bytes().as_slice(),
                        op.field,
                        serde_json::to_string(&op.value)?,
                    ],
                )?;
                if inserted > 0 {
                    self.changed(Change::SyncClock);
                }
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn apply_received(&mut self, op: &Op) -> Result<bool, StoreError> {
        let changed = apply_op(self.conn(), op)?;
        if changed {
            self.changed(op.change());
        }
        Ok(changed)
    }

    pub fn create_project(&mut self, name: &str) -> Result<Project, StoreError> {
        let id = ProjectId::new(self.ids());
        let created_ms = self.now_ms();
        self.local_op(EntityKind::Project, id.0, field::NAME, Value::from(name))?;
        self.local_op(
            EntityKind::Project,
            id.0,
            field::CREATED_MS,
            Value::from(created_ms),
        )?;
        Ok(Project {
            id,
            name: name.to_owned(),
            created_ms,
        })
    }

    /// Refused for General, whose name is the same on every device.
    pub fn rename_project(&mut self, id: ProjectId, name: &str) -> Result<(), StoreError> {
        if id == ProjectId::GENERAL {
            return Err(StoreError::Refused("General can't be renamed"));
        }
        if !project_is_live(self.conn(), id)? {
            return Err(StoreError::NotFound("project"));
        }
        self.local_op(EntityKind::Project, id.0, field::NAME, Value::from(name))?;
        Ok(())
    }

    pub fn delete_project(&mut self, id: ProjectId) -> Result<(), StoreError> {
        if id == ProjectId::GENERAL {
            return Err(StoreError::Refused("General can't be deleted"));
        }
        self.local_op(EntityKind::Project, id.0, field::DELETED, Value::Bool(true))?;
        crate::drafts::forget(self, crate::drafts::Place::NewChat(id))?;
        crate::memory::trash_project(self, id)
    }

    /// Sets the project's storage mode (D22). Refused for General, whose
    /// folder Aitvaras keeps per device.
    pub fn set_project_storage(
        &mut self,
        id: ProjectId,
        storage: &StorageMode,
    ) -> Result<(), StoreError> {
        if id == ProjectId::GENERAL {
            return Err(StoreError::Refused("General's storage can't change"));
        }
        if !project_is_live(self.conn(), id)? {
            return Err(StoreError::NotFound("project"));
        }
        let value = serde_json::to_value(storage)?;
        self.local_op(EntityKind::Project, id.0, field::STORAGE, value)?;
        Ok(())
    }

    /// Sets where the project's new chats run.
    pub fn set_project_runs_on(
        &mut self,
        id: ProjectId,
        runs_on: &RunsOn,
    ) -> Result<(), StoreError> {
        if !project_is_live(self.conn(), id)? {
            return Err(StoreError::NotFound("project"));
        }
        let value = serde_json::to_value(runs_on)?;
        self.local_op(EntityKind::Project, id.0, field::RUNS_ON, value)?;
        Ok(())
    }

    /// Keeps which device (mesh ID, hex) a new project was started for.
    pub fn set_project_created_on(
        &mut self,
        id: ProjectId,
        device: &str,
    ) -> Result<(), StoreError> {
        if !project_is_live(self.conn(), id)? {
            return Err(StoreError::NotFound("project"));
        }
        self.local_op(
            EntityKind::Project,
            id.0,
            field::CREATED_ON,
            Value::from(device),
        )?;
        Ok(())
    }

    /// Keeps where the project's files can come from.
    pub fn set_project_code(
        &mut self,
        id: ProjectId,
        code: &ProjectCode,
    ) -> Result<(), StoreError> {
        if !project_is_live(self.conn(), id)? {
            return Err(StoreError::NotFound("project"));
        }
        let value = serde_json::to_value(code)?;
        self.local_op(EntityKind::Project, id.0, field::CODE, value)?;
        Ok(())
    }

    /// Sets what every agent in the project is told (empty: nothing).
    pub fn set_project_instructions(
        &mut self,
        id: ProjectId,
        instructions: &str,
    ) -> Result<(), StoreError> {
        if !project_is_live(self.conn(), id)? {
            return Err(StoreError::NotFound("project"));
        }
        self.local_op(
            EntityKind::Project,
            id.0,
            field::INSTRUCTIONS,
            Value::from(instructions),
        )?;
        Ok(())
    }

    /// Sets the project's icon, a name of the design set (empty: Aitvaras
    /// picks one). The caller checks the name.
    pub fn set_project_glyph(&mut self, id: ProjectId, glyph: &str) -> Result<(), StoreError> {
        self.project_glyph(id, field::GLYPH, glyph)
    }

    /// Stores the icon an agent picked. The user's own stays in front.
    pub fn pick_project_glyph(&mut self, id: ProjectId, glyph: &str) -> Result<(), StoreError> {
        self.project_glyph(id, field::GLYPH_PICKED, glyph)
    }

    fn project_glyph(&mut self, id: ProjectId, field: &str, glyph: &str) -> Result<(), StoreError> {
        if !project_is_live(self.conn(), id)? {
            return Err(StoreError::NotFound("project"));
        }
        self.local_op(EntityKind::Project, id.0, field, Value::from(glyph))?;
        Ok(())
    }

    /// Puts a project in the place of `target`; the ones between shift by
    /// one. General is always first, so in its place means right after it.
    pub fn move_project(&mut self, id: ProjectId, target: ProjectId) -> Result<(), StoreError> {
        if id == ProjectId::GENERAL {
            return Err(StoreError::Refused("General stays first."));
        }
        let mut projects = ordered_projects(self.conn())?;
        projects.retain(|(project, _)| project.id != ProjectId::GENERAL);
        let place = |of: ProjectId| projects.iter().position(|(project, _)| project.id == of);
        let from = place(id).ok_or(StoreError::NotFound("project"))?;
        let to = match target {
            ProjectId::GENERAL => 0,
            target => place(target).ok_or(StoreError::NotFound("project"))?,
        };
        if from == to {
            return Ok(());
        }
        let moved = projects.remove(from);
        projects.insert(to, moved);
        let at = |index: usize| projects.get(index).and_then(|(_, order)| *order);
        let before = to.checked_sub(1).map_or(Some(0), at);
        let after = match projects.get(to + 1) {
            Some((_, order)) => *order,
            None => before
                .map(|before| before + 2 * ORDER_STEP)
                .filter(|after| *after <= MAX_ORDER),
        };
        // Between its neighbors, so one write moves it. Without room, or next
        // to one that has no place yet, all get a new one.
        if let (Some(before), Some(after)) = (before, after)
            && after.saturating_sub(before) >= 2
        {
            let order = before + (after - before) / 2;
            self.local_op(EntityKind::Project, id.0, field::ORDER, order.into())?;
            return Ok(());
        }
        let mut order = 0;
        for (project, _) in projects {
            order += ORDER_STEP;
            self.local_op(
                EntityKind::Project,
                project.id.0,
                field::ORDER,
                order.into(),
            )?;
        }
        Ok(())
    }

    /// Sets which devices keep mirrors of the project's chats.
    pub fn set_project_mirrors(
        &mut self,
        id: ProjectId,
        mirrors: &MirrorSetting,
    ) -> Result<(), StoreError> {
        if !project_is_live(self.conn(), id)? {
            return Err(StoreError::NotFound("project"));
        }
        let value = serde_json::to_value(mirrors)?;
        self.local_op(EntityKind::Project, id.0, field::MIRRORS, value)?;
        Ok(())
    }

    /// Creates the built-in General project (D2) unless this device already
    /// knows it. Its ID is the same everywhere, so every device's copy
    /// merges into one. Returns whether it wrote.
    pub fn ensure_general(&mut self) -> Result<bool, StoreError> {
        if project_is_live(self.conn(), ProjectId::GENERAL)? {
            return Ok(false);
        }
        let id = ProjectId::GENERAL.0;
        self.local_op(EntityKind::Project, id, field::NAME, Value::from("General"))?;
        self.local_op(EntityKind::Project, id, field::CREATED_MS, Value::from(0))?;
        Ok(true)
    }

    /// Turns an exact grant on or off.
    pub fn set_grant(&mut self, grant: &Grant, active: bool) -> Result<(), StoreError> {
        let entity = grant_entity(grant);
        // The identifying fields are written each time; they never differ
        // for one entity, so merging them is harmless.
        self.local_op(
            EntityKind::Grant,
            entity,
            field::PROJECT,
            Value::from(grant.project.to_string()),
        )?;
        self.local_op(
            EntityKind::Grant,
            entity,
            field::TOOL,
            Value::from(grant.tool.clone()),
        )?;
        self.local_op(
            EntityKind::Grant,
            entity,
            field::DEFINITION_HASH,
            Value::from(grant.definition_hash.0.clone()),
        )?;
        self.local_op(
            EntityKind::Grant,
            entity,
            field::ACTIVE,
            Value::Bool(active),
        )?;
        Ok(())
    }
}

/// A grant's entity ID is derived from what it grants, so the same grant
/// made on two devices is one entity and merges.
pub fn grant_entity(grant: &Grant) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(grant.project.as_bytes());
    hasher.update([0]);
    hasher.update(grant.tool.as_bytes());
    hasher.update([0]);
    hasher.update(grant.definition_hash.0.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

/// Whether an active grant covers exactly this project, tool and definition.
/// A grant counts only while its project is live: deleting a project turns
/// its grants off, also when the deletion and the grant were made on
/// different devices.
pub fn has_grant(conn: &Connection, grant: &Grant) -> Result<bool, StoreError> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM registers WHERE kind = 'grant' AND entity = ?1 AND field = ?2",
            params![grant_entity(grant).as_bytes().as_slice(), field::ACTIVE],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.as_deref() == Some("true") && project_is_live(conn, grant.project)?)
}

/// Whether the project exists here (has a name) and isn't deleted.
pub fn project_is_live(conn: &Connection, project: ProjectId) -> Result<bool, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT field, value FROM registers WHERE kind = 'project' AND entity = ?1 \
         AND field IN (?2, ?3)",
    )?;
    let mut rows = statement.query(params![
        project.0.as_bytes().as_slice(),
        field::NAME,
        field::DELETED
    ])?;
    let mut named = false;
    let mut deleted = false;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let value: String = row.get(1)?;
        if name == field::NAME {
            named = true;
        } else if value == "true" {
            deleted = true;
        }
    }
    Ok(named && !deleted)
}

/// Every active grant, for settings screens and tests.
pub fn active_grants(conn: &Connection) -> Result<Vec<Grant>, StoreError> {
    let mut grants = Vec::new();
    for (_, fields) in entities(conn, EntityKind::Grant)? {
        if field_value(&fields, field::ACTIVE) != Some(&Value::Bool(true)) {
            continue;
        }
        let text = |name| {
            field_value(&fields, name)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let (Some(project), Some(tool), Some(hash)) = (
            text(field::PROJECT),
            text(field::TOOL),
            text(field::DEFINITION_HASH),
        ) else {
            continue;
        };
        let project = project
            .parse()
            .map_err(|_| StoreError::Corrupt("grant project id".into()))?;
        if !project_is_live(conn, project)? {
            continue;
        }
        grants.push(Grant {
            project,
            tool,
            definition_hash: DefinitionHash(hash),
        });
    }
    grants.sort_by(|a, b| {
        (a.project, &a.tool, &a.definition_hash).cmp(&(b.project, &b.tool, &b.definition_hash))
    });
    Ok(grants)
}

/// The room left between two projects, so that most moves write one field.
const ORDER_STEP: u64 = 1 << 20;
const MAX_ORDER: u64 = u32::MAX as u64 * ORDER_STEP;

/// Live projects: General, then those the user put in order, then the others
/// by name (case-insensitive).
pub fn list_projects(conn: &Connection) -> Result<Vec<Project>, StoreError> {
    let projects = ordered_projects(conn)?;
    Ok(projects.into_iter().map(|(project, _)| project).collect())
}

fn ordered_projects(conn: &Connection) -> Result<Vec<(Project, Option<u64>)>, StoreError> {
    let mut projects = Vec::new();
    for (entity, fields) in entities(conn, EntityKind::Project)? {
        if field_value(&fields, field::DELETED) == Some(&Value::Bool(true)) {
            continue;
        }
        // A project whose name hasn't arrived yet (partial sync) is skipped
        // until it has one.
        let Some(name) = field_value(&fields, field::NAME).and_then(Value::as_str) else {
            continue;
        };
        let created_ms = field_value(&fields, field::CREATED_MS)
            .and_then(Value::as_u64)
            .unwrap_or(0);
        // Another device may have written anything: a large one would leave
        // no room behind it.
        let order = field_value(&fields, field::ORDER)
            .and_then(Value::as_u64)
            .filter(|order| *order <= MAX_ORDER);
        let project = Project {
            id: ProjectId(entity),
            name: name.to_owned(),
            created_ms,
        };
        projects.push((project, order));
    }
    projects.sort_by_cached_key(|(project, order)| {
        (
            project.id != ProjectId::GENERAL,
            order.unwrap_or(u64::MAX),
            project.name.to_lowercase(),
            project.id,
        )
    });
    Ok(projects)
}

pub fn get_project(conn: &Connection, id: ProjectId) -> Result<Option<Project>, StoreError> {
    Ok(list_projects(conn)?.into_iter().find(|p| p.id == id))
}

/// Live presence is only exchanged between devices where the project
/// can run. Unknown storage modes must not inherit the linked-folder default.
pub fn presence_storage(
    conn: &Connection,
    id: ProjectId,
) -> Result<Option<StorageMode>, StoreError> {
    if get_project(conn, id)?.is_none() {
        return Ok(None);
    }
    if id == ProjectId::GENERAL {
        return Ok(Some(StorageMode::LinkedFolder));
    }
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM registers WHERE kind = 'project' AND entity = ?1 AND field = ?2",
            params![id.0.as_bytes().as_slice(), field::STORAGE],
            |row| row.get(0),
        )
        .optional()?;
    let Some(raw) = raw else {
        return Ok(Some(StorageMode::default()));
    };
    let mut storage = serde_json::from_str(&raw).ok();
    if let Some(StorageMode::OneDevice { device }) = &mut storage {
        *device = devices::successor(conn, device)?;
    }
    Ok(storage)
}

/// A project's settings. A value this build can't read (written by a newer
/// one) counts as the default, so it never hides the project.
pub fn project_settings(conn: &Connection, id: ProjectId) -> Result<ProjectSettings, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT field, value FROM registers WHERE kind = 'project' AND entity = ?1 \
         AND field IN (?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    let mut rows = statement.query(params![
        id.0.as_bytes().as_slice(),
        field::STORAGE,
        field::RUNS_ON,
        field::MIRRORS,
        field::INSTRUCTIONS,
        field::CREATED_ON,
        field::CODE
    ])?;
    let mut settings = ProjectSettings::default();
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let value: String = row.get(1)?;
        if name == field::STORAGE {
            settings.storage = serde_json::from_str(&value).unwrap_or_default();
        } else if name == field::MIRRORS {
            settings.mirrors = serde_json::from_str(&value).unwrap_or_default();
        } else if name == field::INSTRUCTIONS {
            settings.instructions = serde_json::from_str(&value).unwrap_or_default();
        } else if name == field::CREATED_ON {
            settings.created_on = serde_json::from_str(&value).unwrap_or_default();
        } else if name == field::CODE {
            settings.code = serde_json::from_str(&value).unwrap_or_default();
        } else {
            settings.runs_on = serde_json::from_str(&value).unwrap_or_default();
        }
    }
    if id == ProjectId::GENERAL {
        settings.storage = StorageMode::LinkedFolder;
    }
    // A device that came back with a new key keeps what was set for it.
    if let StorageMode::OneDevice { device } = &mut settings.storage {
        *device = devices::successor(conn, device)?;
    }
    if let RunsOn::Device { device } = &mut settings.runs_on {
        *device = devices::successor(conn, device)?;
    }
    if let Some(device) = &mut settings.created_on {
        *device = devices::successor(conn, device)?;
    }
    if let Some(device) = &mut settings.code.on {
        *device = devices::successor(conn, device)?;
    }
    follow_keys(conn, &mut settings.mirrors)?;
    Ok(settings)
}

/// A project's stored icons; empty and unreadable ones count as none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectGlyphs {
    pub chosen: Option<String>,
    pub picked: Option<String>,
}

pub fn project_glyphs(conn: &Connection, id: ProjectId) -> Result<ProjectGlyphs, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT field, value FROM registers WHERE kind = 'project' AND entity = ?1 \
         AND field IN (?2, ?3)",
    )?;
    let mut rows = statement.query(params![
        id.0.as_bytes().as_slice(),
        field::GLYPH,
        field::GLYPH_PICKED
    ])?;
    let mut glyphs = ProjectGlyphs::default();
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let value: String = row.get(1)?;
        let glyph = serde_json::from_str::<String>(&value)
            .ok()
            .filter(|glyph| !glyph.is_empty());
        if name == field::GLYPH {
            glyphs.chosen = glyph;
        } else {
            glyphs.picked = glyph;
        }
    }
    Ok(glyphs)
}

/// Names the devices of a mirror setting by the keys they use now.
fn follow_keys(conn: &Connection, setting: &mut MirrorSetting) -> Result<(), StoreError> {
    if let MirrorSetting::Selected { devices: named } = setting {
        let mut now: Vec<String> = Vec::with_capacity(named.len());
        for device in named.iter() {
            let device = devices::successor(conn, device)?;
            if !now.contains(&device) {
                now.push(device);
            }
        }
        *named = now;
    }
    Ok(())
}

/// The project's mirror setting, or `None` when this device doesn't know
/// the project yet or can't read its setting (one from a newer version):
/// then it keeps no copies rather than guess.
pub fn known_mirror_setting(
    conn: &Connection,
    id: ProjectId,
) -> Result<Option<aitvaras_model::MirrorSetting>, StoreError> {
    if get_project(conn, id)?.is_none() {
        return Ok(None);
    }
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM registers WHERE kind = 'project' AND entity = ?1 AND field = ?2",
            params![id.0.as_bytes().as_slice(), field::MIRRORS],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match value {
        None => Some(aitvaras_model::MirrorSetting::default()),
        Some(value) => match serde_json::from_str(&value) {
            Ok(mut setting) => {
                follow_keys(conn, &mut setting)?;
                Some(setting)
            }
            Err(_) => None,
        },
    })
}

/// All stored ops in timestamp order (for sync and tests).
pub fn all_ops(conn: &Connection) -> Result<Vec<Op>, StoreError> {
    read_ops(
        conn,
        "SELECT id, wall, counter, device, kind, entity, field, value FROM ops
         ORDER BY wall, counter, device",
        [],
    )
}

pub(crate) fn read_ops(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<Vec<Op>, StoreError> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(params, |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, u32>(2)?,
            row.get::<_, Vec<u8>>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Vec<u8>>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
        ))
    })?;
    let mut ops = Vec::new();
    for row in rows {
        let (id, wall_ms, counter, device, kind, entity, field, value) = row?;
        ops.push(Op {
            id: uuid_from(&id)?,
            ts: Timestamp {
                wall_ms: u64::try_from(wall_ms)
                    .map_err(|_| StoreError::Corrupt("negative wall time".into()))?,
                counter,
                device: DeviceId(device_from(&device)?),
            },
            kind: EntityKind::parse(&kind)?,
            entity: uuid_from(&entity)?,
            field,
            value: serde_json::from_str(&value)?,
        });
    }
    Ok(ops)
}

/// Every register as (kind, entity, field, value), sorted: two peers with
/// the same ops have equal digests.
pub fn registers_digest(
    conn: &Connection,
) -> Result<Vec<(String, Uuid, String, String)>, StoreError> {
    let mut statement = conn
        .prepare("SELECT kind, entity, field, value FROM registers ORDER BY kind, entity, field")?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut digest = Vec::new();
    for row in rows {
        let (kind, entity, field, value) = row?;
        digest.push((kind, uuid_from(&entity)?, field, value));
    }
    Ok(digest)
}

pub(crate) type Fields = Vec<(String, Value)>;

/// The current fields of every entity of `kind`, in entity order.
pub(crate) fn entities(
    conn: &Connection,
    kind: EntityKind,
) -> Result<Vec<(Uuid, Fields)>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT entity, field, value FROM registers WHERE kind = ?1 ORDER BY entity, field",
    )?;
    let rows = statement.query_map([kind.as_str()], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut entities: Vec<(Uuid, Fields)> = Vec::new();
    for row in rows {
        let (entity, field, value) = row?;
        let entity = uuid_from(&entity)?;
        let value: Value = serde_json::from_str(&value)?;
        match entities.last_mut() {
            Some((last, fields)) if *last == entity => fields.push((field, value)),
            _ => entities.push((entity, vec![(field, value)])),
        }
    }
    Ok(entities)
}

pub(crate) fn field_value<'a>(fields: &'a Fields, name: &str) -> Option<&'a Value> {
    fields
        .iter()
        .find(|(field, _)| field == name)
        .map(|(_, value)| value)
}

pub(crate) fn wall(ts: Timestamp) -> Result<i64, StoreError> {
    i64::try_from(ts.wall_ms).map_err(|_| StoreError::Corrupt("wall time out of range".into()))
}

fn device_bytes(device: DeviceId) -> [u8; 16] {
    device.0.to_be_bytes()
}

pub(crate) fn device_from(bytes: &[u8]) -> Result<u128, StoreError> {
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| StoreError::Corrupt("device is not 16 bytes".into()))?;
    Ok(u128::from_be_bytes(bytes))
}

pub(crate) fn uuid_from(bytes: &[u8]) -> Result<Uuid, StoreError> {
    Uuid::from_slice(bytes).map_err(|_| StoreError::Corrupt("id is not 16 bytes".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every operation is for the other devices too, so whatever it
    /// announces has to start a round with them.
    #[test]
    fn every_operation_announces_a_synced_change() {
        let marks = field::OF_DEVICES.into_iter().chain([
            field::SETTING,
            field::SETTING_PROJECT,
            field::SETTING_VALUE,
            field::LINK_ON,
        ]);
        let kinds = [
            EntityKind::Project,
            EntityKind::Grant,
            EntityKind::McpServer,
            EntityKind::McpServerProject,
            EntityKind::ToolMark,
            EntityKind::Memory,
        ];
        let any = kinds.into_iter().map(|kind| (kind, "name"));
        for (kind, name) in any.chain(marks.map(|name| (EntityKind::ToolMark, name))) {
            let op = Op {
                id: Uuid::nil(),
                ts: Timestamp {
                    wall_ms: 0,
                    counter: 0,
                    device: DeviceId(0),
                },
                kind,
                entity: Uuid::nil(),
                field: name.to_owned(),
                value: Value::Null,
            };
            assert!(op.change().is_synced(), "{kind:?} {name}");
        }
    }
}
