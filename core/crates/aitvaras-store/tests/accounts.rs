//! The agents set up on a device and their accounts (#344).

#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_store::{StoreError, accounts, agent_models, migrate_to};
use rusqlite::Connection;

fn ids(conn: &Connection) -> Vec<String> {
    accounts::active(conn)
        .unwrap()
        .into_iter()
        .map(|a| a.id)
        .collect()
}

#[test]
fn a_new_database_has_no_agents_and_one_in_use_keeps_its_own() {
    let mut fresh = Connection::open_in_memory().unwrap();
    migrate_to(&mut fresh, 30).unwrap();
    assert!(accounts::unchecked(&fresh).unwrap().is_empty());
    assert!(ids(&fresh).is_empty());

    let mut used = Connection::open_in_memory().unwrap();
    migrate_to(&mut used, 29).unwrap();
    let columns: Vec<(String, String, bool)> = used
        .prepare("SELECT name, type, \"notnull\" FROM pragma_table_info('registers')")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let names: Vec<&str> = columns.iter().map(|c| c.0.as_str()).collect();
    let values: Vec<&str> = columns
        .iter()
        .map(|c| match c.1.as_str() {
            "BLOB" => "x'00000000000000000000000000000001'",
            "INTEGER" => "1",
            _ => "'\"x\"'",
        })
        .collect();
    used.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    used.execute(
        &format!(
            "INSERT INTO registers ({}) VALUES ({})",
            names.join(", "),
            values.join(", ")
        ),
        [],
    )
    .unwrap();
    migrate_to(&mut used, 30).unwrap();
    assert_eq!(accounts::unchecked(&used).unwrap(), ["claude", "codex"]);
    // Not offered before their CLIs were looked for.
    assert!(ids(&used).is_empty());
    assert!(accounts::get(&used, "claude").unwrap().is_none());
}

#[tokio::test]
async fn an_id_never_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let store = &peer.store;
    let first = store
        .write(|ctx| accounts::add(ctx, "claude", "", "aaaa1111"))
        .await
        .unwrap();
    assert_eq!(first.id, "claude");
    let second = store
        .write(|ctx| accounts::add(ctx, "claude", " Work ", "bbbb2222"))
        .await
        .unwrap();
    assert_eq!(
        (second.id.as_str(), second.name.as_str()),
        ("claude@bbbb2222", "Work")
    );
    store
        .write(|ctx| accounts::rename(ctx, "claude@bbbb2222", "Office"))
        .await
        .unwrap();
    store
        .write(|ctx| accounts::remove(ctx, "claude"))
        .await
        .unwrap();
    // The default home's id stays the removed account's.
    let third = store
        .write(|ctx| accounts::add(ctx, "claude", "", "cccc3333"))
        .await
        .unwrap();
    assert_eq!(third.id, "claude@cccc3333");
    store
        .read(|conn| {
            let removed = accounts::get(conn, "claude")?.unwrap();
            assert!(removed.removed);
            assert_eq!(accounts::get(conn, &second.id)?.unwrap().name, "Office");
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn names_and_ids_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let store = &peer.store;
    store
        .write(|ctx| accounts::add(ctx, "codex", "Work", "a1"))
        .await
        .unwrap();
    for (kind, name, own) in [
        ("codex", " work ", "b2"),
        ("codex", "new\nline", "b2"),
        ("codex", "x", "../escape"),
        ("codex", "x", ""),
        ("co/dex", "x", "b2"),
    ] {
        let result = store
            .write(move |ctx| accounts::add(ctx, kind, name, own))
            .await;
        assert!(
            matches!(result, Err(StoreError::Refused(_))),
            "{kind} {name:?} {own}"
        );
    }
    let long = "x".repeat(accounts::MAX_NAME + 1);
    assert!(
        store
            .write(move |ctx| accounts::add(ctx, "codex", &long, "b2"))
            .await
            .is_err()
    );
    // The same name for another agent is fine.
    store
        .write(|ctx| accounts::add(ctx, "claude", "Work", "b2"))
        .await
        .unwrap();
    assert!(
        store
            .write(|ctx| accounts::remove(ctx, "nobody"))
            .await
            .is_err()
    );
    assert!(
        store
            .write(|ctx| accounts::rename(ctx, "nobody", "x"))
            .await
            .is_err()
    );
    assert_eq!(accounts::split("claude@a1"), Some(("claude", Some("a1"))));
    for bad in [
        "",
        "@a1",
        "claude@",
        "claude@a/b",
        "claude@a@b",
        "Claude",
        "claude@..",
    ] {
        assert_eq!(accounts::split(bad), None, "{bad}");
    }
}

/// A project remembers the account last used there, on this device only:
/// the synced setting never names one, and a removed account is
/// forgotten, its agent only with the last account.
#[tokio::test]
async fn a_project_remembers_an_account_until_it_is_removed() {
    use aitvaras_model::ProjectId;
    use aitvaras_store::settings;
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let store = &peer.store;
    store
        .write(|ctx| {
            ctx.ensure_general()?;
            accounts::add(ctx, "codex", "", "a1")?;
            accounts::add(ctx, "codex", "Work", "b2")?;
            ctx.remember_choice(ProjectId::GENERAL, "chats.agent", "codex@b2")
        })
        .await
        .unwrap();
    let agent = || {
        store
            .read(|conn| settings::new_chat_defaults(conn, ProjectId::GENERAL))
            .unwrap()
            .agent
    };
    assert_eq!(agent(), "codex@b2");
    for bad in ["other@b2", "codex@../x", "codex@"] {
        assert!(
            store
                .write(move |ctx| ctx.remember_choice(ProjectId::GENERAL, "chats.agent", bad))
                .await
                .is_err(),
            "{bad}"
        );
    }
    let def = aitvaras_model::settings::find("chats.agent").unwrap();
    assert!(!def.accepts(&serde_json::json!("codex@b2")));
    store
        .write(|ctx| accounts::remove(ctx, "codex@b2"))
        .await
        .unwrap();
    assert_eq!(agent(), "codex", "the same agent's other account");
    store
        .write(|ctx| accounts::remove(ctx, "codex"))
        .await
        .unwrap();
    assert_eq!(agent(), "claude");
}

/// The user's chat on an added account makes the project's next one start with
/// it, its model and effort, also after a restart; one Aitvaras starts, or on
/// an agent this version doesn't know, doesn't.
#[tokio::test]
async fn a_chat_on_an_added_account_is_the_projects_last_choice() {
    use aitvaras_model::{ChatId, ProjectId};
    use aitvaras_store::{chats, settings};
    let dir = tempfile::tempdir().unwrap();
    let start = |agent: &'static str, by_user: bool, n: u128| {
        let id = ChatId(uuid::Uuid::from_u128(n));
        let mut chat = chats::NewChat::by_user(id, ProjectId::GENERAL, agent, "Plans");
        chat.user_started = by_user;
        chat.model = format!("model-{n}");
        chat.effort = "high".into();
        chat
    };
    let next = |peer: &common::Peer| {
        let next = peer
            .store
            .read(|conn| settings::new_chat_defaults(conn, ProjectId::GENERAL))
            .unwrap();
        (next.agent, next.model, next.effort)
    };
    let used = ("claude@b2".into(), "model-2".into(), "high".into());
    {
        let peer = common::open(dir.path(), 1);
        let chats = [
            start("claude", true, 1),
            start("claude@b2", true, 2),
            start("codex", false, 3),
            start("other@b2", true, 4),
        ];
        peer.store
            .write(move |ctx| {
                ctx.ensure_general()?;
                accounts::add(ctx, "claude", "", "a1")?;
                accounts::add(ctx, "claude", "Work", "b2")?;
                for chat in &chats {
                    chats::create(ctx, chat)?;
                }
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(next(&peer), used);
    }
    let peer = common::open(dir.path(), 2);
    assert_eq!(next(&peer), used, "after a restart");
}

/// A removed account's models go with it, and a read that was still under
/// way doesn't bring them back.
#[tokio::test]
async fn a_removed_account_lists_no_models() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open_migrated(dir.path(), 1);
    let store = &peer.store;
    let main =
        |store: &aitvaras_store::Store| store.read(|conn| accounts::main(conn, "codex")).unwrap();
    assert_eq!(main(store).as_deref(), Some("codex"), "none was set up");
    store
        .write(|ctx| {
            accounts::add(ctx, "codex", "", "a1")?;
            agent_models::save(ctx, "codex", "1", "[1]")?;
            agent_models::failed(ctx, "codex", "no answer", None)?;
            let kept = agent_models::get(ctx.conn(), "codex")?.unwrap();
            assert_eq!(
                (kept.models.as_str(), kept.problem.as_str()),
                ("[1]", "no answer")
            );
            assert!(agent_models::try_again(ctx)?);
            assert!(!agent_models::try_again(ctx)?);
            accounts::remove(ctx, "codex")
        })
        .await
        .unwrap();
    assert_eq!(main(store), None, "all were removed");
    store
        .write(|ctx| {
            agent_models::save(ctx, "codex", "1", "[1]")?;
            agent_models::failed(ctx, "codex", "no answer", None)?;
            accounts::add(ctx, "codex", "Work", "a2").map(|_| ())
        })
        .await
        .unwrap();
    let left = store.read(|conn| agent_models::get(conn, "codex")).unwrap();
    assert_eq!(left, None);
    assert_eq!(main(store).as_deref(), Some("codex@a2"));
}

/// The update drops the lists removed accounts left behind, and only those.
#[test]
fn the_update_drops_removed_accounts_lists() {
    let at = aitvaras_store::MIGRATIONS
        .iter()
        .position(|(name, _)| *name == "0048_account_models")
        .unwrap() as u32;
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    aitvaras_store::migrate_to(&mut conn, at).unwrap();
    conn.execute_batch(
        "INSERT INTO agent_accounts (id, kind, name, state, created_ms) VALUES \
         ('codex', 'codex', '', 'removed', 1), ('codex@a2', 'codex', 'Work', 'active', 2); \
         INSERT INTO agent_models (agent, version, models, updated_ms) VALUES \
         ('codex', '1', '[1]', 1), ('codex@a2', '1', '[2]', 1), ('claude', '1', '[3]', 1);",
    )
    .unwrap();
    aitvaras_store::migrate_to(&mut conn, at + 1).unwrap();
    let left: Vec<(String, String)> = conn
        .prepare("SELECT agent, problem FROM agent_models ORDER BY agent")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let none = String::new;
    assert_eq!(
        left,
        [("claude".into(), none()), ("codex@a2".into(), none())]
    );
}
