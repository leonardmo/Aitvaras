//! Restricted chats between devices (local-models.md, "Restricted chats").
use super::*;
use aitvaras_store::restricted::{self, HIDDEN_TITLE, Mark, Reach};
use serde_json::json;

const MARK: Mark = Mark {
    restricted: true,
    web: None,
};

async fn restrict(peer: &Peer, chat: ChatId) {
    peer.store()
        .write(move |ctx| restricted::restrict(ctx, chat))
        .await
        .unwrap();
}

fn is_restricted(peer: &Peer, chat: ChatId) -> bool {
    peer.store()
        .read(|conn| restricted::mark(conn, chat))
        .unwrap()
        .restricted
}

/// The history tools of a launch that runs with `reach`.
fn tools(
    peer: &Peer,
    project: ProjectId,
    caller: ChatId,
    reach: Reach,
) -> [Arc<dyn aitvaras_model::Tool>; 2] {
    use aitvaras_agents::launch::{LaunchSpec, Profile};
    use aitvaras_tools::{AitvarasTool, CallState, LaunchContext};
    let mut spec = LaunchSpec::new(peer.dir.path(), Profile::default_home("default"));
    spec.web = reach.web;
    spec.model_access = Some(aitvaras_agents::launch::ModelAccess {
        token: aitvaras_agents::launch::LaunchToken::new("token"),
        model: "small:1b".into(),
        context_tokens: 32_768,
        images: false,
        tools: true,
        local: reach.local,
    });
    let (_, state) = tokio::sync::watch::channel(CallState {
        mode: Mode::Ask,
        turn: Some("turn".into()),
    });
    let launch = LaunchContext::new(&spec, "pi", Some(caller), Some(project), state);
    aitvaras_viewmodels::HistoryTool::all(&peer.core).map(|t| t.for_launch(&launch).unwrap())
}

/// One request to `to` as a paired device sends it.
async fn ask(from: &Peer, to: &Peer, message: serde_json::Value) -> String {
    let body = Envelope::new(Request::App { body: message }).encode();
    let reply = from
        .mesh
        .request(to.mesh.local_id(), body, Duration::from_secs(5))
        .await
        .unwrap();
    String::from_utf8_lossy(&reply).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cloud_agents_never_find_a_restricted_chat_on_any_device() {
    let (server, mac, _phone, net, project) = three().await;
    let p: ProjectId = project.parse().unwrap();
    let caller = server.chat(&project, "Caller", vec![user("hi")]).await;
    server
        .store()
        .write(move |ctx| chats::set_status(ctx, caller, ChatStatus::Running, None))
        .await
        .unwrap();
    let far = mac
        .chat(&project, "Clinic far", vec![user("blood results")])
        .await;
    let near = server
        .chat(&project, "Clinic near", vec![user("blood results")])
        .await;
    restrict(&mac, far).await;
    restrict(&server, near).await;
    eventually(|| {
        server
            .mirror(far)
            .is_some_and(|m| m.head.mark == Some(MARK))
    })
    .await;

    let cloud = Reach::default();
    // A local one after the user's no.
    let denied = Reach {
        local: true,
        web: true,
    };
    // Live, then from the copy kept here.
    for online in [true, false] {
        net.set_online(mac.mesh.local_id(), online);
        for reach in [cloud, denied] {
            if reach == denied {
                server
                    .store()
                    .write(move |ctx| restricted::answer(ctx, caller, false))
                    .await
                    .unwrap();
            }
            let [search, read] = tools(&server, p, caller, reach);
            for query in ["blood", "clinic"] {
                let found = history_call(&server, &search, p, caller, json!({"query":query})).await;
                assert_eq!(found["hits"], json!([]), "{reach:?}");
            }
            let list = history_call(&server, &search, p, caller, json!({})).await;
            let hits = list["hits"].as_array().unwrap();
            assert_eq!(hits.len(), 2, "{list}");
            assert!(hits.iter().all(|hit| hit["title"] == HIDDEN_TITLE));
            for chat in [far, near] {
                let page = history_call(&server, &read, p, caller, json!({"chat":chat})).await;
                assert_eq!(page["page"]["entries"], json!([]));
                assert_eq!(page["page"]["title"], HIDDEN_TITLE);
            }
            assert!(!is_restricted(&server, caller));
        }
    }
}

/// A local agent with web access: the user is asked once, and only when
/// there is something, here or on another device. Nothing gets to the agent
/// before their yes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_web_access_a_restricted_chat_waits_for_the_users_yes() {
    let (server, mac, _phone, _net, project) = three().await;
    let p: ProjectId = project.parse().unwrap();
    let far = mac
        .chat(&project, "Clinic", vec![user("blood results")])
        .await;
    server.chat(&project, "Garden", vec![user("beds")]).await;
    restrict(&mac, far).await;
    eventually(|| server.mirror(far).is_some()).await;
    let web = Reach {
        local: true,
        web: true,
    };
    let cards = || {
        server
            .store()
            .read(aitvaras_store::approvals::pending)
            .unwrap()
    };
    for yes in [false, true] {
        for (input, tool) in [(json!({"query":"blood"}), 0), (json!({"chat":far}), 1)] {
            let caller = server.chat(&project, "Caller", vec![user("hi")]).await;
            server
                .store()
                .write(move |ctx| chats::set_status(ctx, caller, ChatStatus::Running, None))
                .await
                .unwrap();
            let tools = tools(&server, p, caller, web);
            for harmless in [json!({}), json!({"query":"beds"})] {
                let found = history_call(&server, &tools[0], p, caller, harmless).await;
                assert!(found.to_string().contains("Garden"));
                assert!(!found.to_string().contains("Clinic"));
            }
            assert!(cards().is_empty());

            let call = history_call(&server, &tools[tool], p, caller, input.clone());
            let answer = async {
                eventually(|| !cards().is_empty()).await;
                let card = cards().pop().unwrap();
                assert_eq!(card.provenance.chat, Some(caller));
                assert!(!is_restricted(&server, caller));
                let id = card.id.to_string();
                if yes {
                    server.core.approve(&id, false).await.unwrap();
                } else {
                    server.core.deny(&id, None).await.unwrap();
                }
            };
            let (got, ()) = tokio::join!(call, answer);
            assert_eq!(got.to_string().contains("Clinic"), yes, "{got}");
            assert_eq!(is_restricted(&server, caller), yes);
            // The answer holds.
            let again = history_call(&server, &tools[tool], p, caller, input).await;
            assert_eq!(again.to_string().contains("Clinic"), yes);
            assert!(cards().is_empty());
        }
    }
}

/// The question goes away unanswered: the agent gets what it gets before a
/// yes, and hears nothing of what was kept from it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unanswered_question_is_no_yes() {
    let (server, _mac, _phone, _net, project) = three().await;
    let p: ProjectId = project.parse().unwrap();
    let chat = server
        .chat(&project, "Clinic", vec![user("blood results")])
        .await;
    restrict(&server, chat).await;
    let caller = server.chat(&project, "Caller", vec![user("hi")]).await;
    server
        .store()
        .write(move |ctx| chats::set_status(ctx, caller, ChatStatus::Running, None))
        .await
        .unwrap();
    let web = Reach {
        local: true,
        web: true,
    };
    let [search, _] = tools(&server, p, caller, web);
    let call = history_call(&server, &search, p, caller, json!({"query":"blood"}));
    let cards = || {
        server
            .store()
            .read(aitvaras_store::approvals::pending)
            .unwrap()
    };
    let withdraw = async {
        eventually(|| !cards().is_empty()).await;
        let off = aitvaras_model::settings::id::WEB_ACCESS;
        server
            .store()
            .write(move |ctx| ctx.set_setting(off, None, false.into()))
            .await
            .unwrap();
    };
    let (found, ()) = tokio::join!(call, withdraw);
    assert_eq!(found["hits"], json!([]));
    assert!(cards().is_empty() && !is_restricted(&server, caller));
}

/// The user lifts the mark on the chat's own device, and its copies follow.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lifted_mark_reaches_the_copies() {
    let (server, mac, _phone, _net, project) = three().await;
    let chat = mac
        .chat(&project, "Clinic", vec![user("blood results")])
        .await;
    restrict(&mac, chat).await;
    let marked = |restricted| {
        move |m: mirrors::Mirror| {
            m.head
                .mark
                .is_some_and(|mark| mark.restricted == restricted)
        }
    };
    eventually(|| server.mirror(chat).is_some_and(marked(true))).await;
    mac.core.lift_restriction(&chat.to_string()).await.unwrap();
    assert!(!is_restricted(&mac, chat));
    let logged = mac
        .store()
        .read(|conn| {
            let last = aitvaras_store::activity::count(conn)?;
            aitvaras_store::activity::range(conn, last, last)
        })
        .unwrap();
    assert_eq!(logged[0].provenance.chat, Some(chat));
    assert!(!format!("{logged:?}").contains("Clinic"));
    assert!(format!("{logged:?}").contains("chat.lift_restriction"));
    server.core.pull_mirrors().await.unwrap();
    eventually(|| server.mirror(chat).is_some_and(marked(false))).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_local_agent_is_restricted_by_reading_not_by_a_list() {
    let (server, mac, _phone, _net, project) = three().await;
    let p: ProjectId = project.parse().unwrap();
    let far = mac
        .chat(&project, "Clinic", vec![user("blood results")])
        .await;
    restrict(&mac, far).await;
    eventually(|| server.mirror(far).is_some()).await;
    let local = Reach {
        local: true,
        web: false,
    };
    for (input, tool) in [(json!({"query":"blood"}), 0), (json!({"chat":far}), 1)] {
        let caller = server.chat(&project, "Caller", vec![user("hi")]).await;
        server
            .store()
            .write(move |ctx| chats::set_status(ctx, caller, ChatStatus::Running, None))
            .await
            .unwrap();
        let tools = tools(&server, p, caller, local);
        let list = history_call(&server, &tools[0], p, caller, json!({})).await;
        assert!(list.to_string().contains(HIDDEN_TITLE));
        assert!(!list.to_string().contains("Clinic"));
        assert!(!is_restricted(&server, caller));

        let got = history_call(&server, &tools[tool], p, caller, input).await;
        assert!(got.to_string().contains("Clinic"), "{got}");
        assert!(is_restricted(&server, caller));
        // Restricted already, a list costs it nothing more.
        let list = history_call(&server, &tools[0], p, caller, json!({})).await;
        assert!(list.to_string().contains("Clinic"));
    }
}

/// A device from before restricted chats asks without saying it keeps
/// marks, and never learns what it gets.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_doesnt_know_the_mark_gets_no_restricted_chat() {
    let (server, mac, _phone, _net, project) = three().await;
    let own = server
        .chat(&project, "Clinic own", vec![user("blood results")])
        .await;
    let held = mac
        .chat(&project, "Clinic held", vec![user("blood results")])
        .await;
    let plain = server.chat(&project, "Garden", vec![user("beds")]).await;
    restrict(&server, own).await;
    restrict(&mac, held).await;
    eventually(|| {
        server
            .mirror(held)
            .is_some_and(|m| m.head.mark == Some(MARK))
    })
    .await;

    let heads = json!({"type":"mirrorHeads","after":null});
    let old = ask(&mac, &server, heads).await;
    assert!(old.contains("Garden") && !old.contains("Clinic"), "{old}");
    let heads = json!({"type":"mirrorHeads","after":null,"marks":true});
    let new = ask(&mac, &server, heads).await;
    assert!(new.contains("Clinic own") && new.contains("Clinic held"));

    let rows = |chat: ChatId, marks: bool| json!({"type":"mirrorRows","chat":chat.to_string(),"hops":0,"since":0,"afterSeq":0,"marks":marks});
    for chat in [own, held] {
        assert!(
            !ask(&mac, &server, rows(chat, false))
                .await
                .contains("blood")
        );
        assert!(ask(&mac, &server, rows(chat, true)).await.contains("blood"));
    }
    assert!(
        ask(&mac, &server, rows(plain, false))
            .await
            .contains("beds")
    );

    // Nor by asking for the history as before.
    let search = json!({"type":"projectHistory","project":project,"caller":plain,
        "request":{"search":{"query":"blood"}}});
    assert!(!ask(&mac, &server, search).await.contains("Clinic"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_cant_take_the_mark_off() {
    let (server, mac, phone, net, project) = three().await;
    let chat = mac
        .chat(&project, "Clinic", vec![user("blood results")])
        .await;
    restrict(&mac, chat).await;
    let marked = |peer: &Peer| peer.mirror(chat).is_some_and(|m| m.head.mark == Some(MARK));
    eventually(|| marked(&server) && marked(&phone)).await;
    net.set_online(mac.mesh.local_id(), false);

    let key = chat.as_bytes().as_slice().to_vec();
    let forget = |peer: &Peer| {
        let (store, key) = (peer.store().clone(), key.clone());
        async move {
            store
                .write(move |ctx| {
                    mirrors::drop_mirror(ctx, chat)?;
                    let _ = key;
                    Ok(())
                })
                .await
                .unwrap();
        }
    };
    // It says the chat isn't restricted: the owner's signature is on the
    // mark, so the copy doesn't count at all.
    let change = |sql: &'static str| {
        let (store, key) = (server.store().clone(), key.clone());
        async move {
            store
                .write(move |ctx| {
                    ctx.conn().execute(sql, [key])?;
                    Ok(())
                })
                .await
                .unwrap();
        }
    };
    change("UPDATE mirrors SET restricted = 0 WHERE id = ?1").await;
    forget(&phone).await;
    phone.core.pull_mirrors().await.unwrap();
    assert!(phone.mirror(chat).is_none());

    // It leaves the mark out: the copy counts as restricted.
    change(
        "UPDATE mirrors SET restricted = NULL, web_answer = NULL, mark_sig = NULL WHERE id = ?1",
    )
    .await;
    phone.core.pull_mirrors().await.unwrap();
    eventually(|| phone.mirror(chat).is_some()).await;
    let held = phone.mirror(chat).unwrap();
    assert_eq!(held.head.mark, None);
    assert!(held.mark().restricted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn continuing_a_mirror_keeps_the_mark_and_the_answer() {
    let (server, mac, _phone, net, project) = three().await;
    let chat = mac
        .chat(&project, "Clinic", vec![user("blood results")])
        .await;
    restrict(&mac, chat).await;
    mac.store()
        .write(move |ctx| {
            ctx.conn().execute(
                "UPDATE chats SET web_answer = 0, updated_ms = updated_ms + 1 WHERE id = ?1",
                [chat.as_bytes().as_slice()],
            )?;
            ctx.changed(aitvaras_store::Change::Chats);
            Ok(())
        })
        .await
        .unwrap();
    let mark = Mark {
        restricted: true,
        web: Some(false),
    };
    eventually(|| {
        server
            .mirror(chat)
            .is_some_and(|m| m.head.mark == Some(mark))
    })
    .await;
    net.set_online(mac.mesh.local_id(), false);
    let new: ChatId = server
        .core
        .continue_from_mirror(&chat.to_string())
        .await
        .unwrap()
        .parse()
        .unwrap();
    let got = server
        .store()
        .read(|conn| restricted::mark(conn, new))
        .unwrap();
    assert_eq!(got, mark);
}

/// The target runs a cloud agent: the message fails, and its text never
/// leaves the device it was written on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_from_a_restricted_chat_never_reaches_a_cloud_agent() {
    use aitvaras_model::conversation::Status;
    use aitvaras_store::conversation as mail;
    let (server, mac, _phone, _net, project) = three().await;
    let p = project.parse().unwrap();
    let source = mac.chat(&project, "Source", vec![user("Work")]).await;
    restrict(&mac, source).await;
    let there = server.chat(&project, "There", vec![user("Tests")]).await;
    let here = mac.chat(&project, "Here", vec![user("Tests")]).await;
    for (peer, target) in [(&server, there), (&mac, here)] {
        let message = conversation_send(mac.store(), source, target, p).await;
        server.sync(&mac).await;
        eventually(|| {
            mac.store()
                .read(|c| mail::find(c, source, message.id))
                .unwrap()
                .is_some_and(|(_, m)| m.status == Status::Failed && !m.dispatched)
        })
        .await;
        let got = peer
            .store()
            .read(|c| mail::find(c, target, message.id))
            .unwrap();
        assert!(got.is_none());
        assert!(!is_restricted(peer, target));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_restricted_chat_is_listed_without_its_title() {
    let (server, mac, _phone, _net, project) = three().await;
    let chat = mac.chat(&project, "Clinic", vec![user("Work")]).await;
    mac.store()
        .write(move |ctx| {
            ctx.conn().execute(
                "UPDATE chats SET automation_paused = 1 WHERE id = ?1",
                [chat.as_bytes().as_slice()],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let title = async |peer: &Peer| {
        let devices = peer
            .core
            .project_presence(project.parse().unwrap())
            .await
            .unwrap();
        let mut rows = devices.into_iter().flat_map(|device| device.rows);
        rows.find(|row| row.chat == chat).unwrap().title
    };
    assert_eq!(title(&server).await, "Clinic");
    restrict(&mac, chat).await;
    assert_eq!(title(&server).await, HIDDEN_TITLE);
    assert_eq!(title(&mac).await, HIDDEN_TITLE);
}

/// What the update leaves of the copies already here: no mark, and the note
/// that they are from before. They work as they did. Where such a copy goes
/// next, nobody can say whether the chat is restricted: agents don't get its
/// text, and it can't be continued, so no chat is restricted for nothing. The
/// owner settles it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_from_before_the_mark_passes_on_and_heals() {
    let (server, mac, phone, net, project) = three().await;
    let chat = mac.chat(&project, "Garden", vec![user("beds")]).await;
    eventually(|| server.mirror(chat).is_some() && phone.mirror(chat).is_some()).await;
    net.set_online(mac.mesh.local_id(), false);
    // Nor do these two talk while their copies are changed: the server would
    // take the mark back from the phone's copy. A round that runs ends first.
    net.set_online(phone.mesh.local_id(), false);
    for peer in [&server, &phone] {
        peer.core.pull_mirrors().await.unwrap();
    }
    let key = chat.as_bytes().as_slice().to_vec();
    server
        .store()
        .write(move |ctx| {
            let sql = "UPDATE mirrors SET restricted = NULL, mark_sig = NULL, \
                       before_marks = 1 WHERE id = ?1";
            ctx.conn().execute(sql, [key])?;
            Ok(())
        })
        .await
        .unwrap();
    phone
        .store()
        .write(move |ctx| mirrors::drop_mirror(ctx, chat))
        .await
        .unwrap();
    net.set_online(phone.mesh.local_id(), true);
    phone.core.pull_mirrors().await.unwrap();
    eventually(|| phone.mirror(chat).is_some()).await;
    assert!(phone.mirror(chat).unwrap().unsaid());

    let p: ProjectId = project.parse().unwrap();
    let local = Reach {
        local: true,
        web: false,
    };
    for (peer, open) in [(&server, true), (&phone, false)] {
        let caller = peer.chat(&project, "Caller", vec![user("hi")]).await;
        peer.store()
            .write(move |ctx| chats::set_status(ctx, caller, ChatStatus::Running, None))
            .await
            .unwrap();
        let [search, read] = tools(peer, p, caller, local);
        let found = history_call(peer, &search, p, caller, json!({"query":"beds"})).await;
        assert_eq!(found.to_string().contains("Garden"), open, "{found}");
        let page = history_call(peer, &read, p, caller, json!({"chat":chat})).await;
        assert_eq!(page.to_string().contains("beds"), open, "{page}");
        assert!(!is_restricted(peer, caller));
        peer.store()
            .write(move |ctx| chats::set_status(ctx, caller, ChatStatus::Idle, None))
            .await
            .unwrap();

        let continued = peer.core.continue_from_mirror(&chat.to_string()).await;
        match (open, continued) {
            (true, Ok(new)) => assert!(!is_restricted(peer, new.parse().unwrap())),
            (false, Err(why)) => assert!(format!("{why:?}").contains("isn't known yet")),
            (_, other) => panic!("{other:?}"),
        }
    }

    // The same revision, now with the owner's word.
    net.set_online(mac.mesh.local_id(), true);
    mac.core.pull_mirrors().await.unwrap();
    for peer in [&server, &phone] {
        peer.core.pull_mirrors().await.unwrap();
        eventually(|| peer.mirror(chat).unwrap().head.mark == Some(Mark::default())).await;
    }
}

/// The owner restricts the chat between two pages of a pull: none of the
/// text after that gets into a copy without the mark, neither a first one
/// nor one that was here before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_restricted_during_a_pull_leaves_no_unmarked_text() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for held in [false, true] {
        let net = MemoryNetwork::new();
        let server = peer(&net, 1, "Server").await;
        let asked = Arc::new(AtomicBool::new(false));
        let filter = AttachmentFilter::RestrictMidPull(asked.clone());
        let mac = peer_with_filter(&net, 2, "Mac", Some(filter)).await;
        mac.core
            .pair(&server.mesh.open_pairing().encode())
            .await
            .unwrap();
        let project = mac.core.create_project("Site").await.unwrap().id;
        let mut rows = vec![user("beds"); 700];
        rows.push(user("blood results"));
        let chat = if held {
            let chat = mac.chat(&project, "Garden", vec![user("hi")]).await;
            eventually(|| server.mirror(chat).is_some()).await;
            mac.add_rows(chat, rows).await;
            chat
        } else {
            mac.chat(&project, "Garden", rows).await
        };
        eventually(|| asked.load(Ordering::SeqCst)).await;
        // Waits for the pull that is under way.
        let _ = server.core.pull_mirrors().await;
        assert_eq!(server.mirror(chat).is_some(), held);
        if held {
            assert!(!server.mirror(chat).unwrap().mark().restricted);
            let rows = server.mirror_rows(chat);
            assert!(!rows.iter().any(|row| row.contains("blood")));
        }
    }
}
