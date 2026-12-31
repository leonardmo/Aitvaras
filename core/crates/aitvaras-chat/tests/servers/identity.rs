//! Whose server it is, "Always in this project", and an agent that keeps
//! asking (D42).

use super::*;

const ONCE: Option<ApprovalScope> = Some(ApprovalScope::Once);

fn one(change: bool, always: bool) -> ApprovalScope {
    ApprovalScope::Servers {
        look: u16::from(!change),
        change: u16::from(change),
        always,
    }
}

fn named(name: &str) -> Value {
    json!({ "servers": [{ "server": name, "access": "look" }], "reason": "x" })
}

impl World {
    /// Another server in the user's settings.
    fn also(&self, name: &str, address: &str) {
        let known = self.root.join("known_hosts");
        let text = format!(
            "user alex\nhostname {address}\nport 22\nuserknownhostsfile {}\nglobalknownhostsfile \
             /nowhere/all\n",
            known.display()
        );
        self.fake(&format!("settings-{name}"), &text);
        let config = self.root.join("config");
        let old = std::fs::read_to_string(&config).unwrap();
        std::fs::write(config, format!("{old}Host {name}\n")).unwrap();
    }

    fn met(&self) -> usize {
        self.noted("met").lines().count()
    }
}

#[tokio::test]
async fn a_new_server_is_the_users_to_confirm_in_every_mode() {
    for mode in [Mode::Ask, Mode::Auto, Mode::FullAccess] {
        let w = world().await;
        w.set_mode(mode);
        w.known(&[]);
        let (card, result) = w.answers(w.chat, ask("change"), ONCE).await;
        assert_eq!(card.title, "Is “home” your server?");
        assert_eq!(card.keys.len(), 1);
        assert!(card.asks.is_empty() && card.reason.is_none());
        assert!(!card.confirm.unwrap().warns);
        assert!(matches!(result, CallResult::Succeeded(_)), "{result:?}");
        // It is Aitvaras's to remember, not `ssh`'s, and allows nothing yet.
        assert_eq!(std::fs::read(w.root.join("known_hosts")).unwrap(), b"");
        assert!(matches!(w.grants()[..], [ServerGrant::Known { .. }]));
        assert_eq!(w.area(), None);
        if mode != Mode::FullAccess {
            assert!(w.fails("uptime").await.contains("hasn't allowed"));
            w.allow(ApprovalScope::Once).await;
        }
        w.runs("uptime").await;
        assert!(!w.noted("args").contains("accept-new\n-N"));
    }
}

/// Meeting a server uses no key, password or agent of the user.
#[tokio::test]
async fn it_is_asked_who_it_is_without_a_sign_in() {
    let w = world().await;
    w.known(&[]);
    w.answers(w.chat, ask("look"), None).await;
    let args = w.noted("args");
    let met: Vec<_> = (args.split("---\n"))
        .filter(|call| call.contains("PreferredAuthentications=none"))
        .collect();
    assert_eq!(met.len(), 1);
    for option in [
        "PubkeyAuthentication=no",
        "PasswordAuthentication=no",
        "IdentityAgent=none",
        "ForwardAgent=no",
        "ClearAllForwardings=yes",
        "PermitLocalCommand=no",
    ] {
        assert!(met[0].lines().any(|line| line == option), "{option}");
    }
    assert_eq!(w.noted("connected"), "");
    assert_eq!(std::fs::read_dir(w.root.join("s")).unwrap().count(), 0);
}

/// Attack: the policy lets it run without the user, or by another answer.
#[tokio::test]
async fn only_the_users_click_on_that_card_counts() {
    let w = world().await;
    w.known(&[]);
    let fixed = || async {
        let tool = w.tool(w.chat, ASK_SERVER_TOOL);
        tool.fixed(&ask("look")).await.unwrap().unwrap()
    };
    let call = fixed().await;
    assert!(call.tool.asks_in_full_access() && call.tool.definition().always_asks);
    assert!(!call.tool.remembers());
    assert!(call.tool.run(call.input.clone()).await.is_err());
    for scope in [CHANGE, ApprovalScope::Project, ApprovalScope::Pair] {
        let call = fixed().await;
        call.tool.approved(scope);
        assert!(call.tool.run(call.input).await.is_err(), "{scope:?}");
    }
    assert!(w.grants().is_empty());
}

#[tokio::test]
async fn a_changed_key_warns_and_ends_everything_first() {
    let w = world().await;
    let other = w.other_chat(8, true).await;
    w.allow(one(true, true)).await;
    let input = json!({ "server": NAME, "command": "uptime" });
    let result = w.call_as(other, SERVER_TOOL, input, None).await;
    assert!(matches!(result, CallResult::Succeeded(_)));
    w.runs("uptime").await;
    assert_eq!(w.grants().len(), 1);
    w.fake("shows", &key(2));
    // Seen by any chat, it ends for all, whatever the answer is.
    w.end().await;
    let (card, result) = w.answers(w.chat, ask("change"), None).await;
    assert_eq!(card.title, "The identity of “home” has changed");
    let confirm = card.confirm.unwrap();
    assert!(confirm.warns);
    assert_eq!(confirm.no, "Don't connect");
    let before = &card.lines.iter().find(|line| line.0 == "The key before");
    assert!(before.unwrap().1.contains("SHA256:"));
    assert_ne!(before.unwrap().1, card.keys[0]);
    assert!(matches!(result, CallResult::Denied { .. }));
    assert!(w.grants().is_empty() && w.area().is_none());
    // Confirmed, only the new key counts, and a yes is needed again.
    w.writes("I reinstalled it").await;
    let (_, result) = w.answers(w.chat, ask("change"), ONCE).await;
    assert!(matches!(result, CallResult::Succeeded(_)));
    assert!(w.fails("uptime").await.contains("hasn't allowed"));
    w.allow(ApprovalScope::Once).await;
    let area = w.area().unwrap();
    assert!(area.place.contains(&key(2)) && !area.place.contains(&key(1)));
    // The old one is the changed one now.
    w.fake("shows", &key(1));
    let (card, _) = w.answers(w.chat, ask("change"), None).await;
    assert!(card.confirm.unwrap().warns);
}

/// Attack: a card accepted for one key while the server shows another.
#[tokio::test]
async fn a_yes_is_for_the_key_on_its_card() {
    let w = world().await;
    w.known(&[]);
    let answer = async {
        let card = w.card().await;
        w.fake("shows", &key(2));
        let once = ApprovalScope::Once;
        w.engine.approve(card.id, once).await.unwrap();
    };
    let call = w.call_as(w.chat, ASK_SERVER_TOOL, ask("look"), None);
    let (result, ()) = tokio::join!(call, answer);
    assert!(matches!(result, CallResult::Succeeded(_)));
    let grants = w.grants();
    let [ServerGrant::Known { keys, .. }] = &grants[..] else {
        panic!("{grants:?}");
    };
    assert_eq!(keys.iter().collect::<Vec<_>>(), [&key(1)]);
    let (card, _) = w.answers(w.chat, ask("look"), None).await;
    assert!(card.confirm.unwrap().warns);
}

/// Attack: a changed key passed off as a new server by another name for the
/// same machine.
#[tokio::test]
async fn another_name_for_the_same_machine_doesnt_hide_a_changed_key() {
    // The same address in the user's list.
    let w = world().await;
    std::fs::write(
        w.root.join("known_hosts"),
        format!("192.0.2.7 {}\n", key(1)),
    )
    .unwrap();
    w.also("alias", "192.0.2.7");
    w.fake("shows", &key(2));
    let (card, _) = w.answers(w.chat, named("alias"), None).await;
    assert!(card.confirm.unwrap().warns);
    // One the user confirmed in Aitvaras, now under the same address elsewhere.
    let w = world().await;
    w.known(&[]);
    w.also("one", "192.0.2.7");
    w.answers(w.chat, named("one"), ONCE).await;
    let yes = Some(one(false, true));
    w.answers(w.chat, named("one"), yes).await;
    assert_eq!(w.grants().len(), 2);
    let text = "user root\nhostname 192.0.2.7\nport 22\nhostkeyalias else\n\
                userknownhostsfile /nowhere/x\nglobalknownhostsfile /nowhere/all\n";
    w.also("two", "192.0.2.7");
    w.fake("settings-two", text);
    // The same key: a new name, and the card says for what.
    let (card, _) = w.answers(w.chat, named("two"), None).await;
    let confirm = card.confirm.unwrap();
    assert!(!confirm.warns);
    assert!(format!("{:?}", card.lines).contains("“one”"));
    w.writes("again").await;
    w.fake("shows", &key(2));
    let (card, _) = w.answers(w.chat, named("two"), None).await;
    assert!(card.confirm.unwrap().warns);
    // The yes to it under its first name ended, too.
    assert!(matches!(w.grants()[..], [ServerGrant::Known { .. }]));
}

/// Attack: a made-up name carries something out by being looked up.
#[tokio::test]
async fn a_name_nobody_wrote_down_is_contacted_only_after_a_yes() {
    let w = world().await;
    w.known(&[]);
    let name = "c2VjcmV0.example.net";
    let (card, _) = w.answers(w.chat, named(name), None).await;
    assert_eq!(card.title, format!("Contact “{name}” for the first time?"));
    assert!(card.keys.is_empty());
    assert_eq!(w.met(), 0);
    w.writes("Yes, that's my new server").await;
    w.answers(w.chat, named(name), ONCE).await;
    assert_eq!(w.met(), 0);
    let (card, _) = w.answers(w.chat, named(name), None).await;
    assert_eq!(w.met(), 1);
    assert_eq!(card.title, format!("Is “{name}” your server?"));
    // For this chat alone.
    let other = w.other_chat(8, true).await;
    let (card, _) = w.answers(other, named(name), None).await;
    assert!(card.title.starts_with("Contact"));
}

/// Keys the user's lists take back or only an authority signs.
#[tokio::test]
async fn a_revoked_key_is_never_offered() {
    let w = world().await;
    let revoked = format!("{ADDRESS} {0}\n@revoked {ADDRESS} {0}\n", key(1));
    std::fs::write(w.root.join("known_hosts"), revoked).unwrap();
    let why = w.refused(w.chat, ask("look")).await;
    assert!(why.contains("takes back"), "{why}");
    let signed = format!("@cert-authority {ADDRESS} {}\n", key(1));
    std::fs::write(w.root.join("known_hosts"), signed).unwrap();
    let (card, _) = w.answers(w.chat, ask("look"), None).await;
    assert_eq!(card.title, "Is “home” your server?");
}

#[tokio::test]
async fn a_server_that_doesnt_answer_raises_no_card() {
    for known in [true, false] {
        let w = world().await;
        if !known {
            w.known(&[]);
        }
        w.fake("away", "");
        let why = w.refused(w.chat, ask("look")).await;
        assert!(why.contains("doesn't answer"), "{why}");
        // It says nothing about its key, so nothing ended.
        assert!(w.grants().is_empty());
    }
}

/// Attack: an agent that asks again and again.
#[tokio::test]
async fn a_no_counts_until_the_user_writes_again() {
    let w = world().await;
    w.answers(w.chat, ask("change"), None).await;
    let why = w.refused(w.chat, ask("change")).await;
    assert!(why.contains("turned this down"), "{why}");
    // The card offered only looking, too. Not more, and not without end.
    w.refused(w.chat, ask("look")).await;
    let mut known = format!("{ADDRESS} {}\n", key(1));
    for name in ["b", "c", "d"] {
        known.push_str(&format!("{name}.example.net {}\n", key(1)));
        w.also(name, &format!("{name}.example.net"));
    }
    std::fs::write(w.root.join("known_hosts"), known).unwrap();
    let both = json!({ "servers": [{ "server": NAME, "access": "look" },
        { "server": "b", "access": "look" }], "reason": "x" });
    w.refused(w.chat, both).await;
    w.answers(w.chat, named("b"), None).await;
    w.answers(w.chat, named("c"), None).await;
    w.refused(w.chat, named("d")).await;
    w.writes("Now you may").await;
    let (_, result) = w
        .answers(w.chat, ask("change"), Some(one(false, false)))
        .await;
    assert!(matches!(result, CallResult::Succeeded(_)));
    // Only looking was the answer to changing.
    w.refused(w.chat, ask("change")).await;
    w.writes("Now change it").await;
    w.allow(CHANGE).await;
    // An agent's messages in a chat it started aren't the user's.
    let sub = w.other_chat(9, false).await;
    w.answers(sub, ask("look"), None).await;
    w.message(sub, "Go on").await;
    w.refused(sub, ask("look")).await;
}

/// Attack: a chat with Full access and no yes of its own is the first to see
/// another key. Every other chat's yes ends then, too.
#[tokio::test]
async fn a_changed_key_in_full_access_ends_the_yes_everywhere() {
    for own in [false, true] {
        let w = world().await;
        w.allow(CHANGE).await;
        let other = w.other_chat(8, true).await;
        let free = if own { w.chat } else { other };
        w.fake("shows", &key(2));
        w.fake("refuse", "Host key verification failed.\n");
        w.engine.set_full_access(free, Some(FullAccess::Open));
        w.mode.send_modify(|state| state.mode = Mode::FullAccess);
        let input = json!({ "server": NAME, "command": "uptime" });
        let result = w.call_as(free, SERVER_TOOL, input, None).await;
        assert!(
            matches!(&result, CallResult::Failed(why) if why.contains("isn't the server")),
            "{result:?}"
        );
        assert_eq!(w.area(), None, "own yes: {own}");
        assert!(w.ran().is_empty());
    }
}

/// Switching to Full access with the card open is no no, and one card is one
/// answer however many servers it has.
#[tokio::test]
async fn only_a_no_counts_as_one() {
    let w = world().await;
    let call = w.call_as(w.chat, ASK_SERVER_TOOL, ask("change"), None);
    let switch = async {
        w.card().await;
        w.set_mode(Mode::FullAccess);
    };
    let (result, ()) = tokio::join!(call, switch);
    assert!(matches!(result, CallResult::Succeeded(_)), "{result:?}");
    w.set_mode(Mode::Ask);
    let mut known = format!("{ADDRESS} {}\n", key(1));
    for name in ["b", "c", "d"] {
        known.push_str(&format!("{name}.example.net {}\n", key(1)));
        w.also(name, &format!("{name}.example.net"));
    }
    std::fs::write(w.root.join("known_hosts"), known).unwrap();
    let servers: Vec<_> = [NAME, "b", "c"]
        .map(|name| json!({ "server": name, "access": "change" }))
        .into();
    let input = json!({ "servers": servers, "reason": "x" });
    let only_look = ApprovalScope::Servers {
        look: 0b111,
        change: 0,
        always: false,
    };
    w.answers(w.chat, input, Some(only_look)).await;
    w.refused(w.chat, ask("change")).await;
    w.answers(w.chat, named("d"), Some(one(false, false))).await;
}

#[tokio::test]
async fn one_card_asks_for_several_servers_and_each_has_its_answer() {
    let w = world().await;
    let known = format!(
        "{ADDRESS} {0}\nb.example.net {0}\nc.example.net {0}\n",
        key(1)
    );
    std::fs::write(w.root.join("known_hosts"), known).unwrap();
    w.also("b", "b.example.net");
    w.also("c", "c.example.net");
    let server = |name: &str, access: &str| json!({ "server": name, "access": access });
    let input = json!({ "reason": "To move it.",
        "servers": [server(NAME, "change"), server("b", "look"), server("c", "change")] });
    // Changing at the second, only looking at the first, nothing at the third.
    let scope = ApprovalScope::Servers {
        look: 1,
        change: 2,
        always: false,
    };
    let (card, result) = w.answers(w.chat, input, Some(scope)).await;
    assert_eq!(card.title, "Work on these servers?");
    let changes: Vec<_> = card.asks.iter().map(|ask| ask.change).collect();
    assert_eq!(changes, [true, false, true]);
    assert!(matches!(result, CallResult::Succeeded(_)));
    let run = |name: &str, command: &str| {
        let input = json!({ "server": name, "command": command });
        w.call_as(w.chat, SERVER_TOOL, input, None)
    };
    assert!(matches!(
        run(NAME, "uptime").await,
        CallResult::Succeeded(_)
    ));
    assert!(matches!(run(NAME, "touch /x").await, CallResult::Failed(_)));
    assert!(matches!(run("b", "uptime").await, CallResult::Succeeded(_)));
    assert!(matches!(run("c", "uptime").await, CallResult::Failed(_)));
    let why = w.refused(w.chat, named("c")).await;
    assert!(why.contains("turned this down"), "{why}");
    w.writes("It may change the first one, too").await;
    // What it has isn't asked for again.
    let input = json!({ "reason": "x", "servers": [server(NAME, "change"), server("b", "look")] });
    let (card, _) = w.answers(w.chat, input, None).await;
    assert_eq!(card.title, "Change things on your server “home”?");
    // Not twice, not none, not without end.
    let many: Vec<_> = (0..9).map(|n| server(&format!("s{n}"), "look")).collect();
    for servers in [
        json!([]),
        json!(many),
        json!([server("b", "look"), server("b", "change")]),
        json!("b"),
    ] {
        let input = json!({ "servers": servers, "reason": "x" });
        w.refused(w.chat, input).await;
    }
}

#[tokio::test]
async fn always_covers_the_projects_chats_until_it_is_taken_back() {
    let w = world().await;
    w.allow(one(false, true)).await;
    let (later, sub) = (w.other_chat(8, true).await, w.other_chat(9, false).await);
    let run = |chat, command: &str| {
        let input = json!({ "server": NAME, "command": command });
        w.call_as(chat, SERVER_TOOL, input, None)
    };
    for chat in [later, sub] {
        assert!(matches!(
            run(chat, "uptime").await,
            CallResult::Succeeded(_)
        ));
        assert!(matches!(run(chat, "touch /x").await, CallResult::Failed(_)));
        // The user sees it there.
        let me = w.store.device_hex();
        let list = w.store.read(|conn| servers::list(conn, &me, chat)).unwrap();
        assert_eq!(list.len(), 1);
    }
    // An end is for one chat.
    w.tools.end(later, NAME).await.unwrap();
    assert!(matches!(run(later, "uptime").await, CallResult::Failed(_)));
    assert!(matches!(run(sub, "uptime").await, CallResult::Succeeded(_)));
    // Another project has none of it.
    let elsewhere = ChatId(Uuid::from_u128(10));
    w.store
        .write(move |ctx| {
            let project = ctx.create_project("Other")?.id;
            chats::create(ctx, &NewChat::by_user(elsewhere, project, "claude", "C"))
        })
        .await
        .unwrap();
    assert!(matches!(
        run(elsewhere, "uptime").await,
        CallResult::Failed(_)
    ));
    // Removed in Settings, it ends at once, with its connection.
    let grant = w.grants()[0].grant(w.project_id);
    w.store
        .write(move |ctx| ctx.set_grant(&grant, false))
        .await
        .unwrap();
    assert!(matches!(run(sub, "uptime").await, CallResult::Failed(_)));
    w.end().await;
    w.closed().await;
}

/// Attack: another device's yes, a forged one, and one for another place.
#[tokio::test]
async fn always_counts_only_here_and_for_its_own_server() {
    let w = world().await;
    w.allow(one(true, true)).await;
    let ServerGrant::Always {
        server,
        shown,
        place,
        ..
    } = w.grants()[0].clone()
    else {
        panic!();
    };
    let chat = w.other_chat(8, true).await;
    let mine = w.grants()[0].grant(w.project_id);
    let forged = aitvaras_model::Grant {
        tool: mine.tool.replace("\"changes\":true", "\"changes\": true"),
        ..mine.clone()
    };
    let theirs = ServerGrant::Always {
        device: "ff".into(),
        server,
        shown,
        place,
        changes: true,
    }
    .grant(w.project_id);
    w.store
        .write(move |ctx| {
            ctx.set_grant(&mine, false)?;
            ctx.set_grant(&forged, true)?;
            ctx.set_grant(&theirs, true)
        })
        .await
        .unwrap();
    assert!(w.grants().is_empty());
    let input = json!({ "server": NAME, "command": "uptime" });
    let result = w.call_as(chat, SERVER_TOOL, input.clone(), None).await;
    assert!(matches!(result, CallResult::Failed(_)));
    // The user's settings now lead elsewhere.
    w.end().await;
    w.allow(one(true, true)).await;
    w.settings("root", ADDRESS, 22, "");
    let result = w.call_as(chat, SERVER_TOOL, input, None).await;
    assert!(matches!(&result, CallResult::Failed(why) if why.contains("isn't the server")));
    assert!(w.grants().is_empty());
    assert!(w.ran().is_empty());
}
