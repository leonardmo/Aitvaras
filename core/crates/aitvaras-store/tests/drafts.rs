//! Messages not sent yet (chat.md, "Drafts").

#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::drafts::{self, Draft, Place};

fn draft(place: Place, text: &str) -> Draft {
    Draft {
        place,
        text: text.into(),
        attachments: Vec::new(),
        pick: None,
    }
}

#[test]
fn one_draft_per_chat_and_per_project_and_an_empty_one_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    // A chat on another device is unknown here and has its draft all the same.
    let chat = Place::Chat(ChatId::new(peer.ids.as_ref()));
    let general = Place::NewChat(ProjectId::GENERAL);
    let with_file = Draft {
        attachments: vec![uuid::Uuid::from_u128(7)],
        ..draft(general, "")
    };
    let (a, b) = (draft(chat, "First"), with_file.clone());
    peer.store
        .write_blocking(move |ctx| {
            drafts::save(ctx, &a)?;
            drafts::save(ctx, &draft(chat, "Second"))?;
            drafts::save(ctx, &b)
        })
        .unwrap();
    assert_eq!(
        peer.store.read(drafts::list).unwrap(),
        [draft(chat, "Second"), with_file]
    );
    peer.store
        .write_blocking(move |ctx| {
            drafts::save(ctx, &draft(chat, " \n"))?;
            drafts::save(ctx, &draft(general, ""))
        })
        .unwrap();
    assert!(peer.store.read(drafts::list).unwrap().is_empty());
}

#[test]
fn a_deleted_projects_draft_goes_and_stays_gone() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Trip"))
        .unwrap()
        .id;
    let place = Place::NewChat(project);
    peer.store
        .write_blocking(move |ctx| {
            drafts::save(ctx, &draft(place, "Pack"))?;
            ctx.delete_project(project)
        })
        .unwrap();
    assert!(peer.store.read(drafts::list).unwrap().is_empty());
    // A save that was on its way.
    peer.store
        .write_blocking(move |ctx| drafts::save(ctx, &draft(place, "Pack")))
        .unwrap();
    assert!(peer.store.read(drafts::list).unwrap().is_empty());
}

#[test]
fn a_draft_doesnt_print_its_text() {
    let printed = format!("{:?}", draft(Place::NewChat(ProjectId::GENERAL), "secret"));
    assert!(!printed.contains("secret"));
}

/// A copy of the chat is still here (a tombstone on another line of owners
/// doesn't bury it), so the user can still open it with its draft.
#[test]
fn a_chat_here_as_a_copy_keeps_its_draft_despite_a_tombstone() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    let place = Place::Chat(chat);
    peer.store
        .write_blocking(move |ctx| {
            let id = chat.as_bytes().as_slice();
            ctx.conn().execute(
                "INSERT INTO mirrors (id, owner, owner_name, hops, project, agent, title, \
                 status, mode, created_ms, updated_ms, cert, sig) \
                 VALUES (?1, 'a', 'A', 0, x'00', 'claude', 'Copy', 'idle', 'auto', 0, 0, x'', x'')",
                [id],
            )?;
            ctx.conn().execute(
                "INSERT INTO chat_tombstones (id, owner, hops, deleted_ms) VALUES (?1, 'b', 0, 1)",
                [id],
            )?;
            assert!(drafts::save(ctx, &draft(place, "Kept"))?);
            assert!(!drafts::any_gone(ctx.conn())?);
            drafts::prune(ctx)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        peer.store.read(drafts::list).unwrap(),
        [draft(place, "Kept")]
    );
    peer.store
        .write_blocking(move |ctx| {
            aitvaras_store::mirrors::drop_mirror(ctx, chat)?;
            drafts::prune(ctx)?;
            Ok(())
        })
        .unwrap();
    assert!(peer.store.read(drafts::list).unwrap().is_empty());
}

/// A new subchat's message stands beside its parent's own, and goes with it.
#[test]
fn a_new_subchats_draft_goes_with_its_parent() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let parent = ChatId::new(peer.ids.as_ref());
    let new = aitvaras_store::chats::NewChat::by_user(parent, ProjectId::GENERAL, "pi", "Chat");
    let (own, sub) = (Place::Chat(parent), Place::NewSubchat(parent));
    peer.store
        .write_blocking(move |ctx| {
            aitvaras_store::chats::create(ctx, &new)?;
            drafts::save(ctx, &draft(own, "Own"))?;
            drafts::save(ctx, &draft(sub, "Sub"))
        })
        .unwrap();
    assert_eq!(
        peer.store.read(drafts::list).unwrap(),
        [draft(own, "Own"), draft(sub, "Sub")]
    );
    let kept = peer
        .store
        .write_blocking(move |ctx| {
            aitvaras_store::mirrors::delete_own(ctx, parent)?;
            // A save that was on its way.
            drafts::save(ctx, &draft(sub, "Sub"))
        })
        .unwrap();
    assert!(!kept);
    assert!(peer.store.read(drafts::list).unwrap().is_empty());
}

/// A draft's row: kind, id, text, files, time and pick.
type Stored = (String, Vec<u8>, String, String, i64, Option<String>);

/// Filled drafts go through the rebuild unchanged.
#[test]
fn filled_drafts_survive_the_rebuild() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    aitvaras_store::migrate_to(&mut conn, 42).unwrap();
    conn.execute_batch(
        "INSERT INTO drafts (kind, id, text, attachments, updated_ms, pick) VALUES \
         ('chat', x'00000000000000000000000000000001', 'one', '[\"a\"]', 5, NULL), \
         ('project', x'00000000000000000000000000000002', 'two', '[]', 6, '{\"p\":1}')",
    )
    .unwrap();
    let all = |conn: &rusqlite::Connection| -> Vec<Stored> {
        conn.prepare("SELECT kind, id, text, attachments, updated_ms, pick FROM drafts ORDER BY id")
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let before = all(&conn);
    aitvaras_store::migrate_to(&mut conn, 43).unwrap();
    assert_eq!(before.len(), 2);
    assert_eq!(all(&conn), before);
    let ok: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ok, "ok");
}
