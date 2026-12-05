//! Backups before migrations (server peer, `docs/ARCHITECTURE.md`).
//!
//! [`migrate_with_backup`] runs before [`crate::Store::open`]: when the
//! database needs a migration, it first writes a consistent copy
//! (`VACUUM INTO`) to the backup folder, keeps the newest [`KEEP_BACKUPS`],
//! and migrates. If a migration fails, the database file is replaced by
//! that copy, so a broken upgrade never leaves a half-migrated database.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::error::StoreError;
use crate::migrate::{MIGRATIONS, migrate_list, schema_version};

/// Backups kept per database; older ones are deleted.
pub const KEEP_BACKUPS: usize = 3;

/// What [`migrate_with_backup`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MigrationOutcome {
    /// New database or already current: nothing to back up.
    UpToDate,
    /// Backed up to `backup`, then migrated from `from` to `to`.
    Migrated { from: u32, to: u32, backup: PathBuf },
}

/// Backs the database up if it needs migrating, migrates it, and restores
/// the backup if a migration fails.
pub fn migrate_with_backup(db: &Path, backups: &Path) -> Result<MigrationOutcome, StoreError> {
    migrate_list_with_backup(db, backups, MIGRATIONS)
}

#[doc(hidden)]
/// [`migrate_with_backup`] over another migration list (tests).
pub fn migrate_list_with_backup(
    db: &Path,
    backups: &Path,
    migrations: &[(&str, &str)],
) -> Result<MigrationOutcome, StoreError> {
    let target = migrations.len() as u32;
    if !db.exists() {
        return Ok(MigrationOutcome::UpToDate);
    }
    let mut conn = Connection::open(db)?;
    let from = schema_version(&conn)?;
    if from > target {
        return Err(StoreError::NewerSchema {
            found: from,
            known: target,
        });
    }
    // A fresh file (version 0) has nothing worth keeping.
    if from == target || from == 0 {
        return Ok(MigrationOutcome::UpToDate);
    }
    fs::create_dir_all(backups).map_err(io)?;
    let backup = backups.join(backup_name(db, from));
    if backup.exists() {
        fs::remove_file(&backup).map_err(io)?;
    }
    let target_text = backup
        .to_str()
        .ok_or_else(|| StoreError::Invalid("backup path is not UTF-8".into()))?;
    conn.execute("VACUUM INTO ?1", [target_text])?;
    prune(db, backups)?;

    match migrate_list(&mut conn, migrations, target) {
        Ok(()) => Ok(MigrationOutcome::Migrated {
            from,
            to: target,
            backup,
        }),
        Err(error) => {
            drop(conn);
            restore(db, &backup)?;
            Err(error)
        }
    }
}

/// Replaces `db` with `backup`. The WAL and shared-memory files of the
/// failed run go too, or SQLite would replay them over the restored file.
fn restore(db: &Path, backup: &Path) -> Result<(), StoreError> {
    for suffix in ["-wal", "-shm"] {
        let side = sidecar(db, suffix);
        if side.exists() {
            fs::remove_file(&side).map_err(io)?;
        }
    }
    let staged = sidecar(db, ".restoring");
    fs::copy(backup, &staged).map_err(io)?;
    fs::rename(&staged, db).map_err(io)?;
    Ok(())
}

fn sidecar(db: &Path, suffix: &str) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn stem(db: &Path) -> String {
    db.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "db".into())
}

/// `<file>.v<version>.<millis>.bak`: sorts by age within one database.
fn backup_name(db: &Path, version: u32) -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{}.v{version}.{millis:016}.bak", stem(db))
}

/// The backups of `db`, oldest first.
pub fn list_backups(db: &Path, backups: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let prefix = format!("{}.v", stem(db));
    let mut found: Vec<(String, PathBuf)> = match fs::read_dir(backups) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                (name.starts_with(&prefix) && name.ends_with(".bak")).then(|| (name, e.path()))
            })
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(io(e)),
    };
    // The timestamp is the part after the version; compare by it.
    found.sort_by_key(|(name, _)| age_key(name));
    Ok(found.into_iter().map(|(_, p)| p).collect())
}

fn age_key(name: &str) -> String {
    name.trim_end_matches(".bak")
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn prune(db: &Path, backups: &Path) -> Result<(), StoreError> {
    let all = list_backups(db, backups)?;
    let excess = all.len().saturating_sub(KEEP_BACKUPS);
    for old in &all[..excess] {
        fs::remove_file(old).map_err(io)?;
    }
    Ok(())
}

fn io(error: std::io::Error) -> StoreError {
    StoreError::Invalid(format!("backup: {error}"))
}
