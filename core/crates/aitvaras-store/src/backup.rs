//! Backups before migrations (every app and the server,
//! `docs/ARCHITECTURE.md`).
//!
//! [`migrate_with_backup`] runs before [`crate::Store::open`]: when the
//! database needs a migration, it first writes a consistent copy
//! (`VACUUM INTO`) to the backup folder, migrates, and keeps the newest
//! [`KEEP_BACKUPS`]. If a migration fails, the database file is replaced by
//! that copy, so a broken upgrade never leaves a half-migrated database.
//! Nobody else may have the database open meanwhile; callers hold a lock.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::error::StoreError;
use crate::migrate::{MIGRATIONS, SCHEMA_VERSION, migrate_list, schema_version};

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

/// Why [`migrate_with_backup`] failed, by what it means for the data.
#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    /// The database is from a newer version. It was left untouched.
    #[error("the database has schema version {found}; this app knows up to {known}")]
    Newer { found: u32, known: u32 },
    /// The database couldn't be read. Nothing was changed.
    #[error(transparent)]
    Unreadable(StoreError),
    /// No backup could be written, so nothing was migrated.
    #[error("backup: {error}")]
    Backup {
        error: StoreError,
        /// The disk is full.
        no_space: bool,
    },
    /// A migration failed and the database was restored from `backup`.
    #[error("migration failed, restored from the backup: {error}")]
    Restored { error: StoreError, backup: PathBuf },
    /// A migration failed and so did the restore. `backup` has the data.
    #[error("migration failed ({error}) and so did restoring the backup: {restore}")]
    NotRestored {
        error: StoreError,
        restore: std::io::Error,
        backup: PathBuf,
    },
}

/// Whether [`migrate_with_backup`] would migrate `db`. Changes nothing
/// (SQLite may roll back an interrupted write to read it); an unreadable
/// database counts as no.
pub fn needs_migration(db: &Path) -> bool {
    matches!(read_version(db), Ok(Some(from)) if from > 0 && from < SCHEMA_VERSION)
}

/// Backs the database up if it needs migrating, migrates it, and restores
/// the backup if a migration fails.
pub fn migrate_with_backup(db: &Path, backups: &Path) -> Result<MigrationOutcome, MigrateError> {
    migrate_list_with_backup(db, backups, MIGRATIONS)
}

#[doc(hidden)]
/// [`migrate_with_backup`] over another migration list (tests).
pub fn migrate_list_with_backup(
    db: &Path,
    backups: &Path,
    migrations: &[(&str, &str)],
) -> Result<MigrationOutcome, MigrateError> {
    migrate_list_copying(db, backups, migrations, vacuum_into)
}

/// [`migrate_list_with_backup`] with the copy as a parameter, so tests can
/// fill the disk.
fn migrate_list_copying(
    db: &Path,
    backups: &Path,
    migrations: &[(&str, &str)],
    copy: impl Fn(&Connection, &Path) -> Result<(), BackupError>,
) -> Result<MigrationOutcome, MigrateError> {
    let target = migrations.len() as u32;
    let Some(from) = read_version(db).map_err(MigrateError::Unreadable)? else {
        return Ok(MigrationOutcome::UpToDate);
    };
    if from > target {
        return Err(MigrateError::Newer {
            found: from,
            known: target,
        });
    }
    // A fresh file (version 0) has nothing worth keeping.
    if from == target || from == 0 {
        return Ok(MigrationOutcome::UpToDate);
    }
    let mut conn = Connection::open(db).map_err(|e| MigrateError::Unreadable(e.into()))?;
    let backup = backups.join(backup_name(db, from));
    write_backup(&conn, backups, &backup, copy)?;

    match migrate_list(&mut conn, migrations, target) {
        Ok(()) => {
            // The database is migrated; a leftover old backup is no reason
            // to fail.
            let _ = prune(db, backups);
            Ok(MigrationOutcome::Migrated {
                from,
                to: target,
                backup,
            })
        }
        Err(error) => {
            drop(conn);
            match restore(db, &backup) {
                Ok(()) => {
                    drop_earlier_attempts(db, backups, from, &backup);
                    Err(MigrateError::Restored { error, backup })
                }
                Err(restore) => Err(MigrateError::NotRestored {
                    error,
                    restore,
                    backup,
                }),
            }
        }
    }
}

/// The schema version, or `None` without a database. Opens read-only, so a
/// database that gets refused isn't even checkpointed. The exception is one
/// whose last writer was cut off mid-transaction in rollback-journal mode
/// (as a restored backup is until the store opens it): SQLite can't read it
/// before rolling that back, which takes a writable connection.
fn read_version(db: &Path) -> Result<Option<u32>, StoreError> {
    if !db.exists() {
        return Ok(None);
    }
    let read = |access: OpenFlags| {
        let conn = Connection::open_with_flags(db, access | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        schema_version(&conn)
    };
    match read(OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Err(StoreError::Sqlite(e)) if e.sqlite_error_code() == Some(ErrorCode::ReadOnly) => {
            read(OpenFlags::SQLITE_OPEN_READ_WRITE)
        }
        version => version,
    }
    .map(Some)
}

#[derive(Debug)]
enum BackupError {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
}

impl From<BackupError> for MigrateError {
    fn from(error: BackupError) -> Self {
        let no_space = match &error {
            BackupError::Sqlite(e) => e.sqlite_error_code() == Some(ErrorCode::DiskFull),
            BackupError::Io(e) => e.kind() == std::io::ErrorKind::StorageFull,
        };
        let error = match error {
            BackupError::Sqlite(e) => e.into(),
            BackupError::Io(e) => StoreError::Invalid(e.to_string()),
        };
        MigrateError::Backup { error, no_space }
    }
}

/// Writes the copy under another name first, so a copy that stopped half
/// way (full disk, crash) is never taken for a backup.
fn write_backup(
    conn: &Connection,
    backups: &Path,
    backup: &Path,
    copy: impl Fn(&Connection, &Path) -> Result<(), BackupError>,
) -> Result<(), BackupError> {
    fs::create_dir_all(backups).map_err(BackupError::Io)?;
    let partial = backups.join("partial");
    // SQLite's journal of a copy that stopped goes too: it must never be
    // applied to the next copy.
    let journal = sidecar(&partial, "-journal");
    for leftover in [&partial, &journal] {
        remove_if_there(leftover).map_err(BackupError::Io)?;
    }
    let written = copy(conn, &partial).and_then(|()| {
        File::open(&partial)
            .and_then(|file| file.sync_all())
            .and_then(|()| fs::rename(&partial, backup))
            .map_err(BackupError::Io)
    });
    if written.is_err() {
        let _ = fs::remove_file(&partial);
        let _ = fs::remove_file(&journal);
    }
    written
}

fn vacuum_into(conn: &Connection, to: &Path) -> Result<(), BackupError> {
    let to = to
        .to_str()
        .ok_or_else(|| BackupError::Io(std::io::Error::other("the backup path is not UTF-8")))?;
    conn.execute("VACUUM INTO ?1", [to])
        .map(|_| ())
        .map_err(BackupError::Sqlite)
}

/// Replaces `db` with `backup`. The WAL, shared-memory and journal files of
/// the failed run go too, or SQLite would replay them over the restored file;
/// not before the copy is complete, because they can hold data that isn't
/// in `db` yet.
fn restore(db: &Path, backup: &Path) -> std::io::Result<()> {
    let staged = sidecar(db, ".restoring");
    remove_if_there(&staged)?;
    let copied = fs::copy(backup, &staged)
        .and_then(|_| File::open(&staged))
        .and_then(|file| file.sync_all());
    if let Err(error) = copied {
        let _ = fs::remove_file(&staged);
        return Err(error);
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        remove_if_there(&sidecar(db, suffix))?;
    }
    fs::rename(&staged, db)
}

fn remove_if_there(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// After a restore the database equals `backup`, so backups that earlier
/// failed attempts took of the same version add nothing. Without this,
/// trying again at every launch would fill the disk.
fn drop_earlier_attempts(db: &Path, backups: &Path, version: u32, backup: &Path) {
    let prefix = format!("{}.v{version}.", stem(db));
    for old in list_backups(db, backups).unwrap_or_default() {
        let same_version = old
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(&prefix));
        if same_version && old != backup {
            let _ = fs::remove_file(old);
        }
    }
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const V1: (&str, &str) = ("0001", "CREATE TABLE notes (text TEXT NOT NULL);");
    const V2: (&str, &str) = ("0002", "ALTER TABLE notes ADD COLUMN pinned INTEGER;");

    #[test]
    fn a_full_disk_stops_the_migration_and_leaves_no_partial_backup() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("a.db");
        let backups = dir.path().join("backups");
        let mut conn = Connection::open(&db).unwrap();
        migrate_list(&mut conn, &[V1], 1).unwrap();
        drop(conn);

        let fills_up = |_: &Connection, to: &Path| {
            fs::write(to, "half a copy").unwrap();
            fs::write(sidecar(to, "-journal"), "its journal").unwrap();
            Err(BackupError::Sqlite(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
                None,
            )))
        };
        let error = migrate_list_copying(&db, &backups, &[V1, V2], fills_up).unwrap_err();
        assert!(
            matches!(error, MigrateError::Backup { no_space: true, .. }),
            "{error}"
        );
        assert_eq!(read_version(&db).unwrap(), Some(1));
        assert_eq!(fs::read_dir(&backups).unwrap().count(), 0);

        // With space again, it goes through.
        migrate_list_with_backup(&db, &backups, &[V1, V2]).unwrap();
        assert_eq!(read_version(&db).unwrap(), Some(2));
    }

    #[test]
    fn a_restore_that_fails_keeps_the_database_and_its_wal() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("a.db");
        fs::write(&db, "database").unwrap();
        fs::write(sidecar(&db, "-wal"), "wal").unwrap();
        restore(&db, &dir.path().join("missing.bak")).unwrap_err();
        assert_eq!(fs::read(&db).unwrap(), b"database");
        assert_eq!(fs::read(sidecar(&db, "-wal")).unwrap(), b"wal");
        assert!(!sidecar(&db, ".restoring").exists());
    }

    /// Runs `change` on `db` with one more connection open, and returns a
    /// copy of the files as a crash would leave them, next to a backup from
    /// before the change.
    fn crash_during(
        journal_mode: &str,
        suffix: &str,
        change: impl Fn(&Connection),
    ) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let open = dir.path().join("open.db");
        let mut conn = Connection::open(&open).unwrap();
        conn.pragma_update(None, "journal_mode", journal_mode)
            .unwrap();
        conn.pragma_update(None, "cache_size", 5).unwrap();
        migrate_list(&mut conn, &[V1], 1).unwrap();
        // The deleted rows leave a hole, so the backup has the remaining
        // rows on other pages than the database.
        conn.execute_batch(
            "WITH RECURSIVE n(i) AS
               (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
               INSERT INTO notes SELECT hex(randomblob(500)) FROM n;
             DELETE FROM notes WHERE rowid <= 100;",
        )
        .unwrap();
        let backup = dir.path().join("a.bak");
        vacuum_into(&conn, &backup).unwrap();

        change(&conn);
        let db = dir.path().join("a.db");
        fs::copy(&open, &db).unwrap();
        fs::copy(sidecar(&open, suffix), sidecar(&db, suffix)).unwrap();
        (dir, db, backup)
    }

    fn assert_restored(db: &Path, backup: &Path) {
        restore(db, backup).unwrap();
        let read = |path: &Path| {
            let conn = Connection::open(path).unwrap();
            let check: String = conn
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .unwrap();
            assert_eq!(check, "ok");
            let texts: Vec<String> = conn
                .prepare("SELECT text FROM notes ORDER BY rowid")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            (schema_version(&conn).unwrap(), texts)
        };
        assert!(read(db) == read(backup), "not the backup's content");
    }

    #[test]
    fn a_restore_is_not_undone_by_the_failed_runs_wal() {
        let (_dir, db, backup) = crash_during("WAL", "-wal", |conn| {
            conn.execute_batch("DELETE FROM notes; PRAGMA user_version = 2;")
                .unwrap();
        });
        assert_restored(&db, &backup);
    }

    #[test]
    fn a_restore_is_not_undone_by_the_failed_runs_journal() {
        let (_dir, db, backup) = crash_during("DELETE", "-journal", |conn| {
            conn.execute_batch(
                "BEGIN; UPDATE notes SET text = lower(text) WHERE rowid BETWEEN 200 AND 300;",
            )
            .unwrap();
        });
        assert_restored(&db, &backup);
    }
}
