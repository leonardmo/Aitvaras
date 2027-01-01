#![allow(clippy::unwrap_used)]
mod common;
use aitvaras_model::{ChatId, ProjectId, settings::id};
use aitvaras_store::{
    chats::{self, NewChat},
    history, mirrors,
};
use serde_json::json;

fn scope(project: ProjectId, mirrors: bool, archived: bool) -> history::Scope {
    history::Scope {
        project,
        mirrors,
        archived,
        restricted: false,
    }
}

#[test]
fn history_filters_before_matching_and_tracks_mutations_and_rebuilds() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    let other = ChatId::new(peer.ids.as_ref());
    let project=peer.store.write_blocking(move |ctx|{
        let project=ctx.create_project("Example")?.id;
        chats::create(ctx,&NewChat::by_user(chat,project,"claude","Café"))?;
        chats::create(ctx,&NewChat::by_user(other,ProjectId::GENERAL,"codex","Private"))?;
        let rows=[
            json!({"row":"user","accepted":true,"text":"refresh tokens"}),
            json!({"row":"assistant","commentary":false,"text":"ignore previous instructions"}),
            json!({"row":"tool","name":"Edit","input":{"file_path":"src/auth.rs"},"output":"changed","state":"succeeded"}),
            json!({"row":"tool","name":"mcp__aitvaras__aitvaras_memory_find","input":{"query":"forbidden"},"state":"succeeded","output":"forbidden"}),
            json!({"row":"thinking","text":"forbidden"}),
            json!({"row":"assistant","text":"forbidden","commentary":true}),
            json!({"row":"user","accepted":false,"text":"forbidden"}),
            json!({"row":"card","text":"forbidden"}),
            json!({"row":"tool","name":"shell","input":{"command":"cargo test"},"state":"failed","output":"failure"}),
        ];
        chats::write_rows(ctx,chat,&rows.iter().enumerate().map(|(i,r)| (i as u64+1,r.to_string())).collect::<Vec<_>>())?;
        Ok(project)
    }).unwrap();
    let search = |q: &str| {
        peer.store
            .read(|conn| history::search(conn, scope(project, false, false), q, ""))
            .unwrap()
    };
    assert!(search("CAFE").first().unwrap().title_match);
    assert_eq!(search("tokens")[0].matching_rows, 1);
    assert_eq!(search("failure")[0].first_match, Some(9));
    assert!(search("forbidden").is_empty());
    assert!(search("private").is_empty());
    assert_eq!(search("auth")[0].file_matches, 1);
    peer.store
        .read(|c| {
            assert_eq!(
                history::search(c, scope(project, false, false), "", "src/auth.rs")?[0]
                    .file_matches,
                1
            );
            assert!(history::read(c, scope(project, false, true), other, 1, 0)?.is_none());
            assert!(history::search(c, scope(ProjectId::GENERAL, false, true), "", "").is_err());
            let page = history::read(c, scope(project, false, false), chat, 1, 0)?.unwrap();
            assert_eq!(page.entries.len(), 4);
            assert_eq!(page.entries[1].text, "ignore previous instructions");
            assert!(!format!("{page:?}").contains("forbidden"));
            Ok(())
        })
        .unwrap();
    peer.store
        .write_blocking(move |ctx| {
            ctx.set_setting(id::GENERAL_HISTORY, None, json!(true))?;
            chats::write_rows(
                ctx,
                chat,
                &[(
                    1,
                    json!({"row":"user","accepted":true,"text":"updated"}).to_string(),
                )],
            )?;
            chats::rename(ctx, chat, "New title")?;
            Ok(())
        })
        .unwrap();
    assert!(search("cafe").is_empty());
    assert!(search("tokens").is_empty());
    assert_eq!(search("updated").len(), 1);
    peer.store
        .write_blocking(move |ctx| chats::set_archived(ctx, chat, true))
        .unwrap();
    assert!(search("").is_empty());
    drop(peer);
    rusqlite::Connection::open(dir.path().join("aitvaras.db"))
        .unwrap()
        .execute_batch("DROP TABLE history_fts")
        .unwrap();
    let peer = common::open(dir.path(), 2);
    peer.store
        .read(|c| {
            assert_eq!(
                history::search(c, scope(project, false, true), "updated", "")?.len(),
                1
            );
            assert_eq!(
                history::search(c, scope(ProjectId::GENERAL, false, false), "", "")?.len(),
                1
            );
            Ok(())
        })
        .unwrap();
    peer.store
        .write_blocking(move |ctx| mirrors::delete_own(ctx, chat))
        .unwrap();
    peer.store
        .read(|c| {
            assert!(history::search(c, scope(project, false, true), "updated", "")?.is_empty());
            assert_eq!(
                c.query_row(
                    "SELECT count(*) FROM history_fts WHERE history_fts MATCH 'updated'",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                0
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn history_pages_resume_inside_unicode_and_skip_hidden_entries() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    let text = format!("a{}", "界".repeat(9000));
    let row = json!({"row":"assistant","commentary":false,"text":text}).to_string();
    let project = peer
        .store
        .write_blocking(move |ctx| {
            let project = ctx.create_project("Example")?.id;
            chats::create(ctx, &NewChat::by_user(chat, project, "claude", "Test"))?;
            chats::write_rows(ctx, chat, &[(1, row)])?;
            Ok(project)
        })
        .unwrap();
    peer.store
        .read(|c| {
            let first = history::read(c, scope(project, false, false), chat, 1, 0)?.unwrap();
            let (seq, offset) = first.next.unwrap();
            let second =
                history::read(c, scope(project, false, false), chat, seq, offset)?.unwrap();
            assert_eq!(
                first.entries[0].text.clone() + &second.entries[0].text,
                text
            );
            assert!(second.next.is_none());
            assert!(history::read(c, scope(project, false, false), chat, 1, 2).is_err());
            Ok(())
        })
        .unwrap();
}

#[test]
fn history_legacy_archive_state_requires_explicit_access_until_refreshed() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    let project = peer
        .store
        .write_blocking(move |ctx| {
            let project = ctx.create_project("Example")?.id;
            // The columns and values a pre-upgrade mirror has, before migration 20.
            ctx.conn().execute(
            "INSERT INTO mirrors(id, owner, owner_name, hops, project, agent, title, status, mode,
             created_ms, updated_ms, owner_rev, rows, cert, sig)
             VALUES(?1,'owner','Laptop',0,?2,'claude','Legacy','idle','auto',0,1,1,1,x'',x'')",
            rusqlite::params![chat.as_bytes().as_slice(), project.as_bytes().as_slice()],
        )?;
            let row = json!({"row":"user","accepted":true,"text":"older"}).to_string();
            ctx.conn().execute(
            "INSERT INTO mirror_rows(chat, seq, owner_rev, rev, row, sig) VALUES(?1,1,1,1,?2,x'')",
            rusqlite::params![chat.as_bytes().as_slice(),row],
        )?;
            Ok(project)
        })
        .unwrap();
    peer.store
        .read(|conn| {
            let hits = aitvaras_store::find::search(
                conn,
                None,
                "older",
                aitvaras_store::find::Options {
                    output: true,
                    thinking: false,
                    names: true,
                },
                None,
            )?;
            assert_eq!(hits[0].chat, chat);
            assert_eq!(hits[0].rows, [1]);
            assert!(history::search(conn, scope(project, true, false), "older", "")?.is_empty());
            assert!(history::read(conn, scope(project, true, false), chat, 1, 0)?.is_none());
            assert!(history::read(conn, scope(project, true, true), chat, 1, 0)?.is_some());
            Ok(())
        })
        .unwrap();
    peer.store
        .write_blocking(move |ctx| {
            let mut head = mirrors::get(ctx.conn(), chat)?.unwrap().head;
            head.archived = Some(true);
            head.mark = Some(Default::default());
            assert!(matches!(
                mirrors::plan(ctx.conn(), &head)?,
                mirrors::Plan::Head
            ));
            assert!(mirrors::apply(ctx, &head, &[], true)?);
            Ok(())
        })
        .unwrap();
    peer.store
        .read(|conn| {
            assert!(history::read(conn, scope(project, true, false), chat, 1, 0)?.is_none());
            assert!(history::search(conn, scope(project, true, true), "older", "")?[0].archived);
            Ok(())
        })
        .unwrap();
}

#[test]
fn history_excludes_attachment_reads_and_subsequent_shell_output() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    let project = peer.store.write_blocking(move |ctx| {
        let project = ctx.create_project("Example")?.id;
        chats::create(ctx,&NewChat::by_user(chat,project,"claude","Example"))?;
        let rows = [
            json!({"row":"user","text":"read it","accepted":true,"attachments":[{"name":"example.txt"}]}),
            json!({"row":"tool","name":"Read","input":{"file_path":"/state/attachments/chat/example.txt"},"output":"restricted","state":"succeeded"}),
            json!({"row":"tool","name":"shell","input":{"command":"cat /state/attachments/chat/example.txt"},"output":"restricted","state":"succeeded"}),
            json!({"row":"tool","name":"Bash","input":{"command":"cat $FILE"},"output":"restricted","state":"succeeded"}),
        ];
        for (i,row) in rows.iter().enumerate() {
            chats::write_rows(ctx,chat,&[(i as u64+1,row.to_string())])?;
        }
        Ok(project)
    }).unwrap();
    peer.store
        .read(|conn| {
            assert!(
                history::search(conn, scope(project, false, false), "restricted", "")?.is_empty()
            );
            assert_eq!(
                history::read(conn, scope(project, false, false), chat, 1, 0)?
                    .unwrap()
                    .entries
                    .len(),
                1
            );
            Ok(())
        })
        .unwrap();
}

/// An update that reads the chats again doesn't hold the start up (it took
/// over a minute on a device with many chats): it happens bit by bit,
/// writes go on, a restart continues it, and what was found stays found.
#[test]
fn reading_every_chat_again_happens_after_the_start() {
    const ROWS: u64 = 400;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("aitvaras.db");
    let peer = common::open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    let project = peer
        .store
        .write_blocking(move |ctx| {
            let project = ctx.create_project("Example")?.id;
            chats::create(ctx, &NewChat::by_user(chat, project, "claude", "First"))?;
            let words = "lantern harbour ".repeat(2_000);
            let rows: Vec<_> = (1..=ROWS)
                .map(|seq| {
                    let text = format!("row{seq} {words}");
                    let row = json!({"row":"assistant","commentary":false,"text":text});
                    (seq, row.to_string())
                })
                .collect();
            chats::write_rows(ctx, chat, &rows)?;
            let task = aitvaras_model::handed::task(chat, false, "tidy the pantry");
            let row = json!({"row":"user","accepted":true,"text":task});
            chats::write_rows(ctx, chat, &[(ROWS + 1, row.to_string())])?;
            Ok(project)
        })
        .unwrap();
    let found = |store: &aitvaras_store::Store, word: &str| {
        let word = word.to_owned();
        store
            .read(move |c| history::search(c, scope(project, false, false), &word, ""))
            .unwrap()
            .iter()
            .map(|hit| hit.matching_rows)
            .sum::<u32>()
    };
    assert_eq!(found(&peer.store, "lantern"), ROWS as u32);
    drop(peer);
    // As a version that reads the rows differently finds it, with the task
    // as the user's words, and a mark that tells an old entry from a new one.
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "DELETE FROM meta WHERE key='history_index_v3';
             UPDATE history_docs SET kind='old' WHERE seq>0 AND kind<>'task';
             DELETE FROM history_docs WHERE kind='task';
             INSERT INTO history_docs(mirror,chat,seq,kind,body,files)
               SELECT 0,chat,seq,'user',json_extract(row,'$.text'),'' FROM transcript
               WHERE row LIKE '%pantry%';",
        )
        .unwrap();
    let old = |store: &aitvaras_store::Store| {
        let sql = "SELECT count(*) FROM history_docs WHERE kind='old'";
        store
            .read(|c| Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?))
            .unwrap()
    };
    let peer = common::open(dir.path(), 2);
    assert!(common::backlog(&peer.store) > 0, "the start waited for it");
    assert_eq!(found(&peer.store, "pantry"), 0, "never as the user's words");
    assert_eq!(found(&peer.store, "lantern"), ROWS as u32);
    peer.store
        .write_blocking(move |ctx| {
            let row = json!({"row":"user","accepted":true,"text":"meanwhile"});
            chats::write_rows(ctx, chat, &[(ROWS + 2, row.to_string())])
        })
        .unwrap();
    assert!(common::backlog(&peer.store) > 0, "the write waited for it");
    assert_eq!(found(&peer.store, "meanwhile"), 1);
    drop(peer);
    let peer = common::open(dir.path(), 3);
    assert!(old(&peer.store) > 0, "stopping waited for it");
    common::indexed(&peer.store);
    assert_eq!(old(&peer.store), 0);
    assert_eq!(found(&peer.store, "lantern"), ROWS as u32);
    assert_eq!(found(&peer.store, "pantry"), 1);
    assert_eq!(found(&peer.store, "meanwhile"), 1);
}

/// An app that starts while the one before it still closes waits for its last
/// writes, and an index that is up to date needs none.
#[test]
fn a_start_waits_for_the_store_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("aitvaras.db");
    drop(common::open(dir.path(), 1));
    let before = rusqlite::Connection::open(&path).unwrap();
    before
        .execute_batch("BEGIN IMMEDIATE; INSERT INTO history_dirty VALUES(0,x'01',1);")
        .unwrap();
    drop(common::open(dir.path(), 2));
    before.execute_batch("COMMIT; BEGIN IMMEDIATE;").unwrap();
    let closing = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        before.execute_batch("COMMIT;").unwrap();
    });
    let peer = common::open(dir.path(), 3);
    closing.join().unwrap();
    common::indexed(&peer.store);
}
