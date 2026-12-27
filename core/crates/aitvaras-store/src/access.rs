//! Which of the user's devices may use this one (D35).
//!
//! Being paired is enough to sync and to read chat copies. Running
//! something here takes this device's own yes, kept in its database only.

use rusqlite::{Connection, params};

use crate::accepted::{self, DeviceRole};
use crate::devices::{self, Standing};
use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

/// One of the user's other devices, and whether it may use this one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    pub mesh_id: String,
    pub name: String,
    pub allowed: bool,
}

/// Whether `mesh_id` may use this device: it's paired, and was allowed.
pub fn may_use(conn: &Connection, mesh_id: &str) -> Result<bool, StoreError> {
    let id = mesh_id.to_ascii_lowercase();
    let allowed = conn
        .prepare_cached("SELECT 1 FROM device_access WHERE mesh_id = ?1")?
        .exists([&id])?;
    Ok(allowed && devices::standing(conn, &id)? == Standing::Paired)
}

/// The other devices of this one's group, by mesh ID.
pub fn list(conn: &Connection, me: &str) -> Result<Vec<Access>, StoreError> {
    let mut out = Vec::new();
    for device in accepted::group(conn)? {
        if device.mesh_id.eq_ignore_ascii_case(me) {
            continue;
        }
        out.push(Access {
            allowed: may_use(conn, &device.mesh_id)?,
            mesh_id: device.mesh_id,
            name: device.name,
        });
    }
    Ok(out)
}

/// Whether `by` may let `device` use this one (or no longer): the user says
/// it on a device with a screen. `by` is `None` for the user at this
/// device.
///
/// Any device can remove the others, and the last screen left lets in new
/// ones alone (D9). So that a hacked device can't use either to help
/// itself, only devices that may use this one can allow any once a screen
/// was removed, and a device speaks for itself only if there was never
/// another screen.
pub fn may_change(
    conn: &Connection,
    by: Option<&str>,
    device: &str,
    allow: bool,
) -> Result<bool, StoreError> {
    let Some(by) = by else { return Ok(true) };
    let group = accepted::group(conn)?;
    let role = |id: &str| {
        group
            .iter()
            .find(|d| d.mesh_id.eq_ignore_ascii_case(id))
            .map(|d| d.role)
    };
    // A device from before approvals hasn't said that it has a screen.
    if role(by) != Some(Some(DeviceRole::Screen)) {
        return Ok(false);
    }
    if !allow || may_use(conn, by)? {
        return Ok(true);
    }
    let itself = by.eq_ignore_ascii_case(device);
    for other in accepted::rows(conn)? {
        let screen = other.role != Some(DeviceRole::Server);
        if screen
            && !other.mesh_id.eq_ignore_ascii_case(by)
            && (itself || devices::standing(conn, &other.mesh_id)? == Standing::Removed)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

impl WriteCtx<'_> {
    /// Lets `device` use this one, or no longer, if `by` may say so
    /// ([`may_change`]). Returns whether anything changed.
    pub fn set_access(
        &mut self,
        me: &str,
        by: Option<&str>,
        device: &str,
        allow: bool,
    ) -> Result<bool, StoreError> {
        let id = device.to_ascii_lowercase();
        if id == me.to_ascii_lowercase() || devices::standing(self.conn(), &id)? != Standing::Paired
        {
            return Err(StoreError::NotFound("device"));
        }
        if !may_change(self.conn(), by, &id, allow)? {
            return Err(StoreError::Refused(
                "allow it on that device itself, or on another one with a screen that may use it",
            ));
        }
        let changed = if allow {
            self.conn().execute(
                "INSERT OR IGNORE INTO device_access (mesh_id) VALUES (?1)",
                params![id],
            )?
        } else {
            self.conn()
                .execute("DELETE FROM device_access WHERE mesh_id = ?1", params![id])?
        } > 0;
        if !allow {
            // Nor does it get any project's code from here, or bring any.
            let ended = self.conn().execute(
                "DELETE FROM project_code WHERE asked_by = ?1 AND wanted = 1",
                params![id],
            )?;
            if ended > 0 {
                self.changed(Change::Projects);
            }
            self.conn().execute(
                "DELETE FROM project_code_shares WHERE device = ?1",
                params![id],
            )?;
        }
        if changed {
            if allow {
                crate::subchats::allowed_again(self, &id)?;
            }
            self.changed(Change::Devices);
        }
        Ok(changed)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn devices_paired_before_the_rule_stay_allowed_and_new_ones_arent() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrate::migrate_to(&mut conn, 30).unwrap();
        let (before, after) = ("aa".repeat(32), "bb".repeat(32));
        let add = |conn: &rusqlite::Connection, id: &str| {
            conn.execute(
                "INSERT INTO accepted_devices (mesh_id, role) VALUES (?1, 'screen')",
                [id],
            )
            .unwrap();
        };
        add(&conn, &before);
        crate::migrate::migrate_to(&mut conn, 31).unwrap();
        add(&conn, &after);
        let may = |id: &str| may_use(&conn, id).unwrap();
        assert!(may(&before));
        assert!(!may(&after));
        assert!(!may("never paired"));
    }
}
