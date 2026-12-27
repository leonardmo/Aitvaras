//! Which of the user's devices may use this one (D35).
//!
//! Being paired is enough to sync and to read chat copies. Running
//! something here takes this device's own yes, kept in its database only.

use rusqlite::{Connection, OptionalExtension, params};

use crate::accepted::{self, DeviceRole};
use crate::devices::{self, Standing};
use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

/// Why a device that was turned down can't ask yet.
pub const TURNED_DOWN: &str = "you said no to this device, so it can ask again tomorrow";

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

/// How long a request waits, and how long a no holds: a day.
pub const ASK_LASTS_MS: u64 = 24 * 60 * 60 * 1000;

/// A device's request to use this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Waits { asked_ms: u64 },
    TurnedDown,
}

/// What `mesh_id` asked, if that still counts at `now_ms`: it's paired, may
/// not use this device yet, and asked or was turned down within a day.
pub fn ask(conn: &Connection, mesh_id: &str, now_ms: u64) -> Result<Option<Ask>, StoreError> {
    let id = mesh_id.to_ascii_lowercase();
    let row: Option<(i64, Option<i64>)> = conn
        .prepare_cached("SELECT asked_ms, declined_ms FROM access_asks WHERE mesh_id = ?1")?
        .query_row([&id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((asked_ms, declined_ms)) = row else {
        return Ok(None);
    };
    let time = |at: i64| u64::try_from(at).unwrap_or(0);
    let (asked_ms, declined_ms) = (time(asked_ms), declined_ms.map(time));
    // One from the future (the clock was set back) counts as old.
    let fresh = |at: u64| now_ms.checked_sub(at).is_some_and(|age| age < ASK_LASTS_MS);
    if !fresh(declined_ms.unwrap_or(asked_ms))
        || devices::standing(conn, &id)? != Standing::Paired
        || may_use(conn, &id)?
    {
        return Ok(None);
    }
    Ok(Some(match declined_ms {
        Some(_) => Ask::TurnedDown,
        None => Ask::Waits { asked_ms },
    }))
}

/// The other devices where the user can let `device` use this one, by name.
pub fn allow_on(conn: &Connection, me: &str, device: &str) -> Result<Vec<String>, StoreError> {
    let mut out = Vec::new();
    for other in accepted::group(conn)? {
        if !other.mesh_id.eq_ignore_ascii_case(me)
            && !other.mesh_id.eq_ignore_ascii_case(device)
            && may_change(conn, Some(&other.mesh_id), device, true)?
        {
            out.push(other.name);
        }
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

fn stored(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

impl WriteCtx<'_> {
    /// Notes that `device` asks to use this one. It gives nothing. Returns
    /// whether that is new: a request that waits stays as it is.
    pub fn ask_access(&mut self, me: &str, device: &str) -> Result<bool, StoreError> {
        let id = device.to_ascii_lowercase();
        let screen = accepted::accepted(self.conn(), &id)?
            .is_some_and(|d| d.role == Some(DeviceRole::Screen));
        if id == me.to_ascii_lowercase() || devices::standing(self.conn(), &id)? != Standing::Paired
        {
            return Err(StoreError::NotFound("device"));
        }
        if !screen {
            return Err(StoreError::Refused("only a device with a screen can ask"));
        }
        let now = self.now_ms();
        if may_use(self.conn(), &id)? {
            return Ok(false);
        }
        match ask(self.conn(), &id, now)? {
            Some(Ask::Waits { .. }) => return Ok(false),
            Some(Ask::TurnedDown) => return Err(StoreError::Refused(TURNED_DOWN)),
            None => {}
        }
        self.conn().execute(
            "INSERT OR REPLACE INTO access_asks (mesh_id, asked_ms) VALUES (?1, ?2)",
            params![id, stored(now)],
        )?;
        self.changed(Change::Devices);
        Ok(true)
    }

    /// Forgets the requests and the noes that no longer count, so that
    /// every screen takes them away.
    pub fn end_asks(&mut self) -> Result<(), StoreError> {
        let now = self.now_ms();
        let ended = self.conn().execute(
            "DELETE FROM access_asks \
             WHERE coalesce(declined_ms, asked_ms) NOT BETWEEN ?1 AND ?2",
            params![stored((now + 1).saturating_sub(ASK_LASTS_MS)), stored(now)],
        )?;
        if ended > 0 {
            self.changed(Change::Devices);
        }
        Ok(())
    }

    /// The requests the user at this device wasn't told about, noted as
    /// told now.
    pub fn asks_to_say(&mut self) -> Result<Vec<String>, StoreError> {
        let new: Vec<String> = {
            let mut statement = self
                .conn()
                .prepare_cached("SELECT mesh_id FROM access_asks WHERE said = 0")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        if new.is_empty() {
            return Ok(new);
        }
        self.conn()
            .execute("UPDATE access_asks SET said = 1 WHERE said = 0", [])?;
        let now = self.now_ms();
        let mut out = Vec::new();
        for id in new {
            if matches!(ask(self.conn(), &id, now)?, Some(Ask::Waits { .. })) {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// Lets `device` use this one, or no longer, if `by` may say so
    /// ([`may_change`]). `asked_ms`: this answers the request made then,
    /// and counts only while that one waits. Returns whether anything
    /// changed.
    pub fn set_access(
        &mut self,
        me: &str,
        by: Option<&str>,
        device: &str,
        allow: bool,
        asked_ms: Option<u64>,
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
        let now = self.now_ms();
        let waits = match ask(self.conn(), &id, now)? {
            Some(Ask::Waits { asked_ms }) => Some(asked_ms),
            _ => None,
        };
        if asked_ms.is_some() && asked_ms != waits {
            return Err(StoreError::Refused("that request no longer waits"));
        }
        let answered = if allow {
            self.conn()
                .execute("DELETE FROM access_asks WHERE mesh_id = ?1", params![id])?
        } else if waits.is_some() && by.is_none_or(|by| !by.eq_ignore_ascii_case(&id)) {
            self.conn().execute(
                "UPDATE access_asks SET declined_ms = ?2 WHERE mesh_id = ?1",
                params![id, stored(now)],
            )?
        } else {
            0
        } > 0;
        let changed = if allow {
            self.conn().execute(
                "INSERT OR IGNORE INTO device_access (mesh_id) VALUES (?1)",
                params![id],
            )?
        } else {
            self.conn()
                .execute("DELETE FROM device_access WHERE mesh_id = ?1", params![id])?
        } > 0;
        if allow {
            crate::project_code::allowed_again(self, &id)?;
        } else if changed || !answered {
            // Nor does it get any project's code from here, or bring any. A
            // no to its request takes nothing away that it had.
            let ended = self.conn().execute(
                "DELETE FROM project_code WHERE asked_by = ?1 AND wanted = 1",
                params![id],
            )?;
            if ended > 0 {
                self.changed(Change::Projects);
            }
            crate::project_code::unshare_all(self, &id)?;
        }
        if changed && allow {
            crate::subchats::allowed_again(self, &id)?;
        }
        if changed || answered {
            self.changed(Change::Devices);
        }
        Ok(changed || answered)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A request holds for a day by this device's clock, also when that was
    /// set back.
    #[test]
    fn a_request_counts_for_a_day_and_never_from_the_future() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrate::migrate_to(&mut conn, 44).unwrap();
        let id = "aa".repeat(32);
        conn.execute(
            "INSERT INTO accepted_devices (mesh_id, role) VALUES (?1, 'screen')",
            [&id],
        )
        .unwrap();
        let asked_ms = 5 * ASK_LASTS_MS;
        conn.execute(
            "INSERT INTO access_asks (mesh_id, asked_ms) VALUES (?1, ?2)",
            params![id, stored(asked_ms)],
        )
        .unwrap();
        let at = |now| ask(&conn, &id, now).unwrap();
        assert_eq!(at(asked_ms), Some(Ask::Waits { asked_ms }));
        assert_eq!(
            at(asked_ms + ASK_LASTS_MS - 1),
            Some(Ask::Waits { asked_ms })
        );
        assert_eq!(at(asked_ms + ASK_LASTS_MS), None);
        assert_eq!(at(asked_ms - 1), None);
    }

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
