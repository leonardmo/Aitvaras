#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::settings::id;
use aitvaras_model::{ChatId, ProjectId, Provenance, Trigger};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::proposals::{self, ChangeRequest, Decision, Scope, Status, Transport};
use aitvaras_store::{Store, StoreError, mcp, ops, settings};
use serde_json::json;
use uuid::Uuid;

fn fixture() -> (tempfile::TempDir, Store, ChatId) {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    peer.store
        .write_blocking(move |ctx| {
            ctx.ensure_general()?;
            chats::create(
                ctx,
                &NewChat::by_user(chat, ProjectId::GENERAL, "codex", "Set up the app."),
            )?;
            Ok(())
        })
        .unwrap();
    (dir, peer.store, chat)
}

fn stage(
    store: &Store,
    chat: ChatId,
    turn: &str,
    changes: Vec<ChangeRequest>,
) -> Result<Uuid, StoreError> {
    let provenance = Provenance {
        chat: Some(chat),
        agent: Some("codex".into()),
        input: Some(turn.into()),
        trigger: Trigger::Agent,
        ..Provenance::default()
    };
    store.write_blocking(move |ctx| {
        proposals::stage(ctx, chat, ProjectId::GENERAL, provenance, changes)
    })
}

fn decide(
    store: &Store,
    proposal: Uuid,
    revision: u32,
    approve: bool,
) -> Result<Decision, StoreError> {
    store.write_blocking(move |ctx| {
        proposals::decide(ctx, proposal, revision, approve, &|_, _, fields| {
            assert!(fields.is_empty());
            Ok(())
        })
    })
}

fn theme() -> ChangeRequest {
    ChangeRequest::Setting {
        setting: id::APPEARANCE_MODE.into(),
        value: json!("dark"),
        project: None,
    }
}

fn changes() -> Vec<ChangeRequest> {
    vec![
        theme(),
        ChangeRequest::CreateProject {
            name: "Example".into(),
        },
        ChangeRequest::AddMcpServer {
            name: "example".into(),
            transport: Transport::Http {
                url: "https://mcp.example.org/".into(),
                headers: vec![],
            },
            tool_marks: Default::default(),
            runs_on: proposals::RunsOn::EveryDevice,
            scope: Scope::Projects {
                projects: vec![ProjectId::GENERAL],
            },
        },
    ]
}

#[test]
fn the_whole_batch_changes_only_after_approval() {
    let (_dir, store, chat) = fixture();
    let id = stage(&store, chat, "first", changes()).unwrap();
    store
        .read(|conn| {
            assert_eq!(
                settings::value(conn, id::APPEARANCE_MODE, None)?,
                json!("system")
            );
            assert!(
                !ops::list_projects(conn)?
                    .iter()
                    .any(|project| project.name == "Example")
            );
            assert!(mcp::list_mcp_servers(conn)?.is_empty());
            assert_eq!(proposals::list(conn, chat)?[0].status, Status::Pending);
            Ok(())
        })
        .unwrap();

    assert_eq!(decide(&store, id, 1, true).unwrap(), Decision::Approved);
    assert!(decide(&store, id, 1, true).is_err());
    store
        .read(|conn| {
            assert_eq!(
                settings::value(conn, id::APPEARANCE_MODE, None)?,
                json!("dark")
            );
            assert!(
                ops::list_projects(conn)?
                    .iter()
                    .any(|project| project.name == "Example")
            );
            assert!(mcp::servers_in_project(conn, ProjectId::GENERAL)?.is_empty());
            assert!(
                !ops::all_ops(conn)?
                    .iter()
                    .any(|op| op.kind == ops::EntityKind::McpServer)
            );
            assert_eq!(proposals::list(conn, chat)?[0].status, Status::Approved);
            Ok(())
        })
        .unwrap();
}

#[test]
fn an_updated_old_value_requires_a_new_explicit_approval() {
    let (_dir, store, chat) = fixture();
    let id = stage(&store, chat, "first", changes()).unwrap();
    store
        .write_blocking(|ctx| ctx.set_setting(id::APPEARANCE_MODE, None, json!("light")))
        .unwrap();
    assert_eq!(decide(&store, id, 1, true).unwrap(), Decision::ReviewAgain);
    assert!(decide(&store, id, 1, true).is_err());
    store
        .read(|conn| {
            assert_eq!(
                settings::value(conn, id::APPEARANCE_MODE, None)?,
                json!("light")
            );
            assert!(mcp::list_mcp_servers(conn)?.is_empty());
            let proposal = &proposals::list(conn, chat)?[0];
            assert_eq!(proposal.revision, 2);
            assert_eq!(proposal.diff[0].before, "light");
            Ok(())
        })
        .unwrap();
    assert_eq!(decide(&store, id, 2, true).unwrap(), Decision::Approved);
}

#[test]
fn rejects_user_only_settings_and_repeated_rejected_proposals() {
    let (_dir, store, chat) = fixture();
    let user_only = ChangeRequest::Setting {
        setting: id::ACTIVITY_CLEAR.into(),
        value: json!(7),
        project: None,
    };
    assert!(stage(&store, chat, "first", vec![theme(), user_only]).is_err());
    let id = stage(&store, chat, "first", changes()).unwrap();
    assert_eq!(stage(&store, chat, "first", changes()).unwrap(), id);
    assert_eq!(decide(&store, id, 1, false).unwrap(), Decision::Rejected);
    let mut repeated = changes();
    repeated.reverse();
    assert!(stage(&store, chat, "second", repeated.clone()).is_err());
    assert!(stage(&store, chat, "second", vec![theme()]).is_ok());
    store
        .write_blocking(move |ctx| proposals::allow_again(ctx, id, 1))
        .unwrap();
    assert!(stage(&store, chat, "third", repeated).is_ok());
}

#[test]
fn a_failed_secret_write_rolls_back_the_whole_approval() {
    let (_dir, store, chat) = fixture();
    let mut changes = changes();
    let Some(ChangeRequest::AddMcpServer {
        transport: Transport::Http { headers, .. },
        ..
    }) = changes.last_mut()
    else {
        panic!("HTTP server");
    };
    headers.push(proposals::Field {
        name: "Authorization".into(),
        public_value: None,
    });
    let id = stage(&store, chat, "first", changes).unwrap();
    let result = store.write_blocking(move |ctx| {
        proposals::decide(ctx, id, 1, true, &|_, _, _| {
            Err(StoreError::Refused("secret store unavailable"))
        })
    });
    assert!(result.is_err());
    store
        .read(|conn| {
            assert_eq!(
                settings::value(conn, id::APPEARANCE_MODE, None)?,
                json!("system")
            );
            assert!(mcp::list_mcp_servers(conn)?.is_empty());
            assert_eq!(proposals::list(conn, chat)?[0].status, Status::Pending);
            Ok(())
        })
        .unwrap();
}

#[test]
fn the_approved_server_waits_for_a_tool_review_and_keeps_its_device_scope() {
    use aitvaras_model::{DefinitionHash, Risk, StoredMark};
    use std::collections::BTreeMap;

    let (_dir, store, chat) = fixture();
    let mut batch = changes();
    let Some(ChangeRequest::AddMcpServer { runs_on, scope, .. }) = batch.last_mut() else {
        panic!("MCP server");
    };
    *runs_on = proposals::RunsOn::ThisDevice;
    *scope = Scope::AllProjects;
    let device = store.device_hex();
    let provenance = Provenance {
        chat: Some(chat),
        input: Some("review".into()),
        device: Some(device.clone()),
        trigger: Trigger::Agent,
        ..Provenance::default()
    };
    let id = store
        .write_blocking(move |ctx| {
            proposals::stage(ctx, chat, ProjectId::GENERAL, provenance, batch)
        })
        .unwrap();
    assert_eq!(decide(&store, id, 1, true).unwrap(), Decision::Approved);
    let server = store.read(mcp::list_mcp_servers).unwrap().remove(0);
    assert_eq!(server.runs_on_device.as_deref(), Some(device.as_str()));
    assert!(!server.all_projects);
    assert!(server.pending_review);
    let server = server.id;
    assert!(
        store
            .write_blocking(move |ctx| proposals::activate(ctx, id, server, &BTreeMap::new()))
            .is_err()
    );
    store
        .write_blocking(move |ctx| {
            proposals::checked(
                ctx,
                id,
                server,
                Some(BTreeMap::from([(
                    "inspect".into(),
                    StoredMark {
                        risk: Risk::ReversibleWrite,
                        definition_hash: DefinitionHash("reviewed".into()),
                    },
                )])),
            )
        })
        .unwrap();
    assert!(
        store
            .write_blocking(move |ctx| proposals::activate(
                ctx,
                id,
                server,
                &BTreeMap::from([("inspect".into(), Risk::Read)]),
            ))
            .is_err()
    );
    store
        .write_blocking(move |ctx| {
            proposals::activate(
                ctx,
                id,
                server,
                &BTreeMap::from([("inspect".into(), Risk::Confirmable)]),
            )
        })
        .unwrap();
    store
        .read(move |conn| {
            assert_eq!(mcp::servers_in_project(conn, ProjectId::GENERAL)?.len(), 1);
            assert!(
                !ops::all_ops(conn)?
                    .iter()
                    .any(|op| op.kind == ops::EntityKind::McpServer)
            );
            assert!(!mcp::get_mcp_server(conn, server)?.unwrap().all_projects);
            assert_eq!(
                mcp::tool_marks(conn, server)?["inspect"].risk,
                Risk::Confirmable
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn the_connection_check_uses_a_project_inside_the_reviewed_scope() {
    let (_dir, store, chat) = fixture();
    let target = store
        .write_blocking(|ctx| ctx.create_project("Other workspace"))
        .unwrap()
        .id;
    let mut batch = changes();
    let Some(ChangeRequest::AddMcpServer { scope, .. }) = batch.last_mut() else {
        panic!("MCP server");
    };
    *scope = Scope::Projects {
        projects: vec![target],
    };
    let id = stage(&store, chat, "first", batch).unwrap();
    assert_eq!(decide(&store, id, 1, true).unwrap(), Decision::Approved);
    store
        .read(move |conn| {
            let proposal = proposals::get(conn, id)?.unwrap();
            let server = proposal.servers[0].id;
            assert_eq!(proposal.project, ProjectId::GENERAL);
            assert_eq!(
                proposals::server_for_check(conn, &proposal, server)?.project,
                target
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn moving_cannot_lose_a_pending_proposal_or_server_review() {
    let (_dir, store, chat) = fixture();
    let id = stage(&store, chat, "first", changes()).unwrap();
    let freeze = || {
        store.write_blocking(move |ctx| {
            let id = ctx.ids().new_uuid();
            aitvaras_store::moves::freeze(ctx, id, chat, "other")
        })
    };
    assert!(freeze().is_err());
    assert_eq!(decide(&store, id, 1, true).unwrap(), Decision::Approved);
    assert!(freeze().is_err());
    let server = store.read(mcp::list_mcp_servers).unwrap()[0].id;
    store
        .write_blocking(move |ctx| ctx.delete_mcp_server(server))
        .unwrap();
    // Its keys and sign-in on this device go too, so it's still known.
    assert_eq!(
        store
            .read(aitvaras_store::mcp::deleted_mcp_servers)
            .unwrap(),
        [server]
    );
    assert!(freeze().is_ok());
    assert!(stage(&store, chat, "second", vec![theme()]).is_err());
}

/// Finding 15: a decided proposal is gone for good, also for a store that
/// opens the file again; one with a server to turn on still needs the user.
#[test]
fn only_what_needs_the_user_waits() {
    let (dir, store, chat) = fixture();
    let rejected = stage(&store, chat, "first", vec![theme()]).unwrap();
    let server = stage(&store, chat, "second", changes()).unwrap();
    let ids = |store: &Store| {
        store
            .read(|conn| proposals::waiting(conn, chat))
            .unwrap()
            .into_iter()
            .map(|proposal| proposal.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&store), [rejected, server], "oldest first");
    assert_eq!(
        decide(&store, rejected, 1, false).unwrap(),
        Decision::Rejected
    );
    assert_eq!(ids(&store), [server]);
    decide(&store, server, 1, true).unwrap();
    assert_eq!(
        ids(&store),
        [server],
        "its server still has to be turned on"
    );
    assert!(
        store
            .read(|conn| proposals::has_unresolved(conn, chat))
            .unwrap()
    );
    drop(store);
    let store = common::open(dir.path(), 1).store;
    assert_eq!(ids(&store), [server]);
}

/// An agent started this chat, so its proposal is refused, and the agent
/// hears where the user can ask instead.
#[test]
fn a_chat_an_agent_started_cannot_propose() {
    let (_dir, store, _) = fixture();
    let chat = ChatId(Uuid::from_u128(99));
    store
        .write_blocking(move |ctx| {
            let mut new = NewChat::by_user(chat, ProjectId::GENERAL, "codex", "Look it up.");
            new.user_started = false;
            chats::create(ctx, &new).map(|_| ())
        })
        .unwrap();
    let refused = stage(&store, chat, "turn", changes()).unwrap_err();
    assert!(
        matches!(&refused, StoreError::Refused(why) if why.contains("ask for it in one of theirs")),
        "{refused}"
    );
}
