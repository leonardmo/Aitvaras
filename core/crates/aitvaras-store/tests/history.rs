#![allow(clippy::unwrap_used)]
mod common;
use aitvaras_model::{ChatId, ProjectId, settings::id};
use aitvaras_store::{
    chats::{self, NewChat},
    history, mirrors,
};
use serde_json::json;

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
            .read(|conn| history::search(conn, project, false, false, q, ""))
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
                history::search(c, project, false, false, "", "src/auth.rs")?[0].file_matches,
                1
            );
            assert!(history::read(c, project, false, true, other, 1, 0)?.is_none());
            assert!(history::search(c, ProjectId::GENERAL, false, true, "", "").is_err());
            let page = history::read(c, project, false, false, chat, 1, 0)?.unwrap();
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
                history::search(c, project, false, true, "updated", "")?.len(),
                1
            );
            assert_eq!(
                history::search(c, ProjectId::GENERAL, false, false, "", "")?.len(),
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
            assert!(history::search(c, project, false, true, "updated", "")?.is_empty());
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
            let first = history::read(c, project, false, false, chat, 1, 0)?.unwrap();
            let (seq, offset) = first.next.unwrap();
            let second = history::read(c, project, false, false, chat, seq, offset)?.unwrap();
            assert_eq!(
                first.entries[0].text.clone() + &second.entries[0].text,
                text
            );
            assert!(second.next.is_none());
            assert!(history::read(c, project, false, false, chat, 1, 2).is_err());
            Ok(())
        })
        .unwrap();
}
