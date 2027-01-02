//! The store: writer, reads, approvals, the activity log and search.

mod common;

use aitvaras_model::{
    ApprovalCard, ApprovalScope, CardId, CardState, CommandWarning, DefinitionHash, Grant,
    IdSource, InvocationId, ProjectId, Provenance, Risk,
};
use aitvaras_store::activity::{self, search_terms};
use aitvaras_store::approvals::{self, Decide};
use aitvaras_store::ops::{self, has_grant, list_projects};
use aitvaras_store::{Change, StoreError, replication};
use common::{entry, open};

fn card(ids: &dyn IdSource, summary: &str) -> ApprovalCard {
    ApprovalCard {
        id: CardId::new(ids),
        invocation: InvocationId::new(ids),
        project: None,
        tool: "files.write".into(),
        tool_title: "Write a file".into(),
        definition_hash: DefinitionHash("abc".into()),
        risk: Risk::Confirmable,
        summary: summary.into(),
        detail: "{}".into(),
        warnings: vec![CommandWarning::DeletesFiles],
        blocked: None,
        once_only: false,
        provenance: Provenance::default(),
        created_ms: 1,
        state: CardState::Pending,
    }
}

#[test]
fn reopening_keeps_device_projects_and_a_monotonic_clock() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let device = peer.store.device();
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Website"))
        .unwrap();
    let before = peer.store.read(ops::all_ops).unwrap();
    let newest = before.iter().map(|op| op.ts).max().unwrap();
    drop(peer);

    // The physical clock jumped backwards while the app was closed.
    let peer = open(dir.path(), 2);
    peer.clock.set_ms(1_000);
    assert_eq!(peer.store.device(), device);
    assert_eq!(
        peer.store.read(list_projects).unwrap(),
        vec![project.clone()]
    );
    peer.store
        .write_blocking(move |ctx| ctx.rename_project(project.id, "Site"))
        .unwrap();
    let after = peer.store.read(ops::all_ops).unwrap();
    assert!(after.iter().map(|op| op.ts).max().unwrap() > newest);
    assert_eq!(peer.store.read(list_projects).unwrap()[0].name, "Site");
}

#[test]
fn projects_sort_by_name_and_deleted_ones_disappear() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let (b, _a, c) = peer
        .store
        .write_blocking(|ctx| {
            Ok((
                ctx.create_project("beta")?,
                ctx.create_project("Alpha")?,
                ctx.create_project("gamma")?,
            ))
        })
        .unwrap();
    let names = |store: &aitvaras_store::Store| {
        store
            .read(list_projects)
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&peer.store), ["Alpha", "beta", "gamma"]);
    peer.store
        .write_blocking(move |ctx| {
            ctx.delete_project(b.id)?;
            ctx.rename_project(c.id, "Aardvark")
        })
        .unwrap();
    assert_eq!(names(&peer.store), ["Aardvark", "Alpha"]);
}

#[test]
fn the_user_puts_projects_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let store = &peer.store;
    let ids: std::collections::BTreeMap<&str, ProjectId> = store
        .write_blocking(|ctx| {
            ctx.ensure_general()?;
            let mut ids = std::collections::BTreeMap::from([("General", ProjectId::GENERAL)]);
            for name in ["Alpha", "beta", "gamma", "delta"] {
                ids.insert(name, ctx.create_project(name)?.id);
            }
            Ok(ids)
        })
        .unwrap();
    let names = || {
        let projects = store.read(list_projects).unwrap();
        projects.into_iter().map(|p| p.name).collect::<Vec<_>>()
    };
    let ops = || store.read(ops::all_ops).unwrap().len();
    let put = |name: &str, target: &str| {
        let (id, target) = (ids[name], ids[target]);
        store.write_blocking(move |ctx| ctx.move_project(id, target))
    };
    assert_eq!(names(), ["General", "Alpha", "beta", "delta", "gamma"]);
    // Down, then up, then to the front, each taking the other's place.
    put("Alpha", "delta").unwrap();
    assert_eq!(names(), ["General", "beta", "delta", "Alpha", "gamma"]);
    let before = ops();
    put("gamma", "delta").unwrap();
    assert_eq!(names(), ["General", "beta", "gamma", "delta", "Alpha"]);
    put("Alpha", "General").unwrap();
    assert_eq!(names(), ["General", "Alpha", "beta", "gamma", "delta"]);
    put("beta", "delta").unwrap();
    assert_eq!(names(), ["General", "Alpha", "gamma", "delta", "beta"]);
    assert_eq!(ops(), before + 3, "one write each once they are in order");
    put("beta", "beta").unwrap();
    assert_eq!(ops(), before + 3);
    // Until there is no room left between two: then all get a new place.
    for _ in 0..60 {
        put("beta", "gamma").unwrap();
        assert_eq!(names(), ["General", "Alpha", "beta", "gamma", "delta"]);
        put("gamma", "beta").unwrap();
        assert_eq!(names(), ["General", "Alpha", "gamma", "beta", "delta"]);
    }

    assert!(put("General", "Alpha").is_err());
    let nobody = ProjectId(uuid::Uuid::from_u128(9));
    let alpha = ids["Alpha"];
    for (id, target) in [(nobody, alpha), (alpha, nobody)] {
        let moved = store.write_blocking(move |ctx| ctx.move_project(id, target));
        assert!(moved.is_err());
    }
    // A new one comes last until it is put somewhere.
    let new = store
        .write_blocking(|ctx| Ok(ctx.create_project("Aardvark")?.id))
        .unwrap();
    assert_eq!(
        names(),
        ["General", "Alpha", "gamma", "beta", "delta", "Aardvark"]
    );
    store
        .write_blocking(move |ctx| ctx.move_project(new, alpha))
        .unwrap();
    assert_eq!(
        names(),
        ["General", "Aardvark", "Alpha", "gamma", "beta", "delta"]
    );

    // Another device may write anything. A place with no room behind it
    // counts as none, and the next move still works.
    let beta = ids["beta"];
    let write = |order: u64| {
        rusqlite::Connection::open(dir.path().join("aitvaras.db"))
            .unwrap()
            .execute(
                "UPDATE registers SET value = ?1 WHERE field = 'order' AND entity = ?2",
                rusqlite::params![order.to_string(), beta.0.as_bytes().as_slice()],
            )
            .unwrap();
    };
    write(u64::MAX);
    assert_eq!(names().last().unwrap(), "beta");
    put("Alpha", "beta").unwrap();
    assert_eq!(
        names(),
        ["General", "Aardvark", "gamma", "delta", "beta", "Alpha"]
    );
    // The largest place there is: the one after it gets room by moving all.
    write(u64::from(u32::MAX) << 20);
    assert_eq!(names().last().unwrap(), "beta");
    put("gamma", "beta").unwrap();
    assert_eq!(
        names(),
        ["General", "Aardvark", "delta", "Alpha", "beta", "gamma"]
    );
}

#[test]
fn grants_are_exact() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("P"))
        .unwrap();
    let grant = Grant {
        project: project.id,
        tool: "files.write".into(),
        definition_hash: DefinitionHash("v1".into()),
    };
    let g = grant.clone();
    peer.store
        .write_blocking(move |ctx| ctx.set_grant(&g, true))
        .unwrap();
    assert!(peer.store.read(|c| has_grant(c, &grant)).unwrap());

    let changed_definition = Grant {
        definition_hash: DefinitionHash("v2".into()),
        ..grant.clone()
    };
    assert!(
        !peer
            .store
            .read(|c| has_grant(c, &changed_definition))
            .unwrap()
    );
    let other_tool = Grant {
        tool: "files.delete".into(),
        ..grant.clone()
    };
    assert!(!peer.store.read(|c| has_grant(c, &other_tool)).unwrap());

    let g = grant.clone();
    peer.store
        .write_blocking(move |ctx| ctx.set_grant(&g, false))
        .unwrap();
    assert!(!peer.store.read(|c| has_grant(c, &grant)).unwrap());
    assert!(peer.store.read(ops::active_grants).unwrap().is_empty());
}

#[test]
fn a_deleted_projects_grants_stop_working() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("P"))
        .unwrap();
    let grant = Grant {
        project: project.id,
        tool: "files.write".into(),
        definition_hash: DefinitionHash("v1".into()),
    };
    let g = grant.clone();
    peer.store
        .write_blocking(move |ctx| ctx.set_grant(&g, true))
        .unwrap();
    assert!(peer.store.read(|c| has_grant(c, &grant)).unwrap());

    peer.store
        .write_blocking(move |ctx| ctx.delete_project(project.id))
        .unwrap();
    assert!(!peer.store.read(|c| has_grant(c, &grant)).unwrap());
    assert!(peer.store.read(ops::active_grants).unwrap().is_empty());

    // A grant for a project this device doesn't know counts for nothing.
    let unknown = Grant {
        project: ProjectId::new(peer.ids.as_ref()),
        ..grant
    };
    let g = unknown.clone();
    peer.store
        .write_blocking(move |ctx| ctx.set_grant(&g, true))
        .unwrap();
    assert!(!peer.store.read(|c| has_grant(c, &unknown)).unwrap());
}

#[test]
fn the_activity_log_is_append_only() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let invocation = InvocationId::new(peer.ids.as_ref());
    peer.store
        .write_blocking(move |ctx| activity::append(ctx, entry(invocation, "first")))
        .unwrap();

    for sql in [
        "UPDATE activity SET summary = 'changed'",
        "DELETE FROM activity",
        "INSERT OR REPLACE INTO activity
         SELECT seq, id, invocation, project, tool, risk, 'replacement',
                detail, outcome, provenance, created_ms, warnings FROM activity",
    ] {
        let result = peer
            .store
            .write_blocking(move |ctx| Ok(ctx.conn().execute(sql, [])?));
        let error = result.unwrap_err().to_string();
        assert!(error.contains("append-only"), "{error}");
    }
    let entries = peer.store.read(|c| activity::range(c, 1, 10)).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].summary, "first");
}

#[test]
fn activity_retention_keeps_the_cutoff_and_newer_rows_and_repairs_search() {
    const DAY: u64 = 86_400_000;
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    // A clock correction can put eligible entries between newer ones.
    for (time, summary) in [
        (DAY, "removed older"),
        (3 * DAY, "retained recent"),
        (DAY, "removed another"),
        (2 * DAY, "retained boundary"),
    ] {
        peer.clock.set_ms(time);
        let id = InvocationId::new(peer.ids.as_ref());
        peer.store
            .write_blocking(move |ctx| activity::append(ctx, entry(id, summary)))
            .unwrap();
    }

    peer.clock.set_ms(3 * DAY);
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
        2
    );
    peer.store
        .read(|conn| {
            assert_eq!(activity::count(conn)?, 3);
            let rows = activity::position_range(conn, 1, 3)?;
            assert_eq!(
                rows.iter().map(|row| row.seq).collect::<Vec<_>>(),
                [2, 4, 5]
            );
            assert_eq!(rows[2].summary, "Cleared 2 entries older than 1 day");
            assert_eq!(rows[2].provenance.device, Some(peer.store.device_hex()));
            assert_eq!(rows[2].provenance.trigger, aitvaras_model::Trigger::User);
            assert_eq!(rows[2].risk, Risk::Confirmable);
            assert_eq!(activity::search(conn, "removed", 10)?.total, 0);
            let kept = activity::search(conn, "retained", 1)?;
            assert_eq!(kept.total, 2);
            assert_eq!(kept.hits[0].seq, 4);
            assert_eq!(activity::search(conn, "cleared", 10)?.total, 1);
            Ok(())
        })
        .unwrap();

    // A second clear after the cutoff advances removes every prior entry.
    // The marker and later appends must keep advancing the sequence IDs.
    peer.clock.set_ms(5 * DAY);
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
        3
    );
    let id = InvocationId::new(peer.ids.as_ref());
    let last = peer
        .store
        .write_blocking(move |ctx| activity::append(ctx, entry(id, "later")))
        .unwrap();
    assert_eq!(last.seq, 7);
    assert_eq!(peer.store.read(activity::count).unwrap(), 2);
}

#[test]
fn failed_activity_retention_rolls_back_deletion_gate_and_audit_marker() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let id = InvocationId::new(peer.ids.as_ref());
    peer.store
        .write_blocking(move |ctx| {
            activity::append(ctx, entry(id, "keep on failure"))?;
            // Fail after the rows would have been deleted, during reindexing.
            ctx.conn().execute_batch(
                "CREATE TEMP TRIGGER fail_retention BEFORE UPDATE ON activity_retention
                 BEGIN SELECT RAISE(ABORT, 'forced failure'); END;",
            )?;
            Ok(())
        })
        .unwrap();
    peer.clock.advance_ms(2 * 86_400_000);
    let device = peer.store.device_hex();
    let error = peer
        .store
        .write_blocking(move |ctx| {
            activity::clear_older_than(ctx, 1, InvocationId::new(ctx.ids()), by(device))
        })
        .unwrap_err();
    assert!(error.to_string().contains("forced failure"));
    let device = peer.store.device_hex();
    assert!(matches!(
        peer.store
            .write_blocking(move |ctx| activity::clear_older_than(
                ctx,
                0,
                InvocationId::new(ctx.ids()),
                by(device)
            )),
        Err(StoreError::Invalid(_))
    ));
    peer.store
        .read(|conn| {
            assert_eq!(activity::count(conn)?, 1);
            assert_eq!(activity::search(conn, "failure", 10)?.total, 1);
            assert_eq!(activity::search(conn, "cleared", 10)?.total, 0);
            Ok(())
        })
        .unwrap();
    let error = peer
        .store
        .write_blocking(|ctx| Ok(ctx.conn().execute("DELETE FROM activity", [])?))
        .unwrap_err();
    assert!(error.to_string().contains("append-only"));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_entry_per_invocation_and_a_failing_write_leaves_the_others_alone() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let invocation = InvocationId::new(peer.ids.as_ref());
    let other = InvocationId::new(peer.ids.as_ref());

    // Queued together, so they likely share one transaction.
    let store = peer.store.clone();
    let (a, b, c, d) = tokio::join!(
        store.write(move |ctx| activity::append(ctx, entry(invocation, "one"))),
        store.write(move |ctx| activity::append(ctx, entry(invocation, "duplicate"))),
        store.write(|_ctx| -> Result<(), StoreError> { panic!("boom") }),
        store.write(move |ctx| activity::append(ctx, entry(other, "two"))),
    );
    assert!(a.is_ok());
    assert!(matches!(b, Err(StoreError::Sqlite(_))));
    assert!(
        matches!(c, Err(StoreError::WritePanicked(ref caught)) if !caught.to_string().contains("boom"))
    );
    assert!(d.is_ok());

    let summaries: Vec<_> = peer
        .store
        .read(|c| activity::range(c, 1, 10))
        .unwrap()
        .into_iter()
        .map(|e| e.summary)
        .collect();
    assert_eq!(summaries, ["one", "two"]);
    // The writer survived the panic.
    peer.store
        .write(|ctx| ctx.create_project("still works"))
        .await
        .unwrap();
}

#[test]
fn seq_has_no_gaps_so_count_is_the_greatest_seq() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    for i in 0..50 {
        let invocation = InvocationId::new(peer.ids.as_ref());
        let duplicate = invocation;
        let _ = peer.store.write_blocking(move |ctx| {
            activity::append(ctx, entry(invocation, &format!("entry {i}")))
        });
        // A failed insert must not leave a gap.
        let _ = peer
            .store
            .write_blocking(move |ctx| activity::append(ctx, entry(duplicate, "dup")));
    }
    let (count, rows, seqs) = peer
        .store
        .read(|c| {
            let rows: i64 = c.query_row("SELECT count(*) FROM activity", [], |r| r.get(0))?;
            let seqs: Vec<u64> = activity::range(c, 1, 100)?.iter().map(|e| e.seq).collect();
            Ok((activity::count(c)?, rows, seqs))
        })
        .unwrap();
    assert_eq!(count, 50);
    assert_eq!(rows, 50);
    assert_eq!(seqs, (1..=50).collect::<Vec<_>>());
    assert!(
        peer.store
            .read(|c| activity::range(c, 60, 10))
            .unwrap()
            .is_empty()
    );
}

/// A memory call's card shows its text while it waits and keeps none of it
/// once decided (D20), not even in the Auto reviewer's reason, which may
/// quote it (D33).
#[test]
fn a_decided_memory_card_keeps_no_text_of_the_memory() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    for state in [
        CardState::Denied {
            reason: None,
            on: None,
        },
        CardState::Approved {
            scope: ApprovalScope::Once,
            on: None,
        },
        CardState::Interrupted,
    ] {
        let mut memory = card(peer.ids.as_ref(), "Save a memory");
        memory.tool = format!("{}save", aitvaras_model::MEMORY_TOOLS);
        memory.detail = r#"{"text": "has a heart condition"}"#.into();
        memory.blocked =
            Some("The user never asked to save that they have a heart condition.".into());
        let (m, id) = (memory.clone(), memory.id);
        peer.store
            .write_blocking(move |ctx| approvals::insert(ctx, &m))
            .unwrap();
        let shown = peer
            .store
            .read(move |c| approvals::get(c, id))
            .unwrap()
            .unwrap();
        assert!(shown.blocked.is_some(), "the user reads it while it waits");
        let decided = match peer
            .store
            .write_blocking(move |ctx| approvals::decide(ctx, id, &state))
            .unwrap()
        {
            Decide::Decided(card) => card,
            other => panic!("{other:?}"),
        };
        let stored = peer
            .store
            .read(move |c| approvals::get(c, id))
            .unwrap()
            .unwrap();
        for card in [&*decided, &stored] {
            assert!(card.detail.is_empty(), "{card:?}");
            assert_eq!(card.blocked, None, "{card:?}");
        }
    }
}

#[test]
fn cards_are_decided_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let first = card(peer.ids.as_ref(), "write a.txt");
    let second = card(peer.ids.as_ref(), "write b.txt");
    let (f, s) = (first.clone(), second.clone());
    peer.store
        .write_blocking(move |ctx| {
            approvals::insert(ctx, &f)?;
            approvals::insert(ctx, &s)
        })
        .unwrap();
    assert_eq!(peer.store.read(approvals::pending).unwrap().len(), 2);

    let id = first.id;
    let approve = CardState::Approved {
        scope: ApprovalScope::Once,
        on: None,
    };
    let a = approve.clone();
    let won = peer
        .store
        .write_blocking(move |ctx| approvals::decide(ctx, id, &a))
        .unwrap();
    assert!(matches!(won, Decide::Decided(ref c) if c.state == approve));
    let lost = peer
        .store
        .write_blocking(move |ctx| {
            approvals::decide(
                ctx,
                id,
                &CardState::Denied {
                    reason: None,
                    on: None,
                },
            )
        })
        .unwrap();
    assert_eq!(lost, Decide::AlreadyDecided(approve));

    let bogus = CardId::new(peer.ids.as_ref());
    let missing = peer
        .store
        .write_blocking(move |ctx| approvals::decide(ctx, bogus, &CardState::Cancelled))
        .unwrap();
    assert_eq!(missing, Decide::NotFound);

    let pending_state = peer
        .store
        .write_blocking(move |ctx| approvals::decide(ctx, id, &CardState::Pending));
    assert!(pending_state.is_err());

    let interrupted = peer
        .store
        .write_blocking(approvals::interrupt_all_pending)
        .unwrap();
    assert_eq!(interrupted.len(), 1);
    assert_eq!(interrupted[0].id, second.id);
    assert_eq!(interrupted[0].state, CardState::Interrupted);
    assert!(peer.store.read(approvals::pending).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_are_broadcast_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let mut changes = peer.store.subscribe();
    let invocation = InvocationId::new(peer.ids.as_ref());
    peer.store
        .write(move |ctx| {
            ctx.create_project("P")?;
            activity::append(ctx, entry(invocation, "x"))
        })
        .await
        .unwrap();
    let mut seen = vec![changes.recv().await.unwrap(), changes.recv().await.unwrap()];
    seen.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(seen, [Change::Activity, Change::Projects]);

    // A failed write broadcasts nothing.
    let _ = peer
        .store
        .write(move |ctx| activity::append(ctx, entry(invocation, "dup")))
        .await;
    assert!(changes.try_recv().is_err());
}

#[test]
fn search_matches_words_as_prefixes_ignoring_case_and_diacritics() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let rows = [
        "Wrote the Café menu",
        "Deleted old branches",
        "Sent nothing; drafted a reply",
        "Wrote release notes",
    ];
    for summary in rows {
        let invocation = InvocationId::new(peer.ids.as_ref());
        peer.store
            .write_blocking(move |ctx| activity::append(ctx, entry(invocation, summary)))
            .unwrap();
    }
    let search = |q: &str| peer.store.read(|c| activity::search(c, q, 10)).unwrap();

    let hits = search("cafe");
    assert_eq!(hits.total, 1);
    assert_eq!(hits.hits[0].summary, rows[0]);

    let hits = search("WRO");
    assert_eq!(hits.total, 2);
    // Newest first.
    assert_eq!(hits.hits.iter().map(|h| h.seq).collect::<Vec<_>>(), [4, 1]);

    assert_eq!(search("wrote notes").total, 1);
    assert_eq!(search("files.write").total, 4); // the tool name

    // FTS syntax in user text is just text.
    for hostile in [
        "\"",
        "*",
        "AND",
        "NOT wrote",
        "(",
        "a OR",
        "-x",
        "^",
        "NEAR(a b)",
        ":",
    ] {
        let result = peer.store.read(|c| activity::search(c, hostile, 10));
        assert!(result.is_ok(), "{hostile:?}: {result:?}");
    }
    assert_eq!(search("   ").total, 0);
    assert_eq!(search_terms("Café, menu!"), ["Café", "menu"]);

    let limited = peer
        .store
        .read(|c| activity::search(c, "files", 2))
        .unwrap();
    assert_eq!(limited.total, 4);
    assert_eq!(limited.hits.len(), 2);
}

#[test]
fn a_card_keeps_the_reviewers_reason() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let mut blocked = card(peer.ids.as_ref(), "rm -rf src");
    blocked.blocked = Some("The user didn't ask to delete the sources.".into());
    let plain = card(peer.ids.as_ref(), "write a.txt");
    let (b, p) = (blocked.clone(), plain.clone());
    peer.store
        .write_blocking(move |ctx| {
            approvals::insert(ctx, &b)?;
            approvals::insert(ctx, &p)
        })
        .unwrap();
    let pending = peer.store.read(approvals::pending).unwrap();
    assert!(pending.contains(&blocked));
    assert!(pending.contains(&plain));
}

/// #459: a change committed between two queries of one read made them
/// disagree, and a device deleted copies it was told to keep.
#[test]
fn a_read_sees_one_moment() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let write = |name: &'static str| {
        let created = peer.store.write_blocking(|ctx| ctx.create_project(name));
        created.unwrap();
    };
    write("First");
    let (before, after) = peer
        .store
        .read(|conn| {
            let before = list_projects(conn)?.len();
            write("Second");
            Ok((before, list_projects(conn)?.len()))
        })
        .unwrap();
    assert_eq!(before, after, "one read saw two states");
    // The connection is used again, and sees what's new.
    let now = peer.store.read(list_projects).unwrap().len();
    assert_eq!(now, before + 1);
    let failed: Result<(), _> = peer.store.read(|_| Err(StoreError::Closed));
    assert!(failed.is_err());
    write("Third");
    assert_eq!(peer.store.read(list_projects).unwrap().len(), before + 2);
}

/// Two devices apart: an agent picks an icon on one after the user chose
/// another on the other. Both end with the user's, and clearing it leaves
/// the pick.
#[test]
fn a_projects_chosen_icon_beats_a_later_pick_on_another_device() {
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mac, phone) = (open(one.path(), 1), open(two.path(), 2));
    let id = mac
        .store
        .write_blocking(|ctx| ctx.create_project("Site"))
        .unwrap()
        .id;
    let sync = |from: &common::Peer, to: &common::Peer| {
        let have = to.store.read(replication::version_vector).unwrap();
        let (missing, more) = from
            .store
            .read(|c| replication::ops_missing(c, &have, 1_000))
            .unwrap();
        assert!(!more);
        to.store
            .write_blocking(move |ctx| {
                for op in &missing {
                    ops::apply_op(ctx.conn(), op)?;
                }
                Ok(())
            })
            .unwrap();
    };
    let glyphs = |peer: &common::Peer| {
        let set = peer.store.read(|c| ops::project_glyphs(c, id)).unwrap();
        (set.chosen, set.picked)
    };
    sync(&mac, &phone);
    phone
        .store
        .write_blocking(move |ctx| ctx.set_project_glyph(id, "trip"))
        .unwrap();
    mac.clock.advance_ms(60_000);
    mac.store
        .write_blocking(move |ctx| ctx.pick_project_glyph(id, "code"))
        .unwrap();
    sync(&mac, &phone);
    sync(&phone, &mac);
    let both = (Some("trip".to_owned()), Some("code".to_owned()));
    assert_eq!(glyphs(&mac), both);
    assert_eq!(glyphs(&phone), both);

    mac.store
        .write_blocking(move |ctx| ctx.set_project_glyph(id, ""))
        .unwrap();
    sync(&mac, &phone);
    assert_eq!(glyphs(&phone), (None, Some("code".to_owned())));
}

/// An entry that `device` made itself.
fn by(device: String) -> aitvaras_model::Provenance {
    aitvaras_model::Provenance {
        device: Some(device),
        ..Default::default()
    }
}
