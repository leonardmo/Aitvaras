//! Getting an app's database ready before the core opens it: only one copy
//! of the app at a time, and a backup before every migration.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

use aitvaras_store::StoreError;
use aitvaras_store::backup::{self, MigrateError};

use crate::error::CoreError;

/// Why the app can't open its data. Each carries a message for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
pub enum OpenError {
    /// Another copy of the app has this database open.
    #[error("{message}")]
    AlreadyRunning { message: String },
    /// The data is from a newer version. It was left untouched.
    #[error("{message}")]
    NewerData { message: String },
    /// No backup could be written, so nothing was updated.
    #[error("{message}")]
    NoBackup { message: String },
    /// Updating the data failed. `backups` is the folder with the copy from
    /// before the update.
    #[error("{message}")]
    UpdateFailed { message: String, backups: String },
    /// Anything else.
    #[error("{message}")]
    Failed { message: String },
}

impl From<CoreError> for OpenError {
    fn from(error: CoreError) -> Self {
        OpenError::Failed {
            message: error.to_string(),
        }
    }
}

/// An app's database, migrated and locked. Other copies of the app are
/// refused until it's dropped.
#[derive(Debug)]
pub struct AppDatabase {
    lock: File,
}

impl AppDatabase {
    /// Locks and migrates the database at `db`; backups go to `backups/`
    /// next to it. Blocks, so never call it on an app's main thread.
    pub fn prepare(db: &Path) -> Result<Self, OpenError> {
        // First: a second copy must not migrate or restore under a
        // running one.
        let lock = lock(db)?;
        let backups = db.with_file_name("backups");
        backup::migrate_with_backup(db, &backups).map_err(|error| describe(error, &backups))?;
        Ok(AppDatabase { lock })
    }

    /// Whether [`AppDatabase::prepare`] has migrations to run, which can
    /// take a while. Reads only.
    pub fn needs_update(db: &Path) -> bool {
        backup::needs_migration(db)
    }
}

impl Drop for AppDatabase {
    /// Unlocks instead of only closing the file. The lock belongs to the open
    /// file, and a program that starts at this moment holds a copy of it until
    /// its own code runs: closing ours alone would leave the database locked
    /// for that long (#533).
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

fn lock(db: &Path) -> Result<File, OpenError> {
    let mut path = db.as_os_str().to_owned();
    path.push(".lock");
    let failed = |error: std::io::Error| OpenError::Failed {
        message: format!("Aitvaras can't use its data folder: {error}"),
    };
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(PathBuf::from(path))
        .map_err(failed)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(OpenError::AlreadyRunning {
            message: "Another copy of Aitvaras is using the same data. Quit it first, \
                      then open Aitvaras again."
                .into(),
        }),
        Err(TryLockError::Error(error)) => Err(failed(error)),
    }
}

/// The error without the SQL that SQLite's errors quote: a whole migration
/// would fill the screen.
fn brief(error: &StoreError) -> String {
    match error {
        StoreError::Sqlite(rusqlite::Error::SqlInputError { msg, .. }) => msg.clone(),
        error => error.to_string(),
    }
}

/// What to say of the data: `whole`, unless backups of `earlier` tries that
/// couldn't restore it may have more than `backup`, the newest.
fn of_the_data(whole: &str, earlier: &[PathBuf], backup: &Path) -> String {
    if earlier.is_empty() {
        return whole.to_owned();
    }
    let names: Vec<_> = earlier
        .iter()
        .map(PathBuf::as_path)
        .chain([backup])
        .map(|backup| backup.file_name().unwrap_or_default().to_string_lossy())
        .collect();
    format!(
        "An earlier try couldn't restore it. If changes are missing, they may be in an older \
         backup; keep a copy of all of them: {}.",
        names.join(", ")
    )
}

fn describe(error: MigrateError, backups: &Path) -> OpenError {
    let update_failed = |message: String| OpenError::UpdateFailed {
        message,
        backups: backups.display().to_string(),
    };
    match error {
        MigrateError::Newer { .. } => OpenError::NewerData {
            message: "Your data was last used by a newer version of Aitvaras. Install that \
                      version or a later one to open it. Nothing was changed."
                .into(),
        },
        MigrateError::Unreadable(error) => OpenError::Failed {
            message: format!(
                "Aitvaras can't read its data. Nothing was changed.\n\n{}",
                brief(&error)
            ),
        },
        MigrateError::Backup { no_space: true, .. } => OpenError::NoBackup {
            message: "There isn't enough free space to back up your data before updating it. \
                      Free up some space, then try again. Nothing was changed."
                .into(),
        },
        MigrateError::Backup { error, .. } => OpenError::NoBackup {
            message: format!(
                "Your data couldn't be backed up, so it wasn't updated. Nothing was \
                 changed.\n\n{}",
                brief(&error)
            ),
        },
        MigrateError::Restored {
            error,
            earlier,
            backup,
        } => update_failed(format!(
            "Your data couldn't be updated for this version, so it was restored from the \
             backup. {}\n\n{}",
            of_the_data("Nothing was lost.", &earlier, &backup),
            brief(&error)
        )),
        MigrateError::NotRestored {
            error,
            restore,
            earlier,
            backup,
        } => update_failed(format!(
            "Your data couldn't be updated for this version, and restoring it failed too. \
             {}\n\n{}\n{restore}",
            of_the_data(
                "The backup from before the update is safe; keep a copy of it.",
                &earlier,
                &backup
            ),
            brief(&error)
        )),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use rusqlite::Connection;

    fn database(dir: &Path, schema: u32) -> PathBuf {
        let db = dir.join("core.sqlite");
        let mut conn = Connection::open(&db).unwrap();
        aitvaras_store::migrate_to(&mut conn, schema).unwrap();
        db
    }

    fn version(db: &Path) -> u32 {
        Connection::open(db)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap()
    }

    /// "Nothing was lost" only when that is so (#591).
    #[test]
    fn an_older_backup_is_named_when_changes_may_be_missing() {
        let said = |earlier: &[&str]| {
            let error = MigrateError::Restored {
                error: StoreError::Invalid("broken".into()),
                backup: "new.bak".into(),
                earlier: earlier.iter().map(PathBuf::from).collect(),
            };
            describe(error, Path::new("backups")).to_string()
        };
        assert!(said(&[]).contains("Nothing was lost."));
        let missing = said(&["backups/a.bak", "backups/b.bak"]);
        assert!(
            missing.contains("a.bak, b.bak, new.bak.") && !missing.contains("Nothing was lost"),
            "{missing}"
        );
    }

    #[test]
    fn a_second_copy_is_refused_before_it_touches_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let first = AppDatabase::prepare(&dir.path().join("core.sqlite")).unwrap();
        // It would migrate if it got past the lock.
        let db = database(dir.path(), 1);
        assert!(matches!(
            AppDatabase::prepare(&db),
            Err(OpenError::AlreadyRunning { .. })
        ));
        assert_eq!(version(&db), 1);
        drop(first);
        AppDatabase::prepare(&db).unwrap();
        assert_eq!(version(&db), aitvaras_store::SCHEMA_VERSION);
    }

    /// A program started while the app closes has a copy of the lock's open
    /// file until it runs its own code (#533). Here one keeps it for good.
    #[cfg(unix)]
    #[test]
    fn a_program_that_inherited_the_lock_does_not_keep_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("core.sqlite");
        let first = AppDatabase::prepare(&db).unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .stdin(first.lock.try_clone().unwrap())
            .spawn()
            .unwrap();
        let while_open = AppDatabase::prepare(&db);
        drop(first);
        let after = AppDatabase::prepare(&db);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(matches!(while_open, Err(OpenError::AlreadyRunning { .. })));
        after.unwrap();
    }

    #[test]
    fn a_failed_update_says_where_the_backup_is() {
        let dir = tempfile::tempdir().unwrap();
        let db = database(dir.path(), 1);
        // The next migration creates tables; one that's in the way fails it.
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE chats (mine TEXT); INSERT INTO chats VALUES ('keep me');")
            .unwrap();
        drop(conn);
        let error = AppDatabase::prepare(&db).unwrap_err();
        let OpenError::UpdateFailed { message, backups } = error else {
            panic!("{error:?}");
        };
        assert!(message.contains("restored from the backup"), "{message}");
        assert!(message.ends_with("table chats already exists"), "{message}");
        assert_eq!(std::fs::read_dir(backups).unwrap().count(), 1);
        assert_eq!(version(&db), 1);
        let kept: String = Connection::open(&db)
            .unwrap()
            .query_row("SELECT mine FROM chats", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "keep me");
    }

    #[test]
    fn no_backup_means_no_update() {
        let dir = tempfile::tempdir().unwrap();
        let db = database(dir.path(), 1);
        std::fs::write(dir.path().join("backups"), "a file in the way").unwrap();
        assert!(AppDatabase::needs_update(&db));
        assert!(matches!(
            AppDatabase::prepare(&db),
            Err(OpenError::NoBackup { .. })
        ));
        assert_eq!(version(&db), 1);
    }

    #[test]
    fn newer_data_is_refused_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let db = database(dir.path(), 1);
        Connection::open(&db)
            .unwrap()
            .pragma_update(None, "user_version", 999)
            .unwrap();
        assert!(!AppDatabase::needs_update(&db));
        let before = std::fs::read(&db).unwrap();
        assert!(matches!(
            AppDatabase::prepare(&db),
            Err(OpenError::NewerData { .. })
        ));
        assert!(std::fs::read(&db).unwrap() == before);
    }
}
