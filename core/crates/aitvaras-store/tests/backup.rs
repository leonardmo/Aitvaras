//! Backups before migrations: a copy before each migration run, the newest
//! three kept, and a failed migration restores the copy.

use aitvaras_store::MIGRATIONS;
use aitvaras_store::backup::{
    KEEP_BACKUPS, MigrateError, MigrationOutcome, list_backups, migrate_list_with_backup,
    migrate_with_backup, needs_migration,
};
use rusqlite::Connection;

const V1: (&str, &str) = ("0001", "CREATE TABLE notes (text TEXT NOT NULL);");
const V2: (&str, &str) = (
    "0002",
    "ALTER TABLE notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;",
);
const V3_BROKEN: (&str, &str) = ("0003", "ALTER TABLE missing_table ADD COLUMN x INTEGER;");

fn db_at(dir: &std::path::Path, migrations: &[(&str, &str)]) -> std::path::PathBuf {
    let db = dir.join("aitvaras.db");
    let mut conn = Connection::open(&db).expect("open");
    conn.pragma_update(None, "journal_mode", "WAL")
        .expect("wal");
    for (i, (_, sql)) in migrations.iter().enumerate() {
        let tx = conn.transaction().expect("tx");
        tx.execute_batch(sql).expect("migration");
        tx.pragma_update(None, "user_version", i as u32 + 1)
            .expect("version");
        tx.commit().expect("commit");
    }
    conn.execute("INSERT INTO notes (text) VALUES ('keep me')", [])
        .expect("insert");
    db
}

fn version(db: &std::path::Path) -> u32 {
    Connection::open(db)
        .expect("open")
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("version")
}

#[test]
fn a_new_or_current_database_is_not_backed_up() {
    let dir = tempfile::tempdir().expect("dir");
    let backups = dir.path().join("backups");
    let missing = dir.path().join("none.db");
    assert_eq!(
        migrate_with_backup(&missing, &backups).expect("ok"),
        MigrationOutcome::UpToDate
    );
    let db = db_at(dir.path(), &[V1]);
    assert_eq!(
        migrate_list_with_backup(&db, &backups, &[V1]).expect("ok"),
        MigrationOutcome::UpToDate
    );
    assert!(list_backups(&db, &backups).expect("list").is_empty());
}

#[test]
fn migrating_backs_up_first_and_keeps_the_newest_three() {
    let dir = tempfile::tempdir().expect("dir");
    let backups = dir.path().join("backups");
    let db = db_at(dir.path(), &[V1]);
    let outcome = migrate_list_with_backup(&db, &backups, &[V1, V2]).expect("migrate");
    let MigrationOutcome::Migrated { from, to, backup } = outcome else {
        panic!("not migrated: {outcome:?}");
    };
    assert_eq!((from, to), (1, 2));
    assert_eq!(version(&db), 2);
    // The copy is the database as it was: version 1, with its data.
    assert_eq!(version(&backup), 1);
    let text: String = Connection::open(&backup)
        .expect("open")
        .query_row("SELECT text FROM notes", [], |r| r.get(0))
        .expect("row");
    assert_eq!(text, "keep me");

    // More runs: only the newest three stay.
    for _ in 0..4 {
        let conn = Connection::open(&db).expect("open");
        conn.pragma_update(None, "user_version", 1)
            .expect("downgrade marker");
        drop(conn);
        // Re-running V2 on a table that has the column fails; use a no-op.
        migrate_list_with_backup(&db, &backups, &[V1, ("0002", "SELECT 1;")]).expect("migrate");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let kept = list_backups(&db, &backups).expect("list");
    assert_eq!(kept.len(), KEEP_BACKUPS);
}

#[test]
fn a_failed_migration_restores_the_backup() {
    let dir = tempfile::tempdir().expect("dir");
    let backups = dir.path().join("backups");
    let db = db_at(dir.path(), &[V1]);
    let error = migrate_list_with_backup(&db, &backups, &[V1, V2, V3_BROKEN])
        .expect_err("broken migration");
    assert!(matches!(error, MigrateError::Restored { .. }), "{error}");
    // V2 had committed before V3 failed; the restore undoes it too.
    assert_eq!(version(&db), 1);
    let conn = Connection::open(&db).expect("open");
    let columns: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('notes') WHERE name = 'pinned'",
            [],
            |r| r.get(0),
        )
        .expect("columns");
    assert_eq!(columns, 0);
    let text: String = conn
        .query_row("SELECT text FROM notes", [], |r| r.get(0))
        .expect("data survived");
    assert_eq!(text, "keep me");
    assert_eq!(list_backups(&db, &backups).expect("list").len(), 1);
    drop(conn);

    // Every launch tries again; that neither piles up copies nor pushes
    // out the backup of an older version.
    let older = backups.join("aitvaras.db.v0.0000000000000001.bak");
    std::fs::write(&older, "older").expect("write");
    for _ in 0..4 {
        std::thread::sleep(std::time::Duration::from_millis(2));
        migrate_list_with_backup(&db, &backups, &[V1, V2, V3_BROKEN]).expect_err("still broken");
    }
    let kept = list_backups(&db, &backups).expect("list");
    assert_eq!(kept.len(), 2);
    assert!(kept.contains(&older));
}

#[test]
fn a_database_from_a_newer_app_is_refused_untouched() {
    let dir = tempfile::tempdir().expect("dir");
    let backups = dir.path().join("backups");
    let db = db_at(dir.path(), &[V1, V2]);
    // The newer app crashed: part of its data is only in the WAL.
    let newer = Connection::open(&db).expect("open");
    newer
        .execute("INSERT INTO notes (text) VALUES ('in the wal')", [])
        .expect("insert");
    // Only the files, with no connection left: a last connection that could
    // write would move the WAL into the database when it closes.
    let crashed = crashed_copy(&db, &["", "-wal"]);
    drop(newer);
    let db = crashed.path().join("aitvaras.db");
    let wal = crashed.path().join("aitvaras.db-wal");
    let before = (
        std::fs::read(&db).expect("db"),
        std::fs::read(&wal).expect("wal"),
    );
    let error = migrate_list_with_backup(&db, &backups, &[V1]).expect_err("newer");
    let after = (
        std::fs::read(&db).expect("db"),
        std::fs::read(&wal).expect("wal"),
    );
    assert!(before == after, "not a byte changed");
    assert!(matches!(error, MigrateError::Newer { found: 2, known: 1 }));
    assert_eq!(version(&db), 2);
    assert!(list_backups(&db, &backups).expect("list").is_empty());
}

#[test]
fn the_real_migrations_back_up_an_older_store() {
    let dir = tempfile::tempdir().expect("dir");
    let backups = dir.path().join("backups");
    let db = dir.path().join("aitvaras.db");
    let mut conn = Connection::open(&db).expect("open");
    aitvaras_store::migrate_to(&mut conn, 1).expect("v1");
    drop(conn);
    assert!(needs_migration(&db));
    let outcome = migrate_with_backup(&db, &backups).expect("migrate");
    assert!(!needs_migration(&db));
    assert!(matches!(
        outcome,
        MigrationOutcome::Migrated { from: 1, .. }
    ));
    assert_eq!(version(&db), MIGRATIONS.len() as u32);
}

/// The files a crash leaves behind: copied while the database is open, so
/// nothing gets tidied up.
fn crashed_copy(db: &std::path::Path, suffixes: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    for suffix in suffixes {
        let name = format!("aitvaras.db{suffix}");
        std::fs::copy(db.with_file_name(&name), dir.path().join(&name)).expect("copy");
    }
    dir
}

/// A restored database is in rollback-journal mode, so an interrupted
/// second attempt leaves a hot journal, which a read-only connection can't
/// roll back.
#[test]
fn an_interrupted_attempt_after_a_restore_does_not_lock_the_user_out() {
    let dir = tempfile::tempdir().expect("dir");
    let db = db_at(dir.path(), &[V1]);
    migrate_list_with_backup(&db, &dir.path().join("backups"), &[V1, V3_BROKEN])
        .expect_err("broken migration");

    // The second attempt, cut off with part of its transaction on disk.
    let mut conn = Connection::open(&db).expect("open");
    conn.pragma_update(None, "cache_size", 5).expect("cache");
    let tx = conn.transaction().expect("tx");
    tx.execute("UPDATE notes SET text = 'half migrated'", [])
        .expect("update");
    for _ in 0..2000 {
        tx.execute("INSERT INTO notes (text) VALUES (hex(zeroblob(500)))", [])
            .expect("insert");
    }
    let crashed = crashed_copy(&db, &["", "-journal"]);
    drop(tx);

    let db = crashed.path().join("aitvaras.db");
    let outcome = migrate_list_with_backup(&db, &crashed.path().join("backups"), &[V1, V2])
        .expect("the fixed migration goes through");
    assert!(matches!(
        outcome,
        MigrationOutcome::Migrated { from: 1, .. }
    ));
    let texts: Vec<String> = Connection::open(&db)
        .expect("open")
        .prepare("SELECT text FROM notes")
        .expect("query")
        .query_map([], |r| r.get(0))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(texts, ["keep me"]);
}
