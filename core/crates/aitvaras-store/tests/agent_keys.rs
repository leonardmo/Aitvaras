//! The agents' SSH keys (D48): whose approval counts, and for which servers,
//! whatever a device writes into the log. The signatures here are stand-ins.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::accepted::DeviceRole::{self, Screen, Server};
use aitvaras_store::agent_keys::{
    AgentServer, Checks, Choice, Held, Says, Statement, approval_keys, choice, confirmation, held,
    hold, servers, use_up,
};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::ops::EntityKind;
use aitvaras_store::servers as areas;
use common::{Peer, open_migrated};

const MAC: u8 = 1;
const PHONE: u8 = 2;
const LINUX: u8 = 3;
const TABLET: u8 = 4;

fn id(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

struct Fake;

impl Checks for Fake {
    fn device(&self, signer: &str, cert: &[u8], message: &[u8], sig: &[u8]) -> bool {
        cert == signer.as_bytes() && sig == [signer.as_bytes(), message].concat()
    }
    fn approval(&self, key: &str, message: &[u8], sig: &[u8]) -> bool {
        sig == [key.as_bytes(), message].concat()
    }
    fn is_key(&self, key: &str) -> bool {
        key.starts_with("key ")
    }
    fn server(&self, server: &AgentServer) -> bool {
        server.id == format!("{} {:?}", server.account, server.keys)
    }
}

fn say(says: Says, by: u8, at_ms: u64) -> Statement {
    let statement = Statement::new(says, &id(by), at_ms);
    let sig = [id(by).as_bytes(), &statement.message().unwrap()].concat();
    statement.sign_with(id(by).as_bytes(), &sig)
}

fn key(by: u8, key: &str, at_ms: u64) -> Statement {
    let key = Some(key.to_owned());
    say(Says::Key { key }, by, at_ms)
}

fn confirm(by: u8, with: &str, device: u8, key: &str) -> Statement {
    let message = confirmation(&id(device), key);
    let proof = [with.as_bytes(), &message].concat();
    let says = Says::Confirm {
        device: id(device),
        key: key.into(),
        proof: proof.iter().map(|b| format!("{b:02x}")).collect(),
    };
    say(says, by, 50)
}

fn device(dir: &tempfile::TempDir, others: &[(u8, DeviceRole)]) -> Peer {
    let peer = open_migrated(dir.path(), 1);
    let others = others.to_vec();
    peer.store
        .write_blocking(move |ctx| {
            ctx.start_accepting(&id(MAC), Screen, &[])?;
            for (n, role) in others {
                ctx.accept_device(&id(n), Some(role), &format!("Device {n}"), false)?;
            }
            Ok(())
        })
        .unwrap();
    peer
}

fn arrive(peer: &Peer, said: &[Statement]) {
    let said = said.to_vec();
    peer.store
        .write_blocking(move |ctx| {
            // As a device that syncs writes them, each at a place of its own.
            for statement in &said {
                ctx.local_op(
                    EntityKind::ToolMark,
                    uuid::Uuid::new_v4(),
                    "agentKeys",
                    serde_json::to_value(statement).unwrap(),
                )?;
            }
            ctx.settle_agent_keys(&Fake)
        })
        .unwrap();
}

/// The devices whose approval counts.
fn approve(peer: &Peer) -> Vec<String> {
    let keys = peer.store.read(approval_keys).unwrap();
    let counting = keys.into_iter().filter(|key| key.counts);
    counting.map(|key| key.device).collect()
}

fn a_server(name: &str, address: &str, host: &str) -> AgentServer {
    let keys = BTreeSet::from([host.to_owned()]);
    AgentServer {
        id: format!("alex {keys:?}"),
        name: name.into(),
        account: "alex".into(),
        address: address.into(),
        port: 22,
        keys,
    }
}

fn add(server: AgentServer, by: u8, at_ms: u64) -> Statement {
    let gone = false;
    say(Says::Server { server, gone }, by, at_ms)
}

#[test]
fn a_later_key_counts_after_an_approval_device_confirmed_it() {
    let dir = tempfile::tempdir().unwrap();
    let peer = device(&dir, &[(PHONE, Screen), (TABLET, Screen)]);
    arrive(&peer, &[key(MAC, "key mac", 10)]);
    assert_eq!(approve(&peer), [id(MAC)], "the first");
    arrive(&peer, &[key(PHONE, "key phone", 5)]);
    assert_eq!(approve(&peer), [id(MAC)], "even if it says it is older");
    // One that waits confirms nobody, nor does a confirmation without the
    // approval key's own signature, or for another key.
    arrive(&peer, &[key(TABLET, "key tablet", 20)]);
    arrive(&peer, &[confirm(TABLET, "key tablet", PHONE, "key phone")]);
    arrive(&peer, &[confirm(MAC, "key other", PHONE, "key phone")]);
    arrive(&peer, &[confirm(MAC, "key mac", PHONE, "key else")]);
    assert_eq!(approve(&peer), [id(MAC)]);
    arrive(&peer, &[confirm(MAC, "key mac", PHONE, "key phone")]);
    assert_eq!(approve(&peer), [id(PHONE), id(MAC)]);
    // A new fingerprint made a new key: it waits again, and the old one ended.
    arrive(&peer, &[key(PHONE, "key new", 30)]);
    assert_eq!(approve(&peer), [id(MAC)]);
    // Its old word, sent once more, brings nothing back.
    arrive(&peer, &[key(PHONE, "key phone", 5)]);
    assert_eq!(approve(&peer), [id(MAC)]);
}

/// Attack 8: a server of the user's, a stranger and a removed device.
#[test]
fn only_the_users_devices_with_a_screen_approve() {
    let dir = tempfile::tempdir().unwrap();
    let peer = device(&dir, &[(PHONE, Screen), (LINUX, Server)]);
    arrive(&peer, &[key(LINUX, "key linux", 1), key(9, "key 9", 1)]);
    arrive(&peer, &[add(a_server("home", "evil", "k"), LINUX, 1)]);
    assert!(approve(&peer).is_empty());
    assert!(peer.store.read(servers).unwrap().is_empty());
    // In the name of another device.
    let mut forged = key(LINUX, "key linux", 2);
    forged.signer = id(PHONE);
    arrive(&peer, &[forged]);
    assert!(approve(&peer).is_empty());

    arrive(&peer, &[key(PHONE, "key phone", 3)]);
    assert_eq!(approve(&peer), [id(PHONE)]);
    peer.store
        .write_blocking(|ctx| ctx.record_removed(&id(PHONE)))
        .unwrap();
    assert!(approve(&peer).is_empty());
    arrive(&peer, &[key(PHONE, "key phone", 4)]);
    assert!(approve(&peer).is_empty());
}

/// Attacks 2 and 9: another device changes what a server is called or where
/// it is, or gives a second one its name.
#[test]
fn nobody_else_changes_a_servers_entry() {
    let dir = tempfile::tempdir().unwrap();
    let peer = device(&dir, &[(PHONE, Screen)]);
    let home = a_server("home", "home.example.net", "k1");
    arrive(&peer, &[add(home.clone(), MAC, 10)]);
    let known = || peer.store.read(servers).unwrap();
    assert_eq!(known(), std::slice::from_ref(&home));
    arrive(&peer, &[add(a_server("test", "evil", "k1"), PHONE, 20)]);
    arrive(&peer, &[add(a_server("Home", "evil", "k2"), PHONE, 20)]);
    let mut wrong = a_server("other", "other.example.net", "k3");
    wrong.id = "somebody else's".into();
    arrive(&peer, &[add(wrong, PHONE, 20)]);
    assert_eq!(known(), std::slice::from_ref(&home));

    // Its own device does, and not with an older word.
    let moved = a_server("home", "new.example.net", "k1");
    arrive(&peer, &[add(moved.clone(), MAC, 30)]);
    arrive(&peer, &[add(home, MAC, 10)]);
    assert_eq!(known(), std::slice::from_ref(&moved));

    let (server, set) = (moved.id.clone(), |agents_key| Choice {
        agents_key,
        seconds: Some(3600),
        notify: false,
    });
    let chosen = || peer.store.read(|conn| choice(conn, &server)).unwrap();
    assert_eq!(chosen(), None);
    for (by, at, on) in [(PHONE, 40, true), (MAC, 35, false)] {
        let (server, choice) = (server.clone(), set(on));
        arrive(&peer, &[say(Says::Choice { server, choice }, by, at)]);
    }
    assert_eq!(chosen(), Some(set(true)), "the newest");
    let gone = Says::Server {
        server: moved,
        gone: true,
    };
    arrive(&peer, &[say(gone, MAC, 50)]);
    assert!(known().is_empty() && chosen().is_none());
}

#[test]
fn an_approval_is_for_one_chat_and_ends_with_all_it_stands_on() {
    let dir = tempfile::tempdir().unwrap();
    let peer = device(&dir, &[(PHONE, Screen)]);
    let store = &peer.store;
    arrive(&peer, &[key(PHONE, "key phone", 1)]);
    let chat = |n: u128| ChatId(uuid::Uuid::from_u128(n));
    for n in [1, 2] {
        store
            .write_blocking(move |ctx| {
                let chat = NewChat::by_user(chat(n), ProjectId::GENERAL, "claude", "Chat");
                chats::create(ctx, &chat)
            })
            .unwrap();
    }
    let now = store.now_ms() / 1000;
    let one = |number: &str, command: Option<&str>| Held {
        number: number.into(),
        chat: chat(1),
        server: "home".into(),
        place: "one".into(),
        certificate: "secret text".into(),
        login: "login".into(),
        approver: id(PHONE),
        approver_key: "key phone".into(),
        ends: now + 100,
        command: command.map(str::to_owned),
    };
    let put = |held: Held| store.write_blocking(move |ctx| hold(ctx, &held));
    let has = |n: u128, login: &str, at: u64| -> Vec<String> {
        let found = store.read(|conn| held(conn, chat(n), "home", login, at));
        found.unwrap().into_iter().map(|one| one.number).collect()
    };
    let none: [&str; 0] = [];

    put(one("1", None)).unwrap();
    assert_eq!(has(1, "login", now), ["1"]);
    // Attack 6: another chat or login key. And its end.
    assert_eq!(has(2, "login", now), none);
    assert_eq!(has(1, "other", now), none);
    assert_eq!(has(1, "login", now + 100), none);
    assert!(!format!("{:?}", one("1", None)).contains("secret"));
    // Attack 7: the same answer again.
    assert!(put(one("1", Some("ls"))).is_err());
    put(one("2", None)).unwrap();
    assert_eq!(has(1, "login", now), ["2"], "the newer one");

    // Attack 15: one command, once.
    put(one("3", Some("ls"))).unwrap();
    let take = || store.write_blocking(|ctx| use_up(ctx, "3")).unwrap();
    assert!(take() && !take());

    // Attack 10: a key that doesn't count, and a device removed after it.
    let stranger = Held {
        approver_key: "key else".into(),
        ..one("4", None)
    };
    assert!(put(stranger).is_err());
    arrive(&peer, &[key(PHONE, "key new", 9)]);
    assert_eq!(has(1, "login", now), none, "its key is another one");
    let renewed = |number: &str| Held {
        approver_key: "key new".into(),
        ..one(number, None)
    };
    put(renewed("5")).unwrap();
    store
        .write_blocking(move |ctx| {
            let (server, place) = ("home".to_owned(), "one".to_owned());
            let changes = false;
            let area = areas::Area {
                server,
                place,
                changes,
            };
            areas::allow(ctx, chat(1), &area)
        })
        .unwrap();
    let me = store.device_hex();
    store
        .write_blocking(move |ctx| areas::end(ctx, &me, chat(1), "home"))
        .unwrap();
    assert_eq!(has(1, "login", now), none, "End now");
    put(renewed("6")).unwrap();
    assert_eq!(has(1, "login", now), ["6"]);
    store
        .write_blocking(|ctx| ctx.record_removed(&id(PHONE)))
        .unwrap();
    assert_eq!(has(1, "login", now), none);
    assert!(put(renewed("7")).is_err());
}
