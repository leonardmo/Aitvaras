//! Migrations, newer databases, and a crash in the middle of writing.

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use aitvaras_model::{ChatId, IdSource, InvocationId, ProjectId};
use aitvaras_store::activity;
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::drafts::{self, Draft, Place};
use aitvaras_store::{SCHEMA_VERSION, StoreError, WriteCtx, migrate_to};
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
fn the_retention_migration_indexes_existing_activity_for_windows_and_search() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut conn = rusqlite::Connection::open(dir.path().join("aitvaras.db")).unwrap();
        migrate_to(&mut conn, 4).unwrap();
        let ids = aitvaras_testkit::SequentialIds::with_prefix(5);
        let id = aitvaras_model::ActivityId::new(ids.as_ref());
        let entry = entry(InvocationId::new(ids.as_ref()), "legacy example");
        conn.execute(
            "INSERT INTO activity (
                id, invocation, tool, risk, summary, outcome, provenance, created_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
            rusqlite::params![
                id.as_bytes().as_slice(),
                entry.invocation.as_bytes().as_slice(),
                entry.tool,
                entry.risk.as_str(),
                entry.summary,
                serde_json::to_string(&entry.outcome).unwrap(),
                serde_json::to_string(&entry.provenance).unwrap(),
            ],
        )
        .unwrap();
    }

    let peer = open(dir.path(), 1);
    peer.store
        .read(|conn| {
            assert_eq!(
                activity::position_range(conn, 1, 1)?[0].summary,
                "legacy example"
            );
            assert_eq!(activity::search(conn, "legacy", 2)?.total, 1);
            Ok(())
        })
        .unwrap();
    let device = peer.store.device_hex();
    assert_eq!(
        peer.store
            .write_blocking(move |ctx| activity::clear_older_than(
                ctx,
                1,
                InvocationId::new(ctx.ids()),
                by(device)
            ))
            .unwrap(),
        1
    );
    peer.store
        .read(|conn| {
            assert_eq!(activity::position_range(conn, 1, 1)?[0].seq, 2);
            assert_eq!(activity::search(conn, "legacy example", 2)?.total, 0);
            Ok(())
        })
        .unwrap();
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
const CRASH_CHAT: ChatId = ChatId(uuid::Uuid::from_u128(1 << 100));

/// What a turn and the message fields write: rows, one of them growing, the
/// chat's draft, and a new chat's draft with what was picked for it, all of
/// the same round.
fn write_chat(ctx: &mut WriteCtx<'_>, chat: ChatId, round: u64) -> Result<(), StoreError> {
    let rows = [
        (2 * round - 1, format!("\"question {round}\"")),
        (2 * round, format!("\"answer {round}\"")),
    ];
    chats::write_rows(ctx, chat, &rows)?;
    for draft in crash_drafts(round) {
        drafts::save(ctx, &draft)?;
    }
    Ok(())
}

fn crash_drafts(round: u64) -> [Draft; 2] {
    let draft = |place, pick| Draft {
        place,
        text: format!("draft {round}"),
        attachments: Vec::new(),
        pick,
    };
    [
        draft(Place::Chat(CRASH_CHAT), None),
        draft(
            Place::NewChat(ProjectId::GENERAL),
            Some(format!("{{\"model\":\"m{round}\"}}")),
        ),
    ]
}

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
    let chat = CRASH_CHAT;
    store
        .write_blocking(move |ctx| {
            let new = NewChat::by_user(chat, ProjectId::GENERAL, "claude", "Crash");
            chats::create(ctx, &new).map(drop)
        })
        .unwrap();
    let mut round = 0;
    loop {
        let invocations: Vec<InvocationId> = (0..BATCH)
            .map(|_| InvocationId::new(ids.as_ref()))
            .collect();
        round += 1;
        store
            .write_blocking(move |ctx| {
                write_chat(ctx, chat, round)?;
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

    // The chat and both drafts are whole, and of the same moment.
    let rounds = count / BATCH;
    let (record, rows, drafts) = peer
        .store
        .read(|c| {
            Ok((
                chats::get(c, CRASH_CHAT)?.unwrap(),
                chats::range(c, CRASH_CHAT, 1, 2 * rounds + 2)?,
                drafts::list(c)?,
            ))
        })
        .unwrap();
    assert_eq!(record.rows, 2 * rounds);
    assert_eq!(rows.len() as u64, 2 * rounds);
    assert_eq!(rows.last().unwrap().json, format!("\"answer {rounds}\""));
    // Field by field: a draft's `Debug` leaves out its text and pick.
    let fields = |drafts: &[Draft]| {
        let fields = |d: &Draft| (d.place, d.text.clone(), d.pick.clone());
        drafts.iter().map(fields).collect::<Vec<_>>()
    };
    assert_eq!(fields(&drafts), fields(&crash_drafts(rounds)));

    // The store keeps working, and numbering continues without a gap.
    let invocation = InvocationId::new(peer.ids.as_ref() as &dyn IdSource);
    let appended = peer
        .store
        .write_blocking(move |ctx| activity::append(ctx, entry(invocation, "after")))
        .unwrap();
    assert_eq!(appended.seq, count + 1);
}

/// An entry that `device` made itself.
fn by(device: String) -> aitvaras_model::Provenance {
    aitvaras_model::Provenance {
        device: Some(device),
        ..Default::default()
    }
}
