#![allow(clippy::unwrap_used)]
mod common;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::{
    chats::{self, NewChat},
    find::{self, Options},
    history, mirrors,
};
use serde_json::json;
use std::time::Instant;

const DEFAULT: Options = Options {
    output: true,
    thinking: false,
    names: true,
};

fn scope(project: ProjectId, mirrors: bool, archived: bool) -> history::Scope {
    history::Scope {
        project,
        mirrors,
        archived,
        restricted: false,
    }
}

#[test]
fn find_scopes_fields_and_rebuilds_from_the_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    let other = ChatId::new(peer.ids.as_ref());
    let project = peer.store.write_blocking(move |ctx| {
        let project=ctx.create_project("Example")?.id;
        chats::create(ctx,&NewChat::by_user(chat,project,"claude","Example"))?;
        chats::create(ctx,&NewChat::by_user(other,ProjectId::GENERAL,"codex","Other"))?;
        chats::write_rows(ctx,other,&[(1,json!({"row":"assistant","text":"cafe"}).to_string())])?;
        let rows = [
            json!({"row":"user","text":"CAFÉ","accepted":true,"attachments":[{"name":"résumé.pdf","id":"hidden"}]}),
            json!({"row":"tool","name":"Read","input":{"path":format!("ginger\nsecondline\x01 {} pasttoken","x".repeat(600))},"output":"folded result","thinking":"ponder","state":"succeeded"}),
            json!({"row":"assistant","text":"another café","commentary":false}),
        ];
        chats::write_rows(ctx,chat,&rows.iter().enumerate().map(|(i,row)|(i as u64+1,row.to_string())).collect::<Vec<_>>())?;
        Ok(project)
    }).unwrap();
    peer.store
        .read(|conn| {
            let run = |q, options| find::search(conn, Some(chat), q, options, Some(2)).unwrap();
            let scoped = run("cafe", DEFAULT);
            assert_eq!(scoped.len(), 1);
            assert_eq!(scoped[0].chat, chat);
            assert_eq!(scoped[0].rows, [1, 3]);
            let all = find::search(conn, None, "café", DEFAULT, None)?;
            assert_eq!(all.len(), 2);
            let hit = all.iter().find(|h| h.chat == chat).unwrap();
            assert_eq!((hit.count, hit.rows.as_slice()), (2, &[1][..]));
            assert!(run("hidden", DEFAULT).is_empty());
            assert!(run("() : \" *", DEFAULT).is_empty());
            assert!(run("ponder", DEFAULT).is_empty());
            assert!(
                run(
                    "ponder",
                    Options {
                        thinking: true,
                        ..DEFAULT
                    }
                )[0]
                .preview
                .contains("ponder")
            );
            assert!(
                run(
                    "folded",
                    Options {
                        output: false,
                        ..DEFAULT
                    }
                )
                .is_empty()
            );
            assert!(
                run(
                    "resume",
                    Options {
                        names: false,
                        ..DEFAULT
                    }
                )
                .is_empty()
            );
            assert_eq!(run("resume pdf", DEFAULT)[0].rows, [1]);
            assert_eq!(run("re\u{301}sume", DEFAULT)[0].rows, [1]);
            assert_eq!(run("secondline", DEFAULT)[0].rows, [2]);
            let preview = &run("pasttoken", DEFAULT)[0].preview;
            assert!(preview.contains("pasttoken"));
            assert!(preview.chars().count() <= 400);
            assert_eq!(
                run(
                    "read ginger",
                    Options {
                        output: false,
                        ..DEFAULT
                    }
                )[0]
                .rows,
                [2]
            );
            assert!(run("folded", DEFAULT)[0].preview.contains("folded result"));
            for term in ["ponder", "folded", "ginger", "resume"] {
                assert!(history::search(conn, scope(project, true, true), term, "")?.is_empty());
            }
            Ok(())
        })
        .unwrap();
    drop(peer);
    rusqlite::Connection::open(dir.path().join("aitvaras.db"))
        .unwrap()
        .execute_batch("DELETE FROM find_docs; DROP TABLE history_fts")
        .unwrap();
    let peer = common::open(dir.path(), 2);
    common::indexed(&peer.store);
    peer.store
        .read(|conn| {
            assert_eq!(
                find::search(conn, Some(chat), "folded", DEFAULT, None)?[0].rows,
                [2]
            );
            Ok(())
        })
        .unwrap();
    peer.store
        .write_blocking(move |ctx| mirrors::delete_own(ctx, chat))
        .unwrap();
    peer.store
        .read(|conn| {
            assert!(find::search(conn, None, "folded", DEFAULT, None)?.is_empty());
            assert_eq!(
                conn.query_row(
                    "SELECT count(*) FROM history_fts WHERE history_fts MATCH 'folded'",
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
fn find_in_unloaded_history_with_large_payloads() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    peer.store.write_blocking(move |ctx|{
        chats::create(ctx,&NewChat::by_user(chat,ProjectId::GENERAL,"codex","Long"))?;
        let mut rows:Vec<_>=(1..=1500).map(|seq| {
            let text = if seq==9 { "early needle" } else { "ordinary" };
            (seq,json!({"row":"assistant","text":text,"commentary":false}).to_string())
        }).collect();
        for index in [12,760,1410] {
            let output=format!("discarded {} visible","界".repeat(800_000));
            rows[index].1=json!({"row":"tool","name":"shell","input":{},"output":output,"state":"succeeded"}).to_string();
        }
        chats::write_rows(ctx,chat,&rows)?;
        Ok(())
    }).unwrap();
    peer.store
        .read(|conn| {
            assert!(find::search(conn, Some(chat), "discarded", DEFAULT, None)?.is_empty());
            assert_eq!(
                find::search(conn, Some(chat), "visible", DEFAULT, None)?[0].rows,
                [13, 761, 1411]
            );
            let largest: i64 = conn.query_row(
                "SELECT max(length(cast(output as blob))) FROM find_docs",
                [],
                |row| row.get(0),
            )?;
            assert!(largest <= find::MAX_TOOL_OUTPUT as i64);
            let start = Instant::now();
            for _ in 0..50 {
                assert_eq!(
                    find::search(conn, Some(chat), "needle", DEFAULT, None)?[0].rows,
                    [9]
                );
            }
            eprintln!(
                "Find in 1,500 rows with three 2.4 MB outputs: {:?} per search",
                start.elapsed() / 50
            );
            Ok(())
        })
        .unwrap();
}
