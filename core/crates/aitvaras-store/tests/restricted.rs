//! The mark on restricted chats and the one check around it
//! (local-models.md, "Restricted chats").
#![allow(clippy::unwrap_used)]
mod common;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::history::{self, Scope};
use aitvaras_store::mirrors::{self, Head, MirrorRow, Plan};
use aitvaras_store::restricted::{self, Access, HIDDEN_TITLE, Mark, Reach};
use aitvaras_store::{Store, StoreError};
use serde_json::json;

const LOCAL: Reach = Reach {
    local: true,
    web: false,
};
const CLOUD: Reach = Reach {
    local: false,
    web: false,
};
const WEB: Reach = Reach {
    local: true,
    web: true,
};

fn new_chat(store: &Store, title: &'static str, text: &'static str) -> ChatId {
    let chat = ChatId::new(store.ids().as_ref());
    store
        .write_blocking(move |ctx| {
            chats::create(
                ctx,
                &NewChat::by_user(chat, ProjectId::GENERAL, "pi", title),
            )?;
            let row = json!({"row":"user","accepted":true,"text":text});
            chats::write_rows(ctx, chat, &[(1, row.to_string())])
        })
        .unwrap();
    chat
}

fn mark(store: &Store, chat: ChatId) -> Mark {
    store.read(|conn| restricted::mark(conn, chat)).unwrap()
}

fn answer(store: &Store, chat: ChatId, yes: Option<bool>) {
    store
        .write_blocking(move |ctx| {
            ctx.conn().execute(
                "UPDATE chats SET web_answer = ?2 WHERE id = ?1",
                rusqlite::params![chat.as_bytes().as_slice(), yes],
            )?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn the_first_answer_holds_and_lifting_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let chat = new_chat(&store, "Clinic", "the blood results");
    let write = |yes: bool| {
        store
            .write_blocking(move |ctx| restricted::answer(ctx, chat, yes))
            .unwrap();
    };
    store
        .write_blocking(move |ctx| restricted::restrict(ctx, chat))
        .unwrap();
    for later in [false, true] {
        write(later);
        assert_eq!(mark(&store, chat).web, Some(false));
    }
    store
        .write_blocking(move |ctx| restricted::lift(ctx, chat))
        .unwrap();
    let lifted = Mark {
        restricted: false,
        web: Some(false),
    };
    assert_eq!(mark(&store, chat), lifted);
}

#[test]
fn only_a_local_model_without_web_or_with_the_users_yes_gets_text() {
    for restricted in [false, true] {
        for (local, web, said, expected) in [
            (false, false, None, Access::Never),
            (false, true, Some(true), Access::Never),
            (true, false, None, Access::Open),
            // The No holds, also once web access is off.
            (true, false, Some(false), Access::Refused),
            (true, true, Some(false), Access::Refused),
            (true, true, None, Access::Ask),
            (true, true, Some(true), Access::Open),
        ] {
            let mark = Mark {
                restricted,
                web: said,
            };
            assert_eq!(restricted::access(mark, Reach { local, web }), expected);
        }
    }
    assert!(restricted::may_run(Mark::UNKNOWN, false).is_err());
    assert!(restricted::may_run(Mark::UNKNOWN, true).is_ok());
    assert!(restricted::may_run(Mark::default(), false).is_ok());
}

#[test]
fn text_passes_only_after_the_chat_that_gets_it_is_restricted() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let to = new_chat(&store, "Target", "hello");
    let pass = |restricted, reach| {
        store.write_blocking(move |ctx| restricted::pass(ctx, restricted, to, reach))
    };
    pass(false, CLOUD).unwrap();
    assert_eq!(mark(&store, to), Mark::default());
    assert!(matches!(pass(true, CLOUD), Err(StoreError::Refused(_))));
    assert!(matches!(pass(true, WEB), Err(StoreError::Refused(_))));
    answer(&store, to, Some(false));
    assert!(matches!(pass(true, WEB), Err(StoreError::Refused(_))));
    assert!(!mark(&store, to).restricted, "refused, so it got nothing");

    let before = store
        .read(|conn| chats::get(conn, to))
        .unwrap()
        .unwrap()
        .updated_ms;
    assert!(pass(true, LOCAL).is_err(), "the no holds without the web");
    answer(&store, to, Some(true));
    pass(true, WEB).unwrap();
    assert_eq!(
        mark(&store, to),
        Mark {
            restricted: true,
            web: Some(true)
        }
    );
    let after = store.read(|conn| chats::get(conn, to)).unwrap().unwrap();
    assert!(after.updated_ms > before, "or no mirror picks the mark up");
    assert!(after.mark.restricted);
}

fn scope(restricted: bool) -> Scope {
    Scope {
        project: ProjectId::GENERAL,
        mirrors: true,
        archived: false,
        restricted,
    }
}

#[test]
fn history_hides_a_restricted_chats_text_title_and_matches() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let secret = new_chat(&store, "Clinic letter", "blood results");
    let plain = new_chat(&store, "Garden", "blood oranges");
    store
        .write_blocking(move |ctx| restricted::restrict(ctx, secret))
        .unwrap();
    // General's history is off until the user allows it.
    store
        .write_blocking(|ctx| {
            ctx.set_setting(
                aitvaras_model::settings::id::GENERAL_HISTORY,
                None,
                json!(true),
            )?;
            Ok(())
        })
        .unwrap();
    store
        .read(|conn| {
            let hits = history::search(conn, scope(false), "blood", "")?;
            assert_eq!(hits.iter().map(|h| h.chat).collect::<Vec<_>>(), [plain]);
            assert!(history::search(conn, scope(false), "clinic", "")?.is_empty());

            let list = history::search(conn, scope(false), "", "")?;
            assert_eq!(list.len(), 2);
            let hidden = list.iter().find(|h| h.chat == secret).unwrap();
            assert_eq!(hidden.title, HIDDEN_TITLE);
            assert_eq!((&*hidden.agent, &*hidden.status), ("", ""));

            let page = history::read(conn, scope(false), secret, 1, 0)?.unwrap();
            assert_eq!(page.title, HIDDEN_TITLE);
            assert!(page.entries.is_empty() && !page.restricted);

            // Someone who may read it is told what it is.
            let hits = history::search(conn, scope(true), "blood", "")?;
            assert_eq!(hits.len(), 2);
            for hit in hits {
                assert_eq!(hit.restricted, hit.chat == secret);
            }
            let page = history::read(conn, scope(true), secret, 1, 0)?.unwrap();
            assert!(page.restricted);
            assert_eq!(page.entries[0].text, "blood results");
            Ok(())
        })
        .unwrap();
}

fn head(chat: ChatId, updated_ms: u64, rev: u64, mark: Option<Mark>) -> Head {
    Head {
        archived: Some(false),
        archive_sig: None,
        mark,
        mark_sig: None,
        parent: None,
        parent_sig: None,
        chat,
        owner: "ab".repeat(32),
        owner_name: "Laptop".into(),
        hops: 0,
        project: ProjectId::GENERAL,
        agent: "pi".into(),
        title: "Clinic letter".into(),
        status: chats::ChatStatus::Idle,
        mode: aitvaras_model::Mode::Ask,
        created_ms: 1,
        updated_ms,
        rev,
        rows: 1,
        branch: None,
        continued_from: None,
        proof: Default::default(),
    }
}

/// A copy never has text from after the mark while it says there is none.
#[test]
fn a_mirror_takes_the_mark_no_later_than_the_text() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let chat = ChatId::new(store.ids().as_ref());
    let mark = Mark {
        restricted: true,
        web: Some(true),
    };
    let restricted = Some(mark);
    let first = head(chat, 1, 1, Some(Mark::default()));
    store
        .write_blocking(move |ctx| {
            let row = MirrorRow {
                seq: 1,
                owner_rev: 1,
                json: json!({"row":"user","accepted":true,"text":"hello"}).to_string(),
                sig: Vec::new(),
            };
            mirrors::apply(ctx, &first, &[row], true)
        })
        .unwrap();
    store
        .read(|conn| {
            let plan = |head| mirrors::plan(conn, &head);
            let same = Some(Mark::default());
            assert_eq!(plan(head(chat, 2, 2, same))?, Plan::Rows { since: 1 });
            assert_eq!(plan(head(chat, 2, 2, restricted))?, Plan::Rows { since: 0 });
            assert_eq!(plan(head(chat, 2, 1, restricted))?, Plan::Head);
            Ok(())
        })
        .unwrap();
    let marked = head(chat, 2, 1, restricted);
    store
        .write_blocking(move |ctx| mirrors::apply(ctx, &marked, &[], true))
        .unwrap();
    let held = store
        .read(|conn| mirrors::get(conn, chat))
        .unwrap()
        .unwrap();
    assert_eq!(held.head.mark, restricted);
    assert_eq!(held.record().mark, mark);

    // Its owner didn't say: restricted.
    let unknown = ChatId::new(store.ids().as_ref());
    let mut quiet = head(unknown, 1, 0, None);
    quiet.rows = 0;
    store
        .write_blocking(move |ctx| mirrors::apply(ctx, &quiet, &[], true))
        .unwrap();
    let held = store
        .read(|conn| mirrors::get(conn, unknown))
        .unwrap()
        .unwrap();
    assert_eq!(held.mark(), Mark::UNKNOWN);

    // From before the update: not restricted, and later text comes only with
    // the head that says what it is.
    store
        .write_blocking(|ctx| {
            ctx.conn().execute(
                "UPDATE mirrors SET before_marks = 1, restricted = NULL, web_answer = NULL",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    store
        .read(|conn| {
            assert_eq!(mirrors::get(conn, chat)?.unwrap().mark(), Mark::default());
            let plan = mirrors::plan(conn, &head(chat, 3, 2, None))?;
            assert_eq!(plan, Plan::Rows { since: 0 });
            Ok(())
        })
        .unwrap();
    // That head ends it, also when it says nothing.
    let later = head(chat, 3, 1, None);
    store
        .write_blocking(move |ctx| mirrors::apply(ctx, &later, &[], true))
        .unwrap();
    let held = store.read(|conn| mirrors::get(conn, chat)).unwrap();
    assert!(held.unwrap().unsaid());
}

/// The update gives copies made before it no mark of its own, which would have
/// no signature and make the copy count as forged. It notes that they can't be
/// restricted.
#[test]
fn copies_from_before_the_mark_are_noted_as_such() {
    let at = aitvaras_store::MIGRATIONS
        .iter()
        .position(|(name, _)| *name == "0040_restricted_chats")
        .unwrap() as u32;
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    aitvaras_store::migrate_to(&mut conn, at).unwrap();
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('mirrors') WHERE \"notnull\" OR pk")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys = OFF; INSERT INTO mirrors ({}) VALUES ({})",
        columns.join(", "),
        vec!["1"; columns.len()].join(", ")
    ))
    .unwrap();
    aitvaras_store::migrate_to(&mut conn, at + 1).unwrap();
    let mark: (Option<bool>, Option<Vec<u8>>, bool) = conn
        .query_row(
            "SELECT restricted, mark_sig, before_marks FROM mirrors",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(mark, (None, None, true));
}

/// "Your answer holds for this chat": a subchat asks for its own yes.
#[test]
fn a_subchat_gets_the_restriction_and_never_the_yes() {
    let mark = |restricted, web| Mark { restricted, web };
    for (parent, child) in [
        (mark(true, Some(true)), mark(true, None)),
        (mark(true, Some(false)), mark(true, Some(false))),
        (mark(true, None), mark(true, None)),
        (mark(false, Some(true)), mark(false, None)),
    ] {
        assert_eq!(parent.for_subchat(), child);
    }
}
