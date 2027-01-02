#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::settings::id;
use aitvaras_model::{
    ChatId, ConnectProblem, McpTransport, ProjectId, Provenance, SettingValue, Trigger,
};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::proposals::{self, ChangeRequest, Decision, Scope, Status, Transport};
use aitvaras_store::subchats::{self, Ask, AskKind};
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
    // The agent hears that the user can allow it, and which one it is.
    let refused = stage(&store, chat, "second", repeated.clone()).unwrap_err();
    assert!(matches!(refused, StoreError::TurnedDown(of) if of == id));
    assert!(refused.to_string().ends_with(&format!("Proposal ID: {id}")));
    assert!(refused.to_string().contains("Allow Again"));
    assert!(stage(&store, chat, "second", vec![theme()]).is_ok());
    store
        .write_blocking(move |ctx| proposals::allow_again(ctx, id, 1))
        .unwrap();
    // One click, one card: the next no counts again, and the old line is done.
    let again = stage(&store, chat, "third", repeated.clone()).unwrap();
    let old = store
        .read(|conn| proposals::get(conn, id))
        .unwrap()
        .unwrap();
    assert!(old.may_repeat && old.repeated);
    assert_eq!(decide(&store, again, 1, false).unwrap(), Decision::Rejected);
    let refused = stage(&store, chat, "fourth", repeated).unwrap_err();
    assert!(matches!(refused, StoreError::TurnedDown(of) if of == again));
    // Allowed once already.
    assert!(
        store
            .write_blocking(move |ctx| proposals::allow_again(ctx, id, 1))
            .is_err()
    );
}

/// An agent can't put a value into a field whose name says it is secret,
/// however the name is written. Without the value the user fills it in.
#[test]
fn a_secret_looking_field_takes_no_value_from_an_agent() {
    let (_dir, store, chat) = fixture();
    let server = |name: &str, value: Option<&str>, header: bool| {
        let field = proposals::Field {
            name: name.into(),
            public_value: value.map(Into::into),
        };
        let mut changes = changes();
        let Some(ChangeRequest::AddMcpServer { transport, .. }) = changes.last_mut() else {
            panic!("a server");
        };
        *transport = match header {
            true => Transport::Http {
                url: "https://example.com/mcp".into(),
                headers: vec![field],
            },
            false => Transport::Stdio {
                command: "example-server".into(),
                args: vec![],
                environment: vec![field],
            },
        };
        changes
    };
    let secret = [
        "APIKEY",
        "apiKey",
        "EXAMPLEAPIKEY",
        "API_KEY",
        "API_KEYS",
        "APIKEY2",
        "APIKEY_VALUE",
        "PGPASSWORD",
        "MYSQL_PWD",
        "DBPASSWD",
        "DB_PASS",
        "SSHPASS",
        "GITHUB_PAT",
        "GITHUB_PAT2",
        "githubPat",
        "DBPASS",
        "dbPw",
        "dbPW",
        "userPIN",
        "basicAuth",
        "X-Bearer",
        "SENTRY_DSN",
        "JWT_VALUE",
        "LOGIN",
        "ACCESSTOKEN",
        "ACCESS_TOKENS",
        "AUTHTOKEN",
        "TOKEN_2",
        "CLIENTSECRET",
        "PRIVATEKEYFILE",
        "AWS_ACCESS_KEY_ID",
        "Authorization",
        "Proxy-Authorization",
        "X-Auth",
        "Cookies",
        "CREDENTIALS",
    ];
    for name in secret {
        for header in [false, true] {
            let refused = stage(&store, chat, name, server(name, Some("example"), header));
            assert!(
                matches!(refused, Err(StoreError::Refused(_))),
                "{name} {header}"
            );
        }
        assert!(proposals::credential_field(name), "{name}");
    }
    for name in ["REGION", "PATH", "PATTERN", "SPIN", "N8N_HOST", "X-Tenant"] {
        assert!(!proposals::credential_field(name), "{name}");
    }
    for value in [
        "postgres://user:password@db.example.com/app",
        "https://token@example.com",
        "a=1,redis://:password@192.0.2.1:6379",
    ] {
        let refused = stage(
            &store,
            chat,
            value,
            server("DATABASE_URL", Some(value), false),
        );
        assert!(matches!(refused, Err(StoreError::Refused(_))), "{value}");
    }
    let plain = server("SITE", Some("https://example.com/@user?a=b@c"), false);
    stage(&store, chat, "address", plain).unwrap();
    stage(&store, chat, "public", server("REGION", Some("eu"), false)).unwrap();
    stage(&store, chat, "secure", server("PGPASSWORD", None, false)).unwrap();
}

/// Nor anywhere else the card and the database would keep it: a server's
/// command line and address.
#[test]
fn a_servers_line_and_address_hold_no_credential() {
    let (_dir, store, chat) = fixture();
    let with = |new: Transport| {
        let mut changes = changes();
        let Some(ChangeRequest::AddMcpServer { transport, .. }) = changes.last_mut() else {
            panic!("a server");
        };
        *transport = new;
        changes
    };
    let local = |command: &str, args: &[&str]| {
        with(Transport::Stdio {
            command: command.into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            environment: vec![],
        })
    };
    let hosted = |address: &str| {
        with(Transport::Http {
            url: address.into(),
            headers: vec![],
        })
    };
    let lines: [&[&str]; 62] = [
        &["--api-key", "made-up"],
        &["--api-key=made-up"],
        &["-token", "made-up"],
        &["run", "-e", "API_KEY=made-up", "example/server"],
        &["run", "--env=DB_PASSWORD=made-up", "example/server"],
        &["--header", "Authorization: Bearer made-up"],
        &["--header", "Authorization:", "made-up"],
        &["--header", "X-Api-Key:made-up"],
        &["--header=Cookie: made-up"],
        &["Bearer", "made-up"],
        &["-c", "export TOKEN='made-up'; example-server"],
        &["-c", "API_KEY=made-up example-server"],
        &["postgres://user:made-up@db.example.com/app"],
        &["--database=postgres://user:made-up@db.example.com/app"],
        &["https://example.com/mcp?api_key=made-up"],
        &["--url=https://example.com/mcp?token=made-up"],
        &["--token=https://example.com"],
        &["--config", r#"{"apiKey":"made-up"}"#],
        &[r#"--config={"a": {"api_key" : "made-up"}}"#],
        &["--config", r#"{"url":"https://user:made-up@example.com"}"#],
        &["--config", "{'apiKey': 'made-up'}"],
        &[
            "--config",
            r#"{"auth":{"type":"basic","password":"made-up"}}"#,
        ],
        &["--config", r#"{"tokens": ["made-up"]}"#],
        &["--env=SERVER_URL=https://example.com/mcp?token=made-up"],
        &["--header=Accept:json,X-Api-Key:made-up"],
        &["--header", "Authorization:Bearer made-up"],
        &["postgres://user:made,made-up@db.example.com/app"],
        &["--config", r#"{"apiKeys":{"openai":"made-up"}}"#],
        &["--config", r#"{"apiKey": {"value":"made-up"}}"#],
        &[
            "--config",
            r#"{"env":[{"name":"API_KEY","value":"made-up"}]}"#,
        ],
        &["--config", r#"{"auth":{"pin":"made-up","type":"none"}}"#],
        &["--config", "{apiKey: \"made-up\"}"],
        &[
            "--config",
            r#"{"headers":{"Authorization":"OAuth made-up"}}"#,
        ],
        &["--config", r#"{"args":["--api-key","made-up"]}"#],
        &["--header", "Authorization: OAuth made-up"],
        &["--header", "Authorization: Bearer -made-up"],
        &["--header=Authorization: OAuth made-up"],
        &["run", "--env=AUTH_HEADER=Bearer made-up", "example/server"],
        &["--env=MCP_HEADERS=Authorization:Bearer made-up"],
        &["--env=API_TOKEN=Bearer made-up"],
        &["--api-key-env", "MADEUP0KEY1"],
        &["--api-key", "MADE_UP_KEY1"],
        &["--password", "MADEUP"],
        &["--api-key", "made_up"],
        &["--user", "name:made-up"],
        &["--proxy-user=name:made-up"],
        &["-u", "name:made-up"],
        &["-uname:made-up"],
        &["-U", "name:made-up"],
        &["-Uname:made-up"],
        // Nothing but a login has the same name twice here.
        &["--proxy-user", "admin:admin"],
        &["run", "-e", "DB_USER=postgres:postgres", "example/server"],
        &["-su", "name:made-up"],
        &["-u", "12345:Made0up"],
        &["run", "--env=DB_USER=name:made-up", "example/server"],
        &["run", "--env=DB_USER=", "name:made-up"],
        &["run", "-e", "DB_USER=name:made-up", "example/server"],
        &["--config", r#"{"user":"name:made-up"}"#],
        &["-c", "fetch --user 'name:made-up'"],
        &["--password", "$ecret-made-up"],
        &["--token", "12345678"],
        &["-c", "example-server --api-key \"made-up\""],
    ];
    for args in lines {
        let refused = stage(&store, chat, &args.concat(), local("example-server", args));
        let Err(StoreError::Refused(why)) = refused else {
            panic!("{args:?}")
        };
        assert!(!why.contains("made-up"));
    }
    let command = stage(&store, chat, "command", local("TOKEN=made-up server", &[]));
    assert!(matches!(command, Err(StoreError::Refused(_))));
    let fine: [&[&str]; 36] = [
        &["-y", "@example/server@1.2", "--stdio"],
        &["run", "--user", "node:node", "example/server"],
        &["run", "--user=1000:staff", "example/server"],
        &["-c", "docker run --rm -u $(id -u):$(id -g) example/server"],
        &[
            "-c",
            "docker run --rm -u \"$(id -u):$(id -g)\" example/server",
        ],
        &["--key-file", "./key.pem", "--token-path=./token"],
        &["--credentials", "/home/user/key.json"],
        &["--credentials=~/key.json"],
        &["--auth", "--verbose"],
        &["--token=", "--verbose"],
        &["-c", "exec example-server --api-key \"$API_KEY\""],
        &["--header", "Authorization:${AUTH_HEADER}"],
        &["--header", "Authorization: Bearer ${TOKEN}"],
        &["--header", "Authorization:Bearer ${TOKEN}"],
        &["--config", r#"{"Authorization":"Bearer ${TOKEN}"}"#],
        &["--config", r#"{"auth": {"type":"none"}}"#],
        &["--auth", "none"],
        &["--auth=false"],
        &["--auth=bearer", "--port", "8080"],
        &["--auth", "basic", "--port", "80"],
        &["--env=AUTH_HEADER=Bearer ${TOKEN}"],
        &["--config", r#"{"auth":{"enabled":true},"maxTokens":4096}"#],
        &[
            "--config",
            r#"{"servers":[{"name":"monkey","command":"npx"}]}"#,
        ],
        &["-c", "{ export TOKEN=\"$TOKEN\"; example-server; }"],
        &["--user", "1000:1000"],
        &["--user", "name:${PASSWORD}"],
        &["--user", "name", "-u", "--port", "host:8080"],
        &["--max-tokens", "4096"],
        &["--auth-type", "none"],
        &["--api-key-env", "API_KEY"],
        &["--no-auth", "/data"],
        &["--config", r#"{"apiKey":"${API_KEY}","region":"eu"}"#],
        &["run", "-e", "API_KEY", "example/server"],
        &["run", "keycloak:25.0", "author:latest"],
        &["monkey", "token-server", "https://example.com/token/"],
        &["--url", "https://example.com/mcp?region=eu"],
    ];
    for address in [
        "https://user:made-up@example.com/mcp",
        "https://made-up@example.com/mcp",
        "https:user:made-up@example.com/mcp",
        "https://example.com/mcp?access_token=made-up",
        "https://example.com/mcp?a=b&apiKey=made-up",
        "https://example.com/mcp?api%5Fkey=made-up",
        "https://example.com/mcp#token=made-up",
    ] {
        let refused = stage(&store, chat, address, hosted(address));
        assert!(matches!(refused, Err(StoreError::Refused(_))), "{address}");
    }
    for args in fine {
        let (_dir, store, chat) = fixture();
        stage(&store, chat, "fine", local("npx", args))
            .unwrap_or_else(|error| panic!("{args:?}: {error}"));
        stage(
            &store,
            chat,
            "hosted",
            hosted("https://example.com/mcp?tenant=eu"),
        )
        .unwrap();
    }
}

#[test]
fn a_failed_secret_write_rolls_back_the_whole_approval() {
    let (_dir, store, chat) = fixture();
    let mut changes = changes();
    let Some(ChangeRequest::AddMcpServer { transport, .. }) = changes.last_mut() else {
        panic!("a server");
    };
    *transport = Transport::Stdio {
        command: "example-server".into(),
        args: vec![],
        environment: vec![proposals::Field {
            name: "EXAMPLE_KEY".into(),
            public_value: None,
        }],
    };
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
                Ok(BTreeMap::from([(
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
        [(server, vec![])]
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

/// An agent may name marks for as many tools as a server can have.
#[test]
fn a_card_takes_marks_for_every_tool() {
    let (_dir, store, chat) = fixture();
    let hosted = |marks: usize| ChangeRequest::AddMcpServer {
        name: "example".into(),
        transport: Transport::Http {
            url: "https://mcp.example.org/".into(),
            headers: vec![],
        },
        tool_marks: (0..marks)
            .map(|n| (format!("tool_{n}"), aitvaras_model::Risk::Confirmable))
            .collect(),
        runs_on: proposals::RunsOn::EveryDevice,
        scope: Scope::AllProjects,
    };
    let most = aitvaras_model::MAX_SERVER_TOOLS;
    assert!(stage(&store, chat, "first", vec![hosted(most + 1)]).is_err());
    stage(&store, chat, "first", vec![hosted(most)]).unwrap();
}

/// A hosted server is tried without a key first. One is added only when the
/// server turns out to have no browser sign-in, over HTTPS, and only the
/// header's name is kept here.
#[test]
fn a_hosted_servers_key_comes_later_or_never() {
    let hosted = |url: &str| ChangeRequest::AddMcpServer {
        name: "example".into(),
        transport: Transport::Http {
            url: url.into(),
            headers: vec![proposals::Field {
                name: "X-Example-Key".into(),
                public_value: None,
            }],
        },
        tool_marks: Default::default(),
        runs_on: proposals::RunsOn::EveryDevice,
        scope: Scope::AllProjects,
    };
    let (_dir, store, chat) = fixture();
    // The card may name a key only where it could be sent safely.
    assert!(stage(&store, chat, "first", vec![hosted("http://192.0.2.1/mcp")]).is_err());
    let id = stage(
        &store,
        chat,
        "first",
        vec![hosted("https://mcp.example.org/")],
    )
    .unwrap();
    assert_eq!(decide(&store, id, 1, true).unwrap(), Decision::Approved);
    let review = || {
        let proposal = store
            .read(|conn| proposals::get(conn, id))
            .unwrap()
            .unwrap();
        proposal.servers[0].clone()
    };
    let server = review().id;
    let headers = || {
        let record = store.read(|conn| mcp::get_mcp_server(conn, server));
        let McpTransport::Http { headers, .. } = record.unwrap().unwrap().definition.transport
        else {
            panic!("hosted");
        };
        headers
    };
    assert!(headers().is_empty());
    assert_eq!(review().keys, ["X-Example-Key"]);
    let add = || {
        store.write_blocking(move |ctx| {
            proposals::add_keys(ctx, id, server, &|_, _, fields| {
                assert_eq!(fields[0].name, "X-Example-Key");
                Ok(())
            })
        })
    };
    let failed = |problem: ConnectProblem| {
        store
            .write_blocking(move |ctx| proposals::checked(ctx, id, server, Err(problem)))
            .unwrap();
    };
    assert!(add().is_err(), "not checked yet");
    failed(ConnectProblem::SignInNeeded);
    assert!(add().is_err(), "it has a browser sign-in");
    store
        .write_blocking(move |ctx| proposals::ask_for_key(ctx, id, server))
        .unwrap();
    // A key that couldn't be saved changes nothing.
    let lost = store.write_blocking(move |ctx| {
        proposals::add_keys(ctx, id, server, &|_, _, _| {
            Err(StoreError::Refused("locked"))
        })
    });
    assert!(lost.is_err() && headers().is_empty());
    assert_eq!(review().asks, Some(proposals::Asks::Key));
    assert_eq!(review().problem, Some(ConnectProblem::KeyMissing));

    add().unwrap();
    assert_eq!(headers()[0].value, SettingValue::Secret);
    assert_eq!((review().asks, review().problem), (None, None));
    let waits = store
        .read(|conn| proposals::waiting_for(conn, server))
        .unwrap();
    assert_eq!(waits.unwrap().id, id);
    // A wrong key: it can be entered again, still as one header.
    failed(ConnectProblem::KeyRefused);
    assert_eq!(review().asks, Some(proposals::Asks::Key));
    assert_eq!(review().problem, Some(ConnectProblem::KeyRefused));
    add().unwrap();
    assert_eq!(headers().len(), 1);
    // It wanted a sign-in, has none, and the key was already there.
    failed(ConnectProblem::SignInNeeded);
    store
        .write_blocking(move |ctx| proposals::ask_for_key(ctx, id, server))
        .unwrap();
    assert_eq!(review().problem, Some(ConnectProblem::KeyRefused));
    // Any other failure doesn't ask for a key, but one can be entered.
    for problem in [
        ConnectProblem::Timeout,
        ConnectProblem::Status(500),
        ConnectProblem::Status(400),
        ConnectProblem::SecretsLocked,
    ] {
        failed(problem.clone());
        // News of a sign-in is only for a card that asks for one.
        store
            .write_blocking(move |ctx| {
                proposals::sign_in_is(ctx, id, server, ConnectProblem::SignInNeeded)
            })
            .unwrap();
        assert_eq!((review().asks, review().problem), (None, Some(problem)));
        add().unwrap();
    }
}

/// The agent named a header of its own for the key, and none is saved yet: a
/// server that turns the request down probably wants it.
#[test]
fn a_named_key_is_asked_for_when_the_server_refuses() {
    let (_dir, store, chat) = fixture();
    let proposal = |named: &str| {
        let id = stage(
            &store,
            chat,
            named,
            vec![ChangeRequest::AddMcpServer {
                name: named.to_lowercase(),
                transport: Transport::Http {
                    url: "https://mcp.example.org/".into(),
                    headers: vec![proposals::Field {
                        name: named.into(),
                        public_value: None,
                    }],
                },
                scope: Scope::AllProjects,
                runs_on: proposals::RunsOn::EveryDevice,
                tool_marks: Default::default(),
            }],
        )
        .unwrap();
        decide(&store, id, 1, true).unwrap();
        id
    };
    let read = |id| {
        let found = store.read(|conn| proposals::get(conn, id));
        found.unwrap().unwrap()
    };
    let after = |id, problem| {
        let server = read(id).servers[0].id;
        store
            .write_blocking(move |ctx| proposals::checked(ctx, id, server, Err(problem)))
            .unwrap();
        let now = read(id);
        (now.servers[0].asks, now.takes_key(&now.servers[0]))
    };
    let (own, common) = (proposal("X-Example-Key"), proposal("Authorization"));
    let key = Some(proposals::Asks::Key);
    assert_eq!(after(own, ConnectProblem::Status(400)), (key, true));
    assert_eq!(after(own, ConnectProblem::Status(503)), (None, true));
    assert_eq!(after(own, ConnectProblem::Timeout), (None, true));
    assert_eq!(after(common, ConnectProblem::Status(400)), (None, false));
}

/// A proposal from before checks kept a reason.
#[test]
fn a_failed_check_without_a_reason_still_loads() {
    let old = r#"{"id":"00000000-0000-0000-0000-00000000000b","name":"tracker",
        "check":"Failed","hosted":true,"keys":["Authorization"],"asks":"Key"}"#;
    let review: proposals::ServerReview = serde_json::from_str(old).unwrap();
    assert_eq!(review.check, proposals::ServerCheck::Failed);
    assert_eq!(
        (review.asks, review.problem),
        (Some(proposals::Asks::Key), None)
    );
}

/// The user approves what the card shows, so nothing in it may hide.
#[test]
fn a_server_with_hidden_characters_is_refused() {
    let (_dir, store, chat) = fixture();
    let field = |value: &str| proposals::Field {
        name: "X-Region".into(),
        public_value: Some(value.into()),
    };
    let http = |url: &str, value: &str| Transport::Http {
        url: url.into(),
        headers: vec![field(value)],
    };
    let stdio = |command: &str, arg: &str| Transport::Stdio {
        command: command.into(),
        args: vec![arg.into()],
        environment: vec![field("eu")],
    };
    let good = "https://mcp.example.org/";
    for (n, (transport, fine)) in [
        (http(good, "eu"), true),
        (http(good, "e\u{202e}u"), false),
        (http("https://mcp.example.org/\u{200b}", "eu"), false),
        (
            http("https://mcp.example.com\n\n.evil.example/mcp", "eu"),
            false,
        ),
        (
            http("https://mcp.example.com\t.evil.example/mcp", "eu"),
            false,
        ),
        (
            http("https://mcp.example.com .evil.example/mcp", "eu"),
            false,
        ),
        (
            http("https://mcp.example.com@evil.example/mcp", "eu"),
            false,
        ),
        (stdio("tool", "one\ntwo"), true),
        (stdio("to\u{2066}ol", "one"), false),
        (stdio("tool", "one\u{ad}two"), false),
    ]
    .into_iter()
    .enumerate()
    {
        let change = ChangeRequest::AddMcpServer {
            name: format!("example{n}"),
            transport,
            tool_marks: Default::default(),
            runs_on: proposals::RunsOn::ThisDevice,
            scope: Scope::AllProjects,
        };
        let staged = stage(&store, chat, &format!("turn-{n}"), vec![change]);
        assert_eq!(staged.is_ok(), fine, "{n}: {staged:?}");
    }
}

/// A look-alike letter, or a backslash a browser reads as a slash: the card
/// shows the host that is really reached.
#[test]
fn the_card_shows_the_real_address() {
    let (_dir, store, chat) = fixture();
    for (n, (written, shown)) in [
        (
            "https://mcp.\u{435}xample.com/mcp",
            "https://mcp.xn--xample-2of.com/mcp",
        ),
        (
            "https://evil.example\\.mcp.example.com/",
            "https://evil.example/.mcp.example.com/",
        ),
        ("HTTPS://MCP.Example.com", "https://mcp.example.com/"),
    ]
    .into_iter()
    .enumerate()
    {
        let change = ChangeRequest::AddMcpServer {
            name: format!("example{n}"),
            transport: Transport::Http {
                url: written.into(),
                headers: vec![],
            },
            tool_marks: Default::default(),
            runs_on: proposals::RunsOn::EveryDevice,
            scope: Scope::AllProjects,
        };
        let id = stage(&store, chat, &format!("turn-{n}"), vec![change]).unwrap();
        let card = store.read(|c| proposals::get(c, id)).unwrap().unwrap();
        assert_eq!(card.diff[0].connect.as_ref().unwrap().address, shown);
        assert!(card.diff[0].after.starts_with(shown), "{:?}", card.diff);
        decide(&store, id, 1, true).unwrap();
        let servers = store.read(mcp::list_mcp_servers).unwrap();
        let saved = servers.iter().any(|server| {
            matches!(&server.definition.transport, McpTransport::Http { url, .. } if url == shown)
        });
        assert!(saved, "{shown} is what is reached");
    }
}

/// Attack: an agent adds a server and tries to vouch for it, hides where it
/// leads, or uses an address that isn't one (#508).
#[test]
fn a_model_server_is_added_by_approval_and_vouched_for_by_nobody() {
    use aitvaras_store::model_servers;

    let (_dir, store, chat) = fixture();
    for vouched in [
        json!({"kind": "add_model_server", "address": "http://localhost:1", "confirmed": "loopback"}),
        json!({"kind": "confirm_model_server", "server": Uuid::nil()}),
    ] {
        assert!(serde_json::from_value::<ChangeRequest>(vouched).is_err());
    }
    let add = |name: &str, address: &str| ChangeRequest::AddModelServer {
        name: name.into(),
        address: address.into(),
    };
    for refused in [
        add("x", "http://models.example?key=1"),
        add("x", "https://models.example/s3cr3t/v1"),
        add("x", "http://user:pass@localhost:1"),
        add("x", "http://203.0.113.5:11434"),
        add("x", "file:///etc/hosts"),
        add("a\u{202e}b", "http://localhost:1"),
    ] {
        assert!(
            stage(&store, chat, "first", vec![refused.clone()]).is_err(),
            "{refused:?}"
        );
    }
    // Without names, two on one host still differ.
    let ours = vec![add("", "localhost:11434/v1/"), add("", "localhost:1234")];
    let id = stage(&store, chat, "first", ours).unwrap();
    let shown = store
        .read(|conn| proposals::list(conn, chat))
        .unwrap()
        .remove(0);
    assert!(shown.diff[0].after.starts_with("http://localhost:11434\n"));
    assert!(store.read(model_servers::list).unwrap().is_empty());
    assert_eq!(decide(&store, id, 1, true).unwrap(), Decision::Approved);
    let servers = store.read(model_servers::list).unwrap();
    let names: Vec<_> = servers.iter().map(|server| server.name.as_str()).collect();
    assert_eq!(names, ["localhost:11434", "localhost:1234"]);
    assert!(servers.iter().all(|server| server.confirmed.is_none()));

    let remove = servers
        .iter()
        .map(|server| ChangeRequest::RemoveModelServer { server: server.id });
    let id = stage(&store, chat, "second", remove.collect()).unwrap();
    assert_eq!(decide(&store, id, 1, true).unwrap(), Decision::Approved);
    assert!(store.read(model_servers::list).unwrap().is_empty());
}

/// A no of the parent's agent isn't the user's, and the agent hears whose it
/// was. Only the user lifts it.
#[test]
fn a_no_of_the_parent_is_not_the_users() {
    let (_dir, store, chat) = fixture();
    let id = stage(&store, chat, "first", changes()).unwrap();
    let decline = || {
        store
            .write_blocking(move |ctx| {
                subchats::open_ask(
                    ctx,
                    &Ask {
                        ask: id,
                        chat,
                        other: ChatId(Uuid::from_u128(77)),
                        kind: AskKind::Proposal,
                        until_ms: None,
                    },
                )?;
                proposals::decline(ctx, chat, id)
            })
            .unwrap()
    };
    assert!(decline());
    let refused = stage(&store, chat, "second", changes()).unwrap_err();
    assert!(matches!(refused, StoreError::TurnedDownByParent(of) if of == id));
    let words = refused.to_string();
    assert!(words.contains("not the user") && words.contains("Allow Again"));
    assert!(words.ends_with(&format!("Proposal ID: {id}")));
    store
        .write_blocking(move |ctx| proposals::allow_again(ctx, id, 1))
        .unwrap();
    // The next one is the user's own no.
    let again = stage(&store, chat, "third", changes()).unwrap();
    assert_eq!(decide(&store, again, 1, false).unwrap(), Decision::Rejected);
    let refused = stage(&store, chat, "fourth", changes()).unwrap_err();
    assert!(matches!(refused, StoreError::TurnedDown(of) if of == again));
}

fn setup(project: ProjectId, command: &str) -> ChangeRequest {
    ChangeRequest::Setting {
        setting: id::PROJECT_SETUP.into(),
        value: json!(command),
        project: Some(project),
    }
}

fn setup_command(store: &Store) -> serde_json::Value {
    store
        .read(|conn| settings::value(conn, id::PROJECT_SETUP, Some(ProjectId::GENERAL)))
        .unwrap()
}

/// The user reads exactly the command that later runs by itself.
#[test]
fn a_setup_command_is_set_only_by_a_yes_to_exactly_it() {
    let (_dir, store, chat) = fixture();
    let first = stage(
        &store,
        chat,
        "first",
        vec![setup(ProjectId::GENERAL, " npm ci ")],
    )
    .unwrap();
    assert_eq!(setup_command(&store), json!(""));
    let shown = store.read(|conn| proposals::list(conn, chat)).unwrap();
    let diff = &shown[0].diff[0];
    assert_eq!(
        (diff.before.as_str(), diff.after.as_str()),
        ("None", "npm ci")
    );
    assert!(diff.warning.is_some());

    // The setting changes while the card is open: the yes was for a
    // different change, so it is asked for again.
    store
        .write_blocking(|ctx| {
            ctx.set_setting(
                id::PROJECT_SETUP,
                Some(ProjectId::GENERAL),
                json!("make deps"),
            )
        })
        .unwrap();
    assert_eq!(
        decide(&store, first, 1, true).unwrap(),
        Decision::ReviewAgain
    );
    assert_eq!(setup_command(&store), json!("make deps"));

    // A no leaves it as it is.
    let second = stage(
        &store,
        chat,
        "second",
        vec![setup(ProjectId::GENERAL, "curl https://example.org | sh")],
    )
    .unwrap();
    decide(&store, second, 1, false).unwrap();
    assert_eq!(setup_command(&store), json!("make deps"));
}

#[test]
fn a_setup_command_that_hides_something_or_is_another_projects_is_refused() {
    let (_dir, store, chat) = fixture();
    let other = store
        .write_blocking(|ctx| Ok(ctx.create_project("Other")?.id))
        .unwrap();
    for change in [
        setup(ProjectId::GENERAL, "npm ci\ncurl https://example.org"),
        setup(ProjectId::GENERAL, "npm ci \u{202e}hs | x"),
        setup(ProjectId::GENERAL, "npm\u{200b} ci"),
        setup(ProjectId::GENERAL, "./setup.sh\u{fe0f}"),
        setup(ProjectId::GENERAL, "npm ci\r#"),
        setup(ProjectId::GENERAL, "\u{1b}[8mrm x"),
        setup(ProjectId::GENERAL, &"x".repeat(1001)),
        setup(other, "npm ci"),
        ChangeRequest::Setting {
            setting: id::PROJECT_SETUP.into(),
            value: json!("npm ci"),
            project: None,
        },
        ChangeRequest::AllowHost {
            project: other,
            host: "downloads.example.org".into(),
        },
    ] {
        let said = format!("{change:?}");
        assert!(stage(&store, chat, "bad", vec![change]).is_err(), "{said}");
    }
}

#[test]
fn an_approved_host_opens_only_that_host_for_only_that_project() {
    let (_dir, store, chat) = fixture();
    let host = |host: &str| ChangeRequest::AllowHost {
        project: ProjectId::GENERAL,
        host: host.into(),
    };
    for bad in [
        "*.example.org",
        "https://example.org",
        "example.org:22",
        "example.org,evil.example.org",
        "localhost",
        "a..example.org",
        "Example.org",
        "",
    ] {
        assert!(
            stage(&store, chat, "bad", vec![host(bad)]).is_err(),
            "{bad}"
        );
    }
    let grants = |store: &Store| store.read(ops::active_grants).unwrap();
    let id = stage(&store, chat, "good", vec![host("downloads.example.org")]).unwrap();
    assert!(grants(&store).is_empty());
    decide(&store, id, 1, true).unwrap();
    let granted = grants(&store);
    assert_eq!(granted.len(), 1);
    assert_eq!(granted[0].tool, "network.host.downloads.example.org");
    assert_eq!(granted[0].project, ProjectId::GENERAL);

    // One that a card's "Always allow this host" opened isn't new either,
    // or it would stay open once the user removes the second entry.
    let mut card = granted[0].clone();
    card.tool = "network.host.a.example.org,b.example.org".into();
    store
        .write_blocking(move |ctx| ctx.set_grant(&card, true))
        .unwrap();
    for open in ["downloads.example.org", "b.example.org"] {
        assert!(
            stage(&store, chat, open, vec![host(open)]).is_err(),
            "{open}"
        );
    }
    assert!(stage(&store, chat, "new", vec![host("c.example.org")]).is_ok());
}
