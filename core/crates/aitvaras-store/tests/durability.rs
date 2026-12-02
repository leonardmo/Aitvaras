//! Migrations, newer databases, and a crash in the middle of writing.

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use aitvaras_model::{IdSource, InvocationId};
use aitvaras_store::activity;
use aitvaras_store::{SCHEMA_VERSION, StoreError, migrate_to};
use common::{entry, open, open_with};

#[test]
fn every_earlier_schema_upgrades_to_the_current_one() {
    for start in 0..=SCHEMA_VERSION {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut conn = rusqlite::Connection::open(dir.path().join("aitvaras.db")).unwrap();
            migrate_to(&mut conn, start).unwrap();
        }
        let peer = open(dir.path(), 1);
        let version: u32 = peer
            .store
            .read(|c| Ok(c.pragma_query_value(None, "user_version", |r| r.get(0))?))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION, "from v{start}");
        peer.store
            .write_blocking(|ctx| ctx.create_project("ok"))
            .unwrap();
    }
}

#[test]
fn a_database_from_a_newer_app_is_refused_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("aitvaras.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
    }
    let result = aitvaras_store::Store::open(aitvaras_store::StoreConfig {
        path: path.clone(),
        clock: aitvaras_testkit::ManualClock::new(),
        ids: aitvaras_testkit::SequentialIds::new(),
        readers: 1,
    });
    assert!(matches!(result, Err(StoreError::NewerSchema { .. })));
    let conn = rusqlite::Connection::open(&path).unwrap();
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION + 1);
}

const CHILD_ENV: &str = "AITVARAS_STORE_CRASH_CHILD";
const BATCH: u64 = 100;

/// Runs as the child process of `a_crash_mid_write_loses_only_whole_writes`:
/// writes batches of entries, each batch in one write, until killed.
#[test]
fn crash_child() {
    let Ok(dir) = std::env::var(CHILD_ENV) else {
        return; // Only meaningful as the child.
    };
    let ids = aitvaras_testkit::SequentialIds::with_prefix(7);
    let store = open_with(
        std::path::Path::new(&dir),
        aitvaras_testkit::ManualClock::new(),
        ids.clone(),
    );
    loop {
        let invocations: Vec<InvocationId> = (0..BATCH)
            .map(|_| InvocationId::new(ids.as_ref()))
            .collect();
        store
            .write_blocking(move |ctx| {
                for invocation in invocations {
                    activity::append(ctx, entry(invocation, "crash test"))?;
                }
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn a_crash_mid_write_loses_only_whole_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_child", "--nocapture"])
        .env(CHILD_ENV, dir.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    // Wait until it has committed a few batches, then kill it mid-stream.
    let path = dir.path().join("aitvaras.db");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let count = rusqlite::Connection::open(&path)
            .and_then(|c| c.query_row("SELECT count(*) FROM activity", [], |r| r.get::<_, i64>(0)))
            .unwrap_or(0);
        if count >= (5 * BATCH) as i64 {
            break;
        }
        assert!(Instant::now() < deadline, "the child never wrote");
        std::thread::sleep(Duration::from_millis(5));
    }
    child.kill().unwrap();
    child.wait().unwrap();

    let peer = open(dir.path(), 1);
    let (count, fts, integrity) = peer
        .store
        .read(|c| {
            let fts: i64 = c.query_row("SELECT count(*) FROM activity_fts", [], |r| r.get(0))?;
            let integrity: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
            Ok((activity::count(c)?, fts, integrity))
        })
        .unwrap();
    assert_eq!(integrity, "ok");
    assert_eq!(count % BATCH, 0, "a write was half committed: {count}");
    assert_eq!(fts as u64, count, "search index out of step");

    // The store keeps working, and numbering continues without a gap.
    let invocation = InvocationId::new(peer.ids.as_ref() as &dyn IdSource);
    let appended = peer
        .store
        .write_blocking(move |ctx| activity::append(ctx, entry(invocation, "after")))
        .unwrap();
    assert_eq!(appended.seq, count + 1);
}
