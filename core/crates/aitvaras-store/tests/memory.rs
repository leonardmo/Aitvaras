//! Memories (D20): what agents see, the caps, trash and erasing, undo, and
//! two devices that change the same memory while apart.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use aitvaras_model::ProjectId;
use aitvaras_store::memory::{
    self, Access, Actor, By, Edit, Entry, MAX_ACTIVE, Memory, NewMemory, State, What,
};
use aitvaras_store::ops::{all_ops, registers_digest};
use aitvaras_store::replication::{ops_missing, version_vector};
use aitvaras_store::{Store, StoreError, WriteCtx};
use common::{Peer, open};
use uuid::Uuid;

const DAY: u64 = 86_400_000;

fn new(title: &str, text: &str) -> NewMemory {
    NewMemory {
        title: title.into(),
        text: text.into(),
        scope: ProjectId::GENERAL,
        always_known: false,
        sensitive: false,
        end_ms: None,
    }
}

fn agent(project: ProjectId) -> By {
    By {
        actor: Actor::Agent {
            agent: "claude".into(),
            chat: "chat-1".into(),
        },
        access: Some(cloud(project)),
    }
}

fn cloud(project: ProjectId) -> Access {
    Access {
        project,
        local: false,
    }
}

fn run<T: Send + 'static>(
    store: &Store,
    f: impl FnOnce(&mut WriteCtx<'_>) -> Result<T, StoreError> + Send + 'static,
) -> T {
    store.write_blocking(f).unwrap()
}

fn save(peer: &Peer, new: NewMemory, by: By) -> Uuid {
    run(&peer.store, move |ctx| memory::save(ctx, &new, &by))
}

fn get(peer: &Peer, id: Uuid) -> Memory {
    peer.store
        .read(|conn| memory::get(conn, id))
        .unwrap()
        .unwrap()
}

fn gone(peer: &Peer, id: Uuid) -> bool {
    peer.store
        .read(|conn| memory::get(conn, id))
        .unwrap()
        .is_none()
}

fn latest(peer: &Peer) -> Entry {
    peer.store
        .read(|conn| memory::changes(conn, None, 1))
        .unwrap()
        .remove(0)
}

fn titles(memories: Vec<Memory>) -> Vec<String> {
    memories.into_iter().map(|m| m.title).collect()
}

/// `to` gets what it lacks from `from`, as a sync does.
fn pull(to: &Peer, from: &Peer) {
    let vector = to.store.read(version_vector).unwrap();
    let (ops, _) = from
        .store
        .read(|conn| ops_missing(conn, &vector, 10_000))
        .unwrap();
    run(&to.store, move |ctx| ctx.merge_remote(&ops));
}

fn sync(a: &Peer, b: &Peer) {
    pull(a, b);
    pull(b, a);
    pull(a, b);
    assert_eq!(
        a.store.read(registers_digest).unwrap(),
        b.store.read(registers_digest).unwrap()
    );
}

/// Whether the text is anywhere in the database's files.
fn in_files(dir: &Path, text: &str) -> bool {
    std::fs::read_dir(dir).unwrap().any(|file| {
        let bytes = std::fs::read(file.unwrap().path()).unwrap();
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    })
}

fn pair() -> (tempfile::TempDir, Peer, tempfile::TempDir, Peer) {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = open(da.path(), 1);
    let b = open(db.path(), 2);
    (da, a, db, b)
}

#[test]
fn two_devices_change_the_same_memory_offline_and_converge() {
    let (_da, a, _db, b) = pair();
    let id = save(&a, new("Language", "Answers in German."), By::user());
    sync(&a, &b);
    run(&a.store, move |ctx| {
        let edit = Edit {
            text: Some("Answers in English.".into()),
            ..Edit::default()
        };
        memory::edit(ctx, id, &edit, &By::user())
    });
    b.clock.advance_ms(5);
    run(&b.store, move |ctx| {
        let edit = Edit {
            always_known: Some(true),
            ..Edit::default()
        };
        memory::edit(ctx, id, &edit, &By::user())
    });
    sync(&a, &b);
    let merged = get(&a, id);
    assert_eq!(merged, get(&b, id));
    assert_eq!(merged.text, "Answers in English.");
    assert!(merged.always_known);
}

#[test]
fn the_keyword_migration_rebuilds_an_existing_database() {
    let source = tempfile::tempdir().unwrap();
    let peer = open(source.path(), 1);
    let id = save(&peer, new("Café", "Coffee and tea."), By::user());
    let latest = source.path().join("aitvaras.db");

    let upgraded = tempfile::tempdir().unwrap();
    {
        let path = upgraded.path().join("aitvaras.db");
        let mut old = rusqlite::Connection::open(path).unwrap();
        let before = aitvaras_store::MIGRATIONS
            .iter()
            .position(|(name, _)| *name == "0027_memory_keywords")
            .unwrap() as u32;
        aitvaras_store::migrate_to(&mut old, before).unwrap();
        old.execute("ATTACH DATABASE ?1 AS fixture", [latest.to_str().unwrap()])
            .unwrap();
        old.execute_batch(
            "INSERT INTO registers (kind, entity, field, value, wall, counter, device)
               SELECT kind, entity, field, value, wall, counter, device FROM fixture.registers;
             INSERT INTO ops (id, kind, entity, field, value, wall, counter, device)
               SELECT id, kind, entity, field, value, wall, counter, device FROM fixture.ops;
             DETACH DATABASE fixture;",
        )
        .unwrap();
    }

    let upgrade = open(upgraded.path(), 2);
    upgrade
        .store
        .read(|conn| {
            let ranked = memory::search(conn, cloud(ProjectId::GENERAL), "caf", 10)?;
            assert_eq!(
                ranked.iter().map(|memory| memory.id).collect::<Vec<_>>(),
                [id]
            );
            assert_eq!(memory::keyword_candidates(conn, "coffee")?[0].id, id);
            // Fewer than three bytes only match the whole word.
            assert!(memory::search(conn, cloud(ProjectId::GENERAL), "ca", 10)?.is_empty());
            Ok(())
        })
        .unwrap();
}

#[test]
fn keyword_replicas_follow_winning_text_and_remove_erased_terms() {
    let (a_dir, a, b_dir, b) = pair();
    let token = "rivuletmurmur";
    let id = save(&a, new("Notes", "Fálconrhyme."), By::user());
    sync(&a, &b);
    a.clock.advance_ms(1);
    b.clock.advance_ms(5);
    for (peer, text) in [(&a, "Trailmarker."), (&b, "Rivuletmurmur!")] {
        run(&peer.store, move |ctx| {
            memory::edit(
                ctx,
                id,
                &Edit {
                    text: Some(text.into()),
                    ..Edit::default()
                },
                &By::user(),
            )
        });
    }
    sync(&a, &b);
    let search = |peer: &Peer, query| {
        peer.store
            .read(|conn| memory::search(conn, cloud(ProjectId::GENERAL), query, 10))
            .unwrap()
    };
    for peer in [&a, &b] {
        assert!(search(peer, "falcon").is_empty());
        assert!(search(peer, "trail").is_empty());
        assert_eq!(search(peer, "rivulet")[0].id, id);
    }
    assert!(in_files(a_dir.path(), token) && in_files(b_dir.path(), token));

    run(&a.store, move |ctx| memory::erase(ctx, id));
    pull(&b, &a);
    for (peer, dir) in [(&a, &a_dir), (&b, &b_dir)] {
        assert!(search(peer, token).is_empty());
        assert!(
            !in_files(dir.path(), token),
            "keyword survived erasure in the SQLite database"
        );
        peer.store
            .read(|conn| {
                let count: u32 = conn.query_row(
                    "SELECT COUNT(*) FROM memory_keywords WHERE memory = ?1",
                    [id.as_bytes().as_slice()],
                    |row| row.get(0),
                )?;
                assert_eq!(count, 0);
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn an_erased_memorys_text_is_gone_everywhere_also_where_it_was_offline() {
    let (da, a, db, b) = pair();
    let secret = "zebra-crossing-4711";
    let id = save(&a, new("Title", secret), By::user());
    sync(&a, &b);
    // B is offline and edits it; A trashes it and 30 days pass.
    run(&b.store, move |ctx| {
        let edit = Edit {
            text: Some("zebra-crossing-4711, edited".into()),
            ..Edit::default()
        };
        memory::edit(ctx, id, &edit, &By::user())
    });
    run(&a.store, move |ctx| memory::trash(ctx, id, &By::user()));
    a.clock.advance_ms(30 * DAY - 1);
    run(&a.store, memory::cleanup);
    assert!(!gone(&a, id), "a day early");
    a.clock.advance_ms(1);
    b.clock.advance_ms(30 * DAY);
    run(&a.store, memory::cleanup);
    assert!(gone(&a, id) && !in_files(da.path(), secret));
    assert!(in_files(db.path(), secret));

    sync(&a, &b);
    for (peer, dir) in [(&a, &da), (&b, &db)] {
        assert!(gone(peer, id));
        assert!(!in_files(dir.path(), secret), "text left in a file");
        let left = peer.store.read(all_ops).unwrap();
        assert!(
            !left
                .iter()
                .any(|op| ["content", "change"].contains(&op.field.as_str())),
            "nothing that held text stays: {left:?}"
        );
    }
    // A late copy of the edit changes nothing.
    sync(&b, &a);
    assert!(!in_files(da.path(), secret));
}

#[test]
fn an_excluded_active_keyword_does_not_hide_an_archived_match() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let archived = save(
        &peer,
        new("Old form", "Templates for a ledger."),
        By::user(),
    );
    run(&peer.store, move |ctx| {
        ctx.local_op(
            aitvaras_store::ops::EntityKind::Memory,
            archived,
            "state",
            serde_json::to_value(State::Archived)?,
        )
        .map(drop)
    });
    let hidden = save(
        &peer,
        NewMemory {
            sensitive: true,
            ..new("Ledger", "Current form")
        },
        By::user(),
    );
    peer.store
        .read(|conn| {
            let cloud = cloud(ProjectId::GENERAL);
            let local = Access {
                local: true,
                ..cloud
            };
            assert_eq!(memory::search(conn, cloud, "ledger", 10)?[0].id, archived);
            assert_eq!(memory::search(conn, local, "ledger", 10)?[0].id, hidden);
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_chat_sees_its_project_and_the_general_memories_only() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let (p, q) = run(&peer.store, |ctx| {
        Ok((ctx.create_project("P")?.id, ctx.create_project("Q")?.id))
    });
    save(&peer, new("General", "deploy anything"), By::user());
    let mine = NewMemory {
        scope: p,
        ..new("Mine", "deploy with make")
    };
    save(&peer, mine, By::user());
    let theirs = NewMemory {
        scope: q,
        always_known: true,
        ..new("Theirs", "deploy with scripts")
    };
    let other = save(&peer, theirs, By::user());

    let found = peer
        .store
        .read(|conn| memory::search(conn, cloud(p), "deploy", 10))
        .unwrap();
    let mut found = titles(found);
    found.sort();
    assert_eq!(found, ["General", "Mine"]);
    let known = peer.store.read(|c| memory::always_known(c, cloud(p)));
    assert!(known.unwrap().is_empty());
    // Not by its ID either, and not by saving into it.
    for result in [
        peer.store
            .write_blocking(move |ctx| memory::trash(ctx, other, &agent(p))),
        peer.store
            .write_blocking(move |ctx| memory::edit(ctx, other, &Edit::default(), &agent(p))),
        peer.store.write_blocking(move |ctx| {
            let new = NewMemory {
                scope: q,
                ..new("x", "y")
            };
            memory::save(ctx, &new, &agent(p)).map(drop)
        }),
    ] {
        assert!(matches!(result, Err(StoreError::NotFound(_))));
    }
}

#[test]
fn a_sensitive_memory_does_not_exist_for_cloud_models() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let general = ProjectId::GENERAL;
    let sensitive = NewMemory {
        sensitive: true,
        always_known: true,
        ..new("Allergy", "allergic against peanuts since childhood")
    };
    let id = save(&peer, sensitive, agent(general));
    let twin = save(
        &peer,
        new("Snacks", "allergic against peanuts, says the label"),
        agent(general),
    );
    let access = cloud(general);
    peer.store
        .read(|conn| {
            assert_eq!(memory::search(conn, access, "peanuts", 10)?.len(), 1);
            assert!(memory::similar(conn, access, twin)?.is_empty());
            assert!(memory::similar(conn, access, id)?.is_empty());
            assert!(memory::always_known(conn, access)?.is_empty());
            let local = Access {
                local: true,
                ..access
            };
            assert_eq!(memory::search(conn, local, "peanuts", 10)?.len(), 2);
            Ok(())
        })
        .unwrap();
    // The errors for it and for an ID that never existed are the same.
    let error = |id: Uuid, edit: Edit| {
        peer.store
            .write_blocking(move |ctx| memory::edit(ctx, id, &edit, &agent(general)))
            .unwrap_err()
            .to_string()
    };
    let lift = Edit {
        sensitive: Some(false),
        ..Edit::default()
    };
    assert_eq!(error(id, lift.clone()), error(Uuid::from_u128(7), lift));
    // Nor does the always-known limit tell.
    let full = NewMemory {
        sensitive: true,
        always_known: true,
        ..new("Full", &"x".repeat(590))
    };
    for _ in 0..3 {
        save(&peer, full.clone(), By::user());
    }
    let known = NewMemory {
        always_known: true,
        ..new("Plain", &"y".repeat(590))
    };
    save(&peer, known, agent(general));
    // The user lifts the flag.
    run(&peer.store, move |ctx| {
        let edit = Edit {
            sensitive: Some(false),
            always_known: Some(false),
            ..Edit::default()
        };
        memory::edit(ctx, id, &edit, &By::user())
    });
    let found = peer
        .store
        .read(|conn| memory::search(conn, access, "peanuts", 10));
    assert_eq!(found.unwrap().len(), 2);
}

#[test]
fn the_cap_archives_the_longest_unused_and_deletes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let known = NewMemory {
        always_known: true,
        ..new("Known", "always")
    };
    let known = save(&peer, known, By::user());
    let first = save(&peer, new("First", "one"), By::user());
    let second = save(&peer, new("Second", "two"), By::user());
    for n in 3..MAX_ACTIVE {
        peer.clock.advance_ms(1);
        save(&peer, new(&format!("Number {n}"), "more"), By::user());
    }
    peer.clock.advance_ms(2 * DAY);
    run(&peer.store, move |ctx| memory::mark_used(ctx, &[first]));
    let last = save(&peer, new("Last", "over"), By::user());

    let all = peer.store.read(memory::all).unwrap();
    assert_eq!(all.len(), MAX_ACTIVE + 1);
    assert_eq!(get(&peer, second).state, State::Archived);
    for id in [known, first, last] {
        assert_eq!(get(&peer, id).state, State::Active);
    }
    let entry = latest(&peer);
    assert_eq!((entry.memory, entry.by), (second, Actor::Cleanup));
    // Found only when no active one matches; restoring sticks.
    let find = |query: &str| {
        let query = query.to_owned();
        let found = peer
            .store
            .read(move |conn| memory::search(conn, cloud(ProjectId::GENERAL), &query, 10));
        titles(found.unwrap())
    };
    assert_eq!(find("two"), ["Second"]);
    run(&peer.store, move |ctx| {
        memory::restore(ctx, second, &By::user())
    });
    run(&peer.store, memory::cleanup);
    assert_eq!(get(&peer, second).state, State::Active);
}

#[test]
fn the_always_known_list_has_a_limit() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let known = |n: usize| NewMemory {
        always_known: true,
        ..new(&format!("Known {n}"), &"x".repeat(590))
    };
    for n in 0..3 {
        save(&peer, known(n), agent(ProjectId::GENERAL));
    }
    let by = agent(ProjectId::GENERAL);
    let full = peer
        .store
        .write_blocking(move |ctx| memory::save(ctx, &known(3), &by))
        .unwrap_err();
    assert!(full.to_string().contains("full"), "{full}");
    assert_eq!(peer.store.read(memory::all).unwrap().len(), 3);
}

#[test]
fn undo_takes_back_each_kind_of_change() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let by = agent(ProjectId::GENERAL);
    let id = save(&peer, new("Tea", "Likes green tea."), by.clone());
    let saved = latest(&peer);
    assert_eq!(saved.what, What::Saved);
    let undo = |entry: Entry| {
        peer.store
            .write_blocking(move |ctx| memory::undo(ctx, entry.memory, entry.id, &By::user()))
    };

    let edit = Edit {
        text: Some("Likes black tea.".into()),
        sensitive: Some(true),
        ..Edit::default()
    };
    run(&peer.store, move |ctx| memory::edit(ctx, id, &edit, &by));
    assert!(matches!(undo(saved), Err(StoreError::Refused(_))));
    undo(latest(&peer)).unwrap();
    let back = get(&peer, id);
    assert_eq!(back.text, "Likes green tea.");
    assert!(!back.sensitive);

    run(&peer.store, move |ctx| memory::trash(ctx, id, &By::user()));
    undo(latest(&peer)).unwrap();
    assert_eq!(get(&peer, id).state, State::Active);

    let other = save(&peer, new("Coffee", "No coffee."), By::user());
    undo(latest(&peer)).unwrap();
    assert!(matches!(get(&peer, other).state, State::Trashed { .. }));
}

#[test]
fn end_dates_and_deleted_projects_lead_to_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = run(&peer.store, |ctx| Ok(ctx.create_project("P")?.id));
    let end = peer.store.now_ms() + DAY;
    let ending = NewMemory {
        end_ms: Some(end),
        ..new("Trip", "Away until Friday.")
    };
    let ending = save(&peer, ending, By::user());
    let mine = NewMemory {
        scope: project,
        ..new("Mine", "In the project.")
    };
    let mine = save(&peer, mine, By::user());
    let count = peer.store.read(|c| memory::count_in_project(c, project));
    assert_eq!(count.unwrap(), 1);

    run(&peer.store, move |ctx| ctx.delete_project(project));
    assert!(matches!(get(&peer, mine).state, State::Trashed { .. }));
    assert_eq!(get(&peer, ending).state, State::Active);
    peer.clock.advance_ms(DAY);
    run(&peer.store, memory::cleanup);
    assert!(matches!(get(&peer, ending).state, State::Trashed { .. }));

    // Restored, they stay.
    for id in [mine, ending] {
        run(&peer.store, move |ctx| {
            memory::restore(ctx, id, &By::user())
        });
    }
    run(&peer.store, memory::cleanup);
    assert_eq!(get(&peer, ending).state, State::Active);
    let kept = get(&peer, mine);
    assert_eq!(
        (kept.state, kept.scope),
        (State::Active, ProjectId::GENERAL)
    );
}

#[test]
fn a_memory_saved_offline_in_a_deleted_project_goes_to_the_trash() {
    let (_da, a, _db, b) = pair();
    let project = run(&a.store, |ctx| Ok(ctx.create_project("P")?.id));
    sync(&a, &b);
    run(&a.store, move |ctx| ctx.delete_project(project));
    let late = NewMemory {
        scope: project,
        ..new("Late", "Saved offline.")
    };
    let late = save(&b, late, By::user());
    sync(&a, &b);
    run(&a.store, memory::cleanup);
    assert!(matches!(get(&a, late).state, State::Trashed { .. }));
}

#[test]
fn trashed_memories_are_counted_per_chat_on_every_device() {
    let (_da, a, _db, b) = pair();
    for n in 0..3 {
        let id = save(&a, new(&format!("{n}"), "text"), By::user());
        let by = if n == 0 {
            By::user()
        } else {
            agent(ProjectId::GENERAL)
        };
        run(&a.store, move |ctx| memory::trash(ctx, id, &by));
    }
    sync(&a, &b);
    let count = |chat: &str| {
        let chat = chat.to_owned();
        b.store
            .read(move |conn| memory::trashed_in_chat(conn, &chat))
            .unwrap()
    };
    assert_eq!(count("chat-1"), 2);
    assert_eq!(count("chat-2"), 0);
}

#[test]
fn empty_and_oversized_texts_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    for bad in [new("", "x"), new("x", " \n"), new("x", &"y".repeat(601))] {
        let result = peer
            .store
            .write_blocking(move |ctx| memory::save(ctx, &bad, &By::user()));
        assert!(matches!(result, Err(StoreError::Invalid(_))));
    }
    assert!(peer.store.read(all_ops).unwrap().is_empty());
}

#[test]
fn an_erased_memorys_text_isnt_kept_even_while_it_waits_for_the_clock() {
    let (da, a, _db, b) = pair();
    let id = save(&a, new("Title", "first words"), By::user());
    sync(&a, &b);
    // B's clock runs far ahead, so A holds B's edit back.
    b.clock.advance_ms(400 * DAY);
    run(&b.store, move |ctx| {
        let edit = Edit {
            text: Some("zebra-crossing-4712".into()),
            ..Edit::default()
        };
        memory::edit(ctx, id, &edit, &By::user())
    });
    run(&a.store, move |ctx| memory::erase(ctx, id));
    pull(&a, &b);
    assert!(gone(&a, id) && !in_files(da.path(), "zebra-crossing-4712"));
}

#[test]
fn a_restore_the_erasing_device_never_saw_survives() {
    let (_da, a, _db, b) = pair();
    let id = save(&a, new("Title", "still needed"), By::user());
    run(&a.store, move |ctx| memory::trash(ctx, id, &By::user()));
    sync(&a, &b);
    // B is closed for a month; meanwhile the user restores it on A.
    run(&a.store, move |ctx| memory::restore(ctx, id, &By::user()));
    a.clock.advance_ms(31 * DAY);
    b.clock.advance_ms(31 * DAY);
    run(&b.store, memory::cleanup);
    sync(&a, &b);
    for peer in [&a, &b] {
        let all = peer.store.read(memory::all).unwrap();
        let [kept] = &all[..] else {
            panic!("one memory: {all:?}");
        };
        assert_eq!(kept.text, "still needed");
        assert_eq!(kept.state, State::Active);
        peer.store
            .read(|conn| {
                assert_eq!(
                    memory::search(conn, cloud(ProjectId::GENERAL), "need", 10)?[0].id,
                    id
                );
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn a_device_that_never_saw_the_trashing_erases_too() {
    let (_da, a, _db, b) = pair();
    let id = save(&a, new("Title", "text"), By::user());
    sync(&a, &b);
    // A trashes and erases it while B is away, so B hears of both at once.
    run(&a.store, move |ctx| memory::trash(ctx, id, &By::user()));
    a.clock.advance_ms(31 * DAY);
    run(&a.store, memory::cleanup);
    b.clock.advance_ms(31 * DAY);
    sync(&a, &b);
    for peer in [&a, &b] {
        assert!(peer.store.read(memory::all).unwrap().is_empty());
    }
}

#[test]
fn deleting_permanently_wins_over_a_restore() {
    let (_da, a, _db, b) = pair();
    let id = save(&a, new("Title", "text"), By::user());
    run(&a.store, move |ctx| memory::trash(ctx, id, &By::user()));
    sync(&a, &b);
    run(&a.store, move |ctx| memory::restore(ctx, id, &By::user()));
    run(&b.store, move |ctx| memory::erase(ctx, id));
    sync(&a, &b);
    for peer in [&a, &b] {
        assert!(peer.store.read(memory::all).unwrap().is_empty());
    }
}

#[test]
fn a_restored_memory_keeps_its_later_changes_on_every_device() {
    let (_da, a, _db, b) = pair();
    let dd = tempfile::tempdir().unwrap();
    let d = open(dd.path(), 3);
    let id = save(&a, new("Title", "still needed"), By::user());
    run(&a.store, move |ctx| memory::trash(ctx, id, &By::user()));
    sync(&a, &b);
    run(&a.store, move |ctx| memory::restore(ctx, id, &By::user()));
    sync(&a, &d);
    for peer in [&a, &b, &d] {
        peer.clock.advance_ms(31 * DAY);
    }
    run(&b.store, memory::cleanup);
    sync(&a, &b);
    run(&a.store, move |ctx| {
        let edit = Edit {
            sensitive: Some(true),
            ..Edit::default()
        };
        memory::edit(ctx, id, &edit, &By::user())
    });
    d.clock.advance_ms(1_000);
    sync(&a, &d);
    sync(&a, &b);
    for peer in [&a, &b, &d] {
        assert_eq!(peer.store.read(memory::all).unwrap().len(), 1);
        assert!(get(peer, id).sensitive);
        assert_eq!(get(peer, id).text, "still needed");
    }
}

#[test]
fn undoing_a_trashing_counts_as_a_restore() {
    let (_da, a, _db, b) = pair();
    let id = save(&a, new("Title", "still needed"), By::user());
    run(&a.store, move |ctx| memory::trash(ctx, id, &By::user()));
    sync(&a, &b);
    let trashed = latest(&a);
    run(&a.store, move |ctx| {
        memory::undo(ctx, id, trashed.id, &By::user())
    });
    a.clock.advance_ms(31 * DAY);
    b.clock.advance_ms(31 * DAY);
    run(&b.store, memory::cleanup);
    sync(&a, &b);
    assert_eq!(get(&b, id).text, "still needed");
    assert_eq!(get(&a, id).state, State::Active);

    // Undoing the restore too gives it the trash's full time again.
    let restored = latest(&a);
    run(&a.store, move |ctx| {
        memory::undo(ctx, id, restored.id, &By::user())
    });
    run(&a.store, memory::cleanup);
    assert!(!gone(&a, id));
    a.clock.advance_ms(30 * DAY);
    run(&a.store, memory::cleanup);
    b.clock.advance_ms(30 * DAY);
    sync(&a, &b);
    assert!(gone(&a, id) && gone(&b, id));
}

#[test]
fn archiving_by_the_cap_brings_nothing_back_from_the_trash() {
    let (da, a, db, b) = pair();
    let secret = "zebra-crossing-4713";
    let id = save(&a, new("Title", secret), By::user());
    sync(&a, &b);
    run(&a.store, move |ctx| memory::trash(ctx, id, &By::user()));
    // B never heard of it and archives it later, over the cap.
    b.clock.advance_ms(DAY);
    for n in 0..MAX_ACTIVE {
        b.clock.advance_ms(1);
        save(&b, new(&format!("Number {n}"), "more"), By::user());
    }
    assert_eq!(get(&b, id).state, State::Archived);
    a.clock.advance_ms(31 * DAY);
    b.clock.advance_ms(31 * DAY);
    run(&a.store, memory::cleanup);
    sync(&a, &b);
    for (peer, dir) in [(&a, &da), (&b, &db)] {
        assert!(gone(peer, id) && !in_files(dir.path(), secret));
    }
}

#[test]
fn deleting_permanently_wins_in_whatever_order_it_arrives() {
    for automatic_first in [true, false] {
        let (_da, a, _db, b) = pair();
        let dir = tempfile::tempdir().unwrap();
        let c = open(dir.path(), 3);
        let secret = "zebra-crossing-4714";
        let id = save(&a, new("Title", secret), By::user());
        run(&a.store, move |ctx| memory::trash(ctx, id, &By::user()));
        sync(&a, &b);
        sync(&a, &c);
        run(&c.store, move |ctx| memory::restore(ctx, id, &By::user()));
        for peer in [&a, &b, &c] {
            peer.clock.advance_ms(31 * DAY);
        }
        run(&a.store, move |ctx| memory::erase(ctx, id));
        run(&b.store, memory::cleanup);
        let (first, second) = if automatic_first { (&b, &a) } else { (&a, &b) };
        sync(&c, first);
        sync(&c, second);
        sync(&c, first);
        for peer in [&a, &b, &c] {
            assert!(gone(peer, id));
        }
        assert!(!in_files(dir.path(), secret));
        let left = c.store.read(all_ops).unwrap();
        assert!(left.iter().all(|op| op.field == "erased"), "{left:?}");
    }
}

#[test]
fn undoing_an_edit_of_a_trashed_memory_is_no_restore() {
    let (da, a, db, b) = pair();
    let secret = "zebra-crossing-4715";
    let id = save(&a, new("Title", secret), By::user());
    sync(&a, &b);
    run(&b.store, move |ctx| memory::trash(ctx, id, &By::user()));
    // Without knowing, A's agent changes it; then the user takes that back.
    a.clock.advance_ms(DAY);
    b.clock.advance_ms(DAY);
    run(&a.store, move |ctx| {
        let edit = Edit {
            text: Some("other".into()),
            ..Edit::default()
        };
        memory::edit(ctx, id, &edit, &agent(ProjectId::GENERAL))
    });
    sync(&a, &b);
    let change = latest(&a).id;
    run(&a.store, move |ctx| {
        memory::undo(ctx, id, change, &By::user())
    });
    for peer in [&a, &b] {
        peer.clock.advance_ms(31 * DAY);
    }
    run(&a.store, memory::cleanup);
    run(&a.store, memory::cleanup);
    sync(&a, &b);
    for (peer, dir) in [(&a, &da), (&b, &db)] {
        assert!(gone(peer, id) && !in_files(dir.path(), secret));
        let ops = peer.store.read(all_ops).unwrap();
        assert_eq!(ops.iter().filter(|op| op.field == "erased").count(), 1);
    }
}
