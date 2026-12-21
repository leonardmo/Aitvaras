//! Linked projects (`docs/features/projects.md`): chats of one project may
//! read another one's files. The user allows each link, in one direction.
//!
//! Replicated like a setting: [`EntityKind::ToolMark`] ops told apart by
//! their fields, one entity per direction, only the newest op kept.

use aitvaras_model::{Project, ProjectId};
use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::StoreError;
use crate::ops::{EntityKind, field, get_project};
use crate::store::WriteCtx;

fn entity(project: ProjectId, reads: ProjectId) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"projectLink\0");
    hasher.update(project.0.as_bytes());
    hasher.update(reads.0.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

fn register(conn: &Connection, entity: Uuid, name: &str) -> Result<Option<Value>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT value FROM registers WHERE kind = ?1 AND entity = ?2 AND field = ?3",
    )?;
    let mut rows = stmt.query(params![
        EntityKind::ToolMark.as_str(),
        entity.as_bytes().as_slice(),
        name
    ])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    Ok(serde_json::from_str(&row.get::<_, String>(0)?).ok())
}

/// Whether chats of `project` may read the files of `reads` now. Both must
/// still exist.
pub fn may_read(
    conn: &Connection,
    project: ProjectId,
    reads: ProjectId,
) -> Result<bool, StoreError> {
    let on = register(conn, entity(project, reads), field::LINK_ON)?;
    Ok(on == Some(Value::Bool(true))
        && get_project(conn, project)?.is_some()
        && get_project(conn, reads)?.is_some())
}

/// The projects whose files chats of `project` may read, by name.
pub fn linked(conn: &Connection, project: ProjectId) -> Result<Vec<Project>, StoreError> {
    let mut out = Vec::new();
    for other in crate::ops::list_projects(conn)? {
        if may_read(conn, project, other.id)? {
            out.push(other);
        }
    }
    Ok(out)
}

impl WriteCtx<'_> {
    /// Lets chats of `project` read the files of `reads`, or no longer. The
    /// caller has the user's yes.
    pub fn set_project_link(
        &mut self,
        project: ProjectId,
        reads: ProjectId,
        on: bool,
    ) -> Result<(), StoreError> {
        if on {
            if project == reads || reads == ProjectId::GENERAL {
                return Err(StoreError::Refused("This project can't be linked."));
            }
            for id in [project, reads] {
                if get_project(self.conn(), id)?.is_none() {
                    return Err(StoreError::NotFound("project"));
                }
            }
        }
        let entity = entity(project, reads);
        let kind = EntityKind::ToolMark;
        self.local_op(kind, entity, field::LINK_ON, Value::Bool(on))?;
        Ok(())
    }
}
