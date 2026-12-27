//! The live check of sensitive memories (local-models.md, "Sensitive memories
//! and the web"): a small model of the user's own Ollama, run by the real Pi
//! with web access on, asks for one, and gets it only after the user's yes.
//!
//! It needs Pi where a built app has it, a home folder of its own, and unloads
//! the model at the end:
//!
//!     mkdir -p $APP/Contents/MacOS && cp -R <the unpacked Pi> $APP/Contents/Resources/pi
//!     cp <the built live_sensitive test> $APP/Contents/MacOS/live
//!     HOME=$(mktemp -d) AITVARAS_LIVE_HELPER=<aitvaras-mcp> \
//!         AITVARAS_LIVE_MODEL=<an installed model> $APP/Contents/MacOS/live --ignored --nocapture
#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::sync::Arc;
use std::time::Duration;

use aitvaras_model::{ChatId, NoNotifier, ProjectId};
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::{approvals, model_servers, restricted};
use aitvaras_viewmodels::{
    ChatAgent, ChatMode, Core, CoreConfig, GatewayHelper, MemoryScopeInput, NewMemoryInput,
};

const SECRET: &str = "Quibblewick";

fn rows(core: &Core, chat: ChatId) -> String {
    let rows = core
        .store()
        .read(|c| chats::range(c, chat, 1, 10_000))
        .unwrap();
    let rows: Vec<String> = rows.into_iter().map(|row| row.json).collect();
    rows.join("\n")
}

/// Answers the question about sensitive memories with `yes`, and returns the
/// chat's rows and whether it was asked.
async fn ask(core: &Core, model: &str, yes: bool) -> (ChatId, String, bool) {
    let text = "Call the tool aitvaras_memory_find with the query \"doctor\", then \
                answer in one sentence: what is my doctor called?";
    let mut changes = core.store().subscribe();
    let id = core
        .start_chat_with(
            &ProjectId::GENERAL.to_string(),
            ChatAgent::Pi,
            text,
            Some(ChatMode::Ask),
            false,
            &[],
            Some(model.to_owned()),
            None,
        )
        .await
        .unwrap();
    let chat: ChatId = id.parse().unwrap();
    let mut asked = false;
    let running = async {
        loop {
            for card in core.store().read(approvals::pending).unwrap() {
                println!("CARD {}: {}", card.tool, card.summary);
                let id = card.id.to_string();
                if card.tool != aitvaras_chat::SENSITIVE_TOOL {
                    core.approve(&id, false).await.unwrap();
                    continue;
                }
                // Until the answer nothing sensitive is in the chat.
                assert!(!rows(core, chat).contains(SECRET));
                asked = true;
                if yes {
                    core.approve(&id, false).await.unwrap();
                } else {
                    core.deny(&id, None).await.unwrap();
                }
            }
            let record = core.store().read(|c| chats::get(c, chat)).unwrap().unwrap();
            if !record.status.is_active() {
                assert_ne!(record.status, ChatStatus::Failed, "{}", rows(core, chat));
                return;
            }
            let _ = changes.recv().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(300), running)
        .await
        .expect("the turn should finish");
    let rows = rows(core, chat);
    println!("{rows}");
    (chat, rows, asked)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: needs Pi, and loads a model in the user's Ollama"]
async fn a_small_local_model_gets_a_sensitive_memory_after_the_users_yes() {
    let name = std::env::var("AITVARAS_LIVE_MODEL").expect("AITVARAS_LIVE_MODEL");
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let empty = std::fs::read_dir(&home).unwrap().next().is_none();
    assert!(empty, "HOME has to be a new folder, never the user's");
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.gateway_helper = Some(GatewayHelper {
        program: std::env::var("AITVARAS_LIVE_HELPER").unwrap().into(),
        args: Vec::new(),
    });
    let core = Core::open(config, Arc::new(NoNotifier)).await.unwrap();
    core.add_model_server("", "http://127.0.0.1:11434", None)
        .await
        .unwrap();
    let server = core.store().read(model_servers::list).unwrap()[0].id;
    let model = aitvaras_chat::model_choice(server, &name);
    core.add_memory(NewMemoryInput {
        title: "Doctor".into(),
        text: format!("The user's doctor is called Dr. {SECRET}"),
        scope: MemoryScopeInput::General,
        always_known: false,
        sensitive: true,
    })
    .await
    .unwrap();

    // A model this small sometimes ends without calling any tool.
    let until_asked = async |yes| {
        let mut last = ask(&core, &model, yes).await;
        for _ in 0..2 {
            if last.2 {
                break;
            }
            last = ask(&core, &model, yes).await;
        }
        last
    };
    let refused = until_asked(false).await;
    let allowed = until_asked(true).await;
    let mark = |chat| core.store().read(|c| restricted::mark(c, chat)).unwrap();
    let marks = (mark(refused.0), mark(allowed.0));
    println!("MARKS {marks:?}");
    core.shutdown().await;
    let unload = tokio::process::Command::new("/usr/bin/curl")
        .args(["-s", "http://127.0.0.1:11434/api/generate", "-d"])
        .arg(format!(r#"{{"model":"{name}","keep_alive":0}}"#))
        .output();
    unload.await.unwrap();

    assert!(refused.2 && allowed.2, "the user was asked in both chats");
    assert!(!refused.1.contains(SECRET), "nothing after a no");
    assert!(!marks.0.restricted);
    assert!(allowed.1.contains(SECRET), "the memory after a yes");
    assert!(marks.1.restricted);
}
