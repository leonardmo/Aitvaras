//! The agents' own key (D48) with the real `ssh` and a throwaway `sshd`, which
//! also lets in the user's own key: nothing may ever use that one instead.

use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use aitvaras_chat::servers::{CannotSign, KeyAsk, Pick, key_asks, prepare};
use aitvaras_ssh_keys::{Approver, KeyError, ServerId};
use aitvaras_store::accepted::DeviceRole;
use aitvaras_store::agent_keys::{AgentServer, Checks, Choice, Says, Statement};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};

use super::real::{Server, free_port, new_key, server};
use super::*;

/// The signatures of devices are tested with their records.
struct Trusting;

impl Checks for Trusting {
    fn device(&self, _: &str, _: &[u8], _: &[u8], _: &[u8]) -> bool {
        true
    }
    fn approval(&self, _: &str, _: &[u8], _: &[u8]) -> bool {
        true
    }
    fn is_key(&self, key: &str) -> bool {
        Approver::from_text(key).is_ok()
    }
    fn server(&self, server: &AgentServer) -> bool {
        ServerId::new(&server.account, &server.keys).as_str() == server.id
    }
}

fn device(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

const MAC: u8 = 1;
const PHONE: u8 = 2;

struct Own {
    w: World,
    phone: SigningKey,
    user: String,
    id: ServerId,
    port: u16,
    _running: Server,
}

/// A world whose server takes the phone's approvals, and the user's own key.
async fn own() -> Option<Own> {
    let mut w = world().await;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    w.clock.set_ms(u64::try_from(now.as_millis()).unwrap());
    let port = free_port();
    let host = new_key(&w.root.join("host"));
    let own = new_key(&w.root.join("id"));
    let out = std::process::Command::new("id")
        .arg("-un")
        .output()
        .unwrap();
    let user = String::from_utf8(out.stdout).unwrap().trim().to_owned();
    let phone = SigningKey::from_slice(&[7; 32]).unwrap();
    let approver = Approver::from_point(phone.verifying_key().to_sec1_point(false).as_bytes());
    let approver = approver.unwrap();
    let keys = BTreeSet::from([host.clone()]);
    let id = ServerId::new(&user, &keys);
    std::fs::write(
        w.root.join("authorized"),
        format!("{own}\n{}\n", approver.line(&id, "Pixel")),
    )
    .unwrap();
    let running = server(&w.root, port, &w.root.join("host"))?;
    let root = w.root.display();
    std::fs::write(
        w.root.join("config"),
        format!(
            "Host home\n  HostName 127.0.0.1\n  Port {port}\n  User {user}\n  \
             IdentityFile {root}/id\n  UserKnownHostsFile {root}/known_hosts\n  \
             GlobalKnownHostsFile {root}/none\n"
        ),
    )
    .unwrap();
    std::fs::write(
        w.root.join("known_hosts"),
        format!("[127.0.0.1]:{port} {host}\n"),
    )
    .unwrap();
    let env = vec![("HOME".to_owned(), root.to_string())];
    let ssh = Ssh::at("/usr/bin/ssh".into(), w.root.join("config"), env).also_here();
    w.tools = w.tools.clone().with_ssh(ssh);
    w.store
        .write(|ctx| {
            ctx.start_accepting(&device(MAC), DeviceRole::Screen, &[])?;
            ctx.accept_device(&device(PHONE), Some(DeviceRole::Screen), "Pixel", false)
        })
        .await
        .unwrap();
    let own = Own {
        w,
        phone,
        user: user.clone(),
        id: id.clone(),
        port,
        _running: running,
    };
    let key = Some(approver.text());
    own.say(PHONE, 1, Says::Key { key }).await;
    let server = AgentServer {
        id: id.as_str().into(),
        name: "home".into(),
        account: user,
        address: "127.0.0.1".into(),
        port,
        keys,
    };
    own.say(
        MAC,
        1,
        Says::Server {
            server,
            gone: false,
        },
    )
    .await;
    own.use_it(true, 2).await;
    Some(own)
}

impl Own {
    async fn say(&self, by: u8, at_ms: u64, says: Says) {
        let statement = Statement::new(says, &device(by), at_ms);
        self.w
            .store
            .write(move |ctx| {
                ctx.say_about_agent_keys(&statement)?;
                ctx.settle_agent_keys(&Trusting)
            })
            .await
            .unwrap();
    }

    async fn use_it(&self, agents_key: bool, at_ms: u64) {
        let server = self.id.as_str().to_owned();
        let choice = Choice {
            agents_key,
            seconds: Some(3600),
            notify: false,
        };
        self.say(MAC, at_ms, Says::Choice { server, choice }).await;
    }

    /// The user's check on the phone.
    fn sign(&self, ask: &KeyAsk, pick: Pick) -> String {
        let prepared = prepare(&self.w.store, &device(PHONE), ask, pick).unwrap();
        let shown = &prepared.server;
        assert_eq!((shown.name.as_str(), shown.port), ("home", self.port));
        assert_eq!(shown.account, self.user);
        let signature: Signature = self.phone.sign(&prepared.to_sign().unwrap());
        prepared.finish(signature.to_der().as_bytes()).unwrap()
    }

    fn asked(card: &ApprovalCard) -> KeyAsk {
        let mut asks = key_asks(&card.detail);
        assert_eq!(asks.len(), 1, "{}", card.detail);
        asks.remove(0).1
    }

    /// Answers the next card, with the phone's approval.
    async fn approve(&self, pick: Pick, scope: ApprovalScope) -> (KeyAsk, String) {
        let card = self.w.card().await;
        let ask = Self::asked(&card);
        let text = self.sign(&ask, pick);
        self.w.tools.take_approval(&ask, &text).await.unwrap();
        self.w.engine.approve(card.id, scope).await.unwrap();
        (ask, text)
    }

    /// Lets the chat work there, and gives it an approval for an hour.
    async fn allow(&self) {
        let call = self
            .w
            .call_as(self.w.chat, ASK_SERVER_TOOL, ask("change"), None);
        let (result, _) = tokio::join!(call, self.approve(Pick::Time, CHANGE));
        assert!(matches!(result, CallResult::Succeeded(_)), "{result:?}");
    }

    /// How often somebody signed in with the user's own key, or the agents'.
    fn sign_ins(&self, certificate: bool) -> usize {
        let log = std::fs::read_to_string(self.w.root.join("sshd.log")).unwrap();
        log.lines()
            .filter(|line| line.contains("Accepted publickey"))
            .filter(|line| line.contains("-CERT ") == certificate)
            .count()
    }
}

fn said(result: &CallResult) -> &str {
    match result {
        CallResult::Succeeded(output) => &output.summary,
        CallResult::Failed(why) => why,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn one_approval_opens_one_server_for_one_chat_until_it_ends() {
    let Some(own) = own().await else { return };
    let w = &own.w;
    own.allow().await;
    assert!(w.runs("echo one").await.contains("one"));
    assert!(w.runs("echo two").await.contains("two"));
    assert_eq!((own.sign_ins(true), own.sign_ins(false)), (1, 0));

    // Attack 6: another chat, which may always work there, has no approval.
    let other = w.other_chat(9, true).await;
    let area = w.area().unwrap();
    w.store
        .write(move |ctx| servers::allow(ctx, other, &area))
        .await
        .unwrap();
    let input = json!({ "server": NAME, "command": "echo other" });
    let call = w.call_as(other, SERVER_TOOL, input, None);
    let no = async {
        let card = w.card().await;
        Own::asked(&card);
        w.engine.deny(card.id, None).await.unwrap();
    };
    let (result, ()) = tokio::join!(call, no);
    assert!(!matches!(result, CallResult::Succeeded(_)), "{result:?}");
    // It doesn't ask again and again.
    let input = json!({ "server": NAME, "command": "echo again" });
    let again = w.call_as(other, SERVER_TOOL, input, None).await;
    assert!(said(&again).contains("turned this down"), "{again:?}");

    // Attack 14: the time is over while the connection is open.
    w.clock.advance_ms(3600 * 1000);
    w.closed().await;
    let no = async {
        let card = w.card().await;
        Own::asked(&card);
        w.engine.deny(card.id, None).await.unwrap();
    };
    let (result, ()) = tokio::join!(w.run("echo later"), no);
    assert!(!matches!(result, CallResult::Succeeded(_)), "{result:?}");
    assert_eq!(own.sign_ins(true), 1);

    // Attack 10: the phone is removed. (The real server has the real time.)
    w.clock.set_ms(w.store.now_ms() - 3600 * 1000);
    assert!(w.runs("echo back").await.contains("back"));
    w.store
        .write(|ctx| ctx.record_removed(&device(PHONE)))
        .await
        .unwrap();
    w.closed().await;
    assert_eq!(own.sign_ins(false), 0);
}

/// Attack 1: whatever answers the card, without an approval nothing runs.
#[tokio::test]
async fn no_other_yes_replaces_the_approval() {
    let Some(own) = own().await else { return };
    let w = &own.w;
    w.allow(CHANGE).await;
    for mode in [Mode::Ask, Mode::Auto, Mode::FullAccess] {
        w.set_mode(mode);
        w.writes("Go on").await;
        let input = json!({ "server": NAME, "command": "echo x" });
        let call = w.call_as(w.chat, SERVER_TOOL, input, Some(ReviewVerdict::Allow));
        let plain_yes = async {
            let card = w.card().await;
            let ask = Own::asked(&card);
            w.engine
                .approve(card.id, ApprovalScope::Once)
                .await
                .unwrap();
            ask
        };
        let (result, ask) = tokio::join!(call, plain_yes);
        assert!(said(&result).contains("Nothing ran there"), "{result:?}");
        // Attack 7: the approval comes after its card.
        let late = own.sign(&ask, Pick::Time);
        let late = w.tools.take_approval(&ask, &late).await;
        assert_eq!(late, Err(KeyError::Mismatch));
    }
    assert_eq!((own.sign_ins(true), own.sign_ins(false)), (0, 0));
}

/// Attack 15.
#[tokio::test]
async fn an_approval_for_one_command_runs_it_once() {
    let Some(own) = own().await else { return };
    let w = &own.w;
    w.allow(CHANGE).await;
    let once = || own.approve(Pick::OnlyThisCommand, ApprovalScope::Once);
    let (result, (ask, text)) = tokio::join!(w.run("echo \"it's\" one"), once());
    assert!(said(&result).contains("it's one"), "{result:?}");
    w.closed().await;
    let twice = w.tools.take_approval(&ask, &text).await;
    assert_eq!(twice, Err(KeyError::Mismatch));
    // The same again asks again.
    let (result, _) = tokio::join!(w.run("echo \"it's\" one"), once());
    assert!(said(&result).contains("it's one"), "{result:?}");
    assert_eq!((own.sign_ins(true), own.sign_ins(false)), (2, 0));
}

/// Attacks 3, 5 and 7: an approval for something else than the card asked.
#[tokio::test]
async fn only_the_answer_to_this_question_counts() {
    let Some(own) = own().await else { return };
    let w = &own.w;
    w.allow(CHANGE).await;
    let forged = async {
        let card = w.card().await;
        let ask = Own::asked(&card);
        let with = |name: &str, value: Value| -> KeyAsk {
            let mut json = json!(ask);
            json[name] = value;
            serde_json::from_value(json).unwrap()
        };
        for (name, value) in [
            ("number", json!(5)),
            ("seconds", json!(7 * 24 * 3600)),
            ("command", json!("echo more")),
        ] {
            let pick = match name {
                "command" => Pick::OnlyThisCommand,
                _ => Pick::Time,
            };
            let text = own.sign(&with(name, value), pick);
            let taken = w.tools.take_approval(&ask, &text).await;
            assert_eq!(taken, Err(KeyError::Mismatch), "{name}");
        }
        // The phone signs none that is too long, hides something, or is for a
        // server it doesn't have; the Mac here has no approval key.
        let refuses = |by: u8, ask: &KeyAsk, pick: Pick| {
            prepare(&w.store, &device(by), ask, pick).err().unwrap()
        };
        let long = with("seconds", json!(8 * 24 * 3600));
        assert_eq!(refuses(PHONE, &long, Pick::Time), CannotSign::Ask);
        let hides = with("command", json!("echo a\u{202e}b"));
        assert_eq!(
            refuses(PHONE, &hides, Pick::OnlyThisCommand),
            CannotSign::Ask
        );
        let elsewhere = with("server", json!(ServerId::new("root", &BTreeSet::new())));
        assert_eq!(
            refuses(PHONE, &elsewhere, Pick::Time),
            CannotSign::UnknownServer
        );
        assert_eq!(refuses(MAC, &ask, Pick::Time), CannotSign::NoKey);
        // Signed by another key.
        let stranger = SigningKey::from_slice(&[9; 32]).unwrap();
        let prepared = prepare(&w.store, &device(PHONE), &ask, Pick::Time).unwrap();
        let signature: Signature = stranger.sign(&prepared.to_sign().unwrap());
        let text = prepared.finish(signature.to_der().as_bytes());
        assert!(text.is_err());
        w.engine.deny(card.id, None).await.unwrap();
    };
    let (result, ()) = tokio::join!(w.run("echo x"), forged);
    assert!(!matches!(result, CallResult::Succeeded(_)), "{result:?}");
    assert_eq!((own.sign_ins(true), own.sign_ins(false)), (0, 0));
}

/// Attack 13: the server turns the agents' key down, or shows another
/// identity. The user's own key would get in.
#[tokio::test]
async fn the_users_own_key_never_steps_in() {
    let Some(own) = own().await else { return };
    let w = &own.w;
    own.allow().await;
    let lines = std::fs::read_to_string(w.root.join("authorized")).unwrap();
    let only_theirs = lines.lines().next().unwrap();
    std::fs::write(w.root.join("authorized"), format!("{only_theirs}\n")).unwrap();
    let why = w.fails("echo x").await;
    assert!(why.contains("didn't accept the agents' own key"), "{why}");
    assert_eq!((own.sign_ins(true), own.sign_ins(false)), (0, 0));

    // This device comes to know another key for it.
    std::fs::write(
        w.root.join("known_hosts"),
        format!("[127.0.0.1]:{} {}\n", own.port, key(4)),
    )
    .unwrap();
    let why = w.refused(w.chat, ask("look")).await;
    assert!(why.contains("its host key isn't the one"), "{why}");

    // Only the user's switch changes whose key it is, and that ends the yes.
    let host = std::fs::read_to_string(w.root.join("host.pub")).unwrap();
    let host = host.trim().rsplit_once(' ').unwrap().0;
    std::fs::write(
        w.root.join("known_hosts"),
        format!("[127.0.0.1]:{} {host}\n", own.port),
    )
    .unwrap();
    own.use_it(false, 3).await;
    let why = w.fails("echo x").await;
    assert!(!why.contains("agents' own key"), "{why}");
    assert_eq!(own.sign_ins(false), 0);
}

/// Full access asks for the approval too, and "End now" takes it away there.
#[tokio::test]
async fn an_end_in_full_access_takes_the_approval() {
    let Some(own) = own().await else { return };
    let w = &own.w;
    w.set_mode(Mode::FullAccess);
    for n in 1..=2 {
        let (result, _) = tokio::join!(
            w.run("echo in"),
            own.approve(Pick::Time, ApprovalScope::Once)
        );
        assert!(said(&result).contains("in"), "{result:?}");
        assert!(w.runs("echo more").await.contains("more"));
        assert_eq!((own.sign_ins(true), own.sign_ins(false)), (n, 0));
        w.end().await;
        w.closed().await;
    }
}

/// Settings → Agent keys: looking a server up, and the test before its use.
#[tokio::test]
async fn a_server_is_looked_up_and_tested_with_one_check() {
    let Some(own) = own().await else { return };
    let w = &own.w;
    own.use_it(false, 3).await;
    let found = w.tools.look_up("home").await.unwrap();
    assert_eq!(found.id, own.id.as_str());
    assert_eq!((found.account.as_str(), found.port), (&*own.user, own.port));
    for name in ["-oProxyCommand=x", "a b", ""] {
        assert!(w.tools.look_up(name).await.is_err(), "{name}");
    }

    let ask = w.tools.ask_test(own.id.as_str()).unwrap();
    let text = own.sign(&ask, Pick::OnlyThisCommand);
    w.tools.test(&ask, &text).await.unwrap();
    assert_eq!((own.sign_ins(true), own.sign_ins(false)), (1, 0));
    // Attack 7: once. And it is no approval for a chat.
    assert!(w.tools.test(&ask, &text).await.is_err());
    assert!(w.tools.take_approval(&ask, &text).await.is_err());

    // The server doesn't have the lines: the user's own key never steps in.
    let file = w.root.join("authorized");
    let lines = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, lines.lines().next().unwrap()).unwrap();
    let ask = w.tools.ask_test(own.id.as_str()).unwrap();
    let text = own.sign(&ask, Pick::OnlyThisCommand);
    let why = w.tools.test(&ask, &text).await.unwrap_err();
    assert!(why.contains("didn't accept the agents' key"), "{why}");
    assert_eq!((own.sign_ins(true), own.sign_ins(false)), (1, 0));
    assert!(w.tools.ask_test("aitvaras-nothing").is_err());
}

/// Each approval and its end is in the activity log, without the certificate.
#[tokio::test]
async fn an_approval_and_its_end_are_logged() {
    let Some(own) = own().await else { return };
    let w = &own.w;
    own.allow().await;
    let logged = || {
        let entries = w
            .store
            .read(|conn| aitvaras_store::activity::range(conn, 1, 100))
            .unwrap();
        for entry in &entries {
            assert!(!format!("{entry:?}").contains("-cert-v01"), "{entry:?}");
        }
        let ours = (entries.into_iter())
            .filter(|entry| entry.tool == aitvaras_store::agent_keys::AGENTS_KEY_TOOL);
        let mut lines: Vec<_> = ours.map(|entry| (entry.seq, entry.summary)).collect();
        lines.sort();
        lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>()
    };
    let begun = "Agents' key for home: for 1 h, approved on Pixel";
    assert_eq!(logged(), [begun]);
    w.end().await;
    assert_eq!(logged(), [begun, "Agents' key for home: ended"]);

    own.allow().await;
    w.store
        .write(|ctx| ctx.record_removed(&device(PHONE)))
        .await
        .unwrap();
    let why = "Agents' key for home: ended, the device that approved it doesn't count any more";
    for _ in 0..200 {
        if logged().len() == 4 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(logged()[2..], [begun, why]);
}
