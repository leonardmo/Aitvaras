//! MCP settings (#123): definitions, per-project switches, marks, retired
//! grants, read roll-ups, and an op log that doesn't grow with use.

mod common;

use aitvaras_model::{
    ChatId, DefinitionHash, Grant, McpServerDefinition, McpTransport, ProjectId, Risk, Setting,
    SettingValue, StoredMark,
};
use aitvaras_store::mcp::{
    get_mcp_server, list_mcp_servers, op_count, reads, servers_in_project, tool_marks,
};
use aitvaras_store::ops::{EntityKind, active_grants, all_ops, registers_digest};
use aitvaras_store::{StoreError, chats};
use common::open;

fn server(name: &str) -> McpServerDefinition {
    McpServerDefinition {
        name: name.into(),
        transport: McpTransport::Http {
            url: "https://mcp.example.com/mcp".into(),
            headers: vec![Setting {
                name: "Authorization".into(),
                value: SettingValue::Secret,
            }],
        },
        runs_locally_only: false,
    }
}

fn mark(risk: Risk, hash: &str) -> StoredMark {
    StoredMark {
        risk,
        definition_hash: DefinitionHash(hash.into()),
    }
}

#[test]
fn servers_are_validated_unique_and_deletable() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let id = peer
        .store
        .write_blocking(move |ctx| ctx.put_mcp_server(None, &server("tracker"), true))
        .unwrap();
    let stored = peer.store.read(|c| get_mcp_server(c, id)).unwrap().unwrap();
    assert_eq!(stored.definition, server("tracker"));
    assert!(
        !serde_json::to_string(&stored.definition)
            .unwrap()
            .contains("Bearer"),
        "no secret value is stored"
    );

    let invalid = peer
        .store
        .write_blocking(move |ctx| ctx.put_mcp_server(None, &server("Bad Name"), true));
    assert!(matches!(invalid, Err(StoreError::Invalid(_))));
    // A name collision is refused, never resolved silently.
    let taken = peer
        .store
        .write_blocking(move |ctx| ctx.put_mcp_server(None, &server("tracker"), true));
    assert!(matches!(taken, Err(StoreError::Refused(_))));
    // Replacing its own definition is fine.
    let mut changed = server("tracker");
    changed.runs_locally_only = true;
    peer.store
        .write_blocking(move |ctx| ctx.put_mcp_server(Some(id), &changed, true))
        .unwrap();

    peer.store
        .write_blocking(move |ctx| ctx.delete_mcp_server(id))
        .unwrap();
    assert!(peer.store.read(list_mcp_servers).unwrap().is_empty());
    // The name is free again.
    peer.store
        .write_blocking(move |ctx| ctx.put_mcp_server(None, &server("tracker"), true))
        .unwrap();
}

#[test]
fn a_server_is_on_per_project() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let (everywhere, selected, project) = peer
        .store
        .write_blocking(move |ctx| {
            let project = ctx.create_project("Thesis")?.id;
            let everywhere = ctx.put_mcp_server(None, &server("tracker"), true)?;
            let selected = ctx.put_mcp_server(None, &server("notes"), false)?;
            ctx.set_mcp_server_enabled(selected, project, true)?;
            ctx.set_mcp_server_enabled(everywhere, ProjectId::GENERAL, false)?;
            Ok((everywhere, selected, project))
        })
        .unwrap();
    let names = |project| {
        peer.store
            .read(|c| servers_in_project(c, project))
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(project), [selected, everywhere]);
    peer.store
        .write_blocking(move |ctx| ctx.ensure_general())
        .unwrap();
    assert!(names(ProjectId::GENERAL).is_empty());
    peer.store
        .write_blocking(move |ctx| ctx.delete_project(project))
        .unwrap();
    assert!(names(project).is_empty(), "a deleted project has none");
}

#[test]
fn marks_are_per_tool_and_the_last_one_wins() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let id = peer
        .store
        .write_blocking(move |ctx| {
            let id = ctx.put_mcp_server(None, &server("tracker"), true)?;
            ctx.set_tool_mark(id, "search", &mark(Risk::Read, "h1"))?;
            ctx.set_tool_mark(id, "close", &mark(Risk::ReversibleWrite, "h2"))?;
            Ok(id)
        })
        .unwrap();
    peer.clock.advance_ms(1);
    peer.store
        .write_blocking(move |ctx| ctx.set_tool_mark(id, "close", &mark(Risk::Confirmable, "h2")))
        .unwrap();
    let marks = peer.store.read(|c| tool_marks(c, id)).unwrap();
    assert_eq!(marks["search"], mark(Risk::Read, "h1"));
    assert_eq!(marks["close"], mark(Risk::Confirmable, "h2"));
}

fn grant(tool: &str, hash: &str) -> Grant {
    Grant {
        project: ProjectId::GENERAL,
        tool: tool.into(),
        definition_hash: DefinitionHash(hash.into()),
    }
}

#[test]
fn a_changed_tool_retires_its_old_grants() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    peer.store
        .write_blocking(move |ctx| {
            ctx.ensure_general()?;
            ctx.set_grant(&grant("tracker__close", "old"), true)?;
            ctx.set_grant(&grant("tracker__close", "new"), true)?;
            ctx.set_grant(&grant("tracker__open", "old"), true)?;
            Ok(())
        })
        .unwrap();
    let retired = peer
        .store
        .write_blocking(move |ctx| {
            ctx.retire_grants("tracker__close", &DefinitionHash("new".into()))
        })
        .unwrap();
    assert_eq!(retired, 1);
    assert_eq!(
        peer.store.read(active_grants).unwrap(),
        [
            grant("tracker__close", "new"),
            grant("tracker__open", "old")
        ]
    );
}

/// Settings ops don't pile up: changing a mark a thousand times leaves one
/// op per field.
#[test]
fn settings_keep_only_the_newest_op_per_field() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let id = peer
        .store
        .write_blocking(move |ctx| ctx.put_mcp_server(None, &server("tracker"), true))
        .unwrap();
    for n in 0..1000 {
        let risk = Risk::ALL[n % 3];
        peer.store
            .write_blocking(move |ctx| ctx.set_tool_mark(id, "close", &mark(risk, "h")))
            .unwrap();
        peer.store
            .write_blocking(move |ctx| {
                ctx.set_mcp_server_enabled(id, ProjectId::GENERAL, n % 2 == 0)
            })
            .unwrap();
    }
    let count = |kind| peer.store.read(|c| op_count(c, kind)).unwrap();
    assert_eq!(count(EntityKind::ToolMark), 3); // server, tool, mark
    assert_eq!(count(EntityKind::McpServerProject), 3); // server, project, enabled
    assert_eq!(count(EntityKind::McpServer), 2); // definition, allProjects
    let marks = peer.store.read(|c| tool_marks(c, id)).unwrap();
    assert_eq!(marks["close"].risk, Risk::ALL[999 % 3]);
}

/// Two peers that only ever see the newest ops still converge, in either
/// order, and an old op arriving late changes nothing and isn't kept.
#[test]
fn trimmed_logs_still_converge() {
    let a_dir = tempfile::tempdir().unwrap();
    let b_dir = tempfile::tempdir().unwrap();
    let a = open(a_dir.path(), 1);
    let b = open(b_dir.path(), 2);
    let id = a
        .store
        .write_blocking(move |ctx| {
            let id = ctx.put_mcp_server(None, &server("tracker"), true)?;
            ctx.set_tool_mark(id, "close", &mark(Risk::ReversibleWrite, "h"))?;
            Ok(id)
        })
        .unwrap();
    let early = a.store.read(all_ops).unwrap();
    a.clock.advance_ms(10);
    a.store
        .write_blocking(move |ctx| ctx.set_tool_mark(id, "close", &mark(Risk::Confirmable, "h")))
        .unwrap();
    let late = a.store.read(all_ops).unwrap();
    let (early, late) = (early.clone(), late.clone());

    // B gets the newest ops first, then the stale ones.
    b.store
        .write_blocking(move |ctx| ctx.merge_remote(&late))
        .unwrap();
    b.store
        .write_blocking(move |ctx| ctx.merge_remote(&early))
        .unwrap();
    assert_eq!(
        a.store.read(registers_digest).unwrap(),
        b.store.read(registers_digest).unwrap()
    );
    assert_eq!(
        b.store.read(|c| op_count(c, EntityKind::ToolMark)).unwrap(),
        3,
        "the stale op wasn't kept"
    );
    assert_eq!(
        b.store.read(|c| tool_marks(c, id)).unwrap()["close"].risk,
        Risk::Confirmable
    );
}

#[test]
fn reads_are_counted_per_turn_and_tool_and_dropped_with_the_chat() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    peer.store
        .write_blocking(move |ctx| {
            chats::create(
                ctx,
                &chats::NewChat {
                    id: chat,
                    project: ProjectId::GENERAL,
                    agent: "claude".into(),
                    title: "Hello".into(),
                    mode: None,
                    user_started: true,
                    model: String::new(),
                    effort: String::new(),
                },
            )?;
            for _ in 0..50 {
                ctx.record_read(chat, "turn-1", "tracker__search")?;
            }
            ctx.record_read(chat, "turn-1", "tracker__get")?;
            ctx.record_read(chat, "turn-2", "tracker__search")?;
            Ok(())
        })
        .unwrap();
    let rows = peer.store.read(|c| reads(c, chat)).unwrap();
    let counts: Vec<(&str, &str, u64)> = rows
        .iter()
        .map(|r| (r.turn.as_str(), r.tool.as_str(), r.count))
        .collect();
    assert_eq!(
        counts,
        [
            ("turn-1", "tracker__get", 1),
            ("turn-1", "tracker__search", 50),
            ("turn-2", "tracker__search", 1)
        ]
    );
    let dropped = peer
        .store
        .write_blocking(move |ctx| ctx.drop_reads(chat))
        .unwrap();
    assert_eq!(dropped, 3);
    assert!(peer.store.read(|c| reads(c, chat)).unwrap().is_empty());
}
