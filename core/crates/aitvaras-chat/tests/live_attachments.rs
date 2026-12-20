//! Live check of attachments (#203): a large high-density screenshot pasted into
//! a Claude Code chat and a Codex chat on the cheapest models is scaled to
//! the provider's limits, sent, and the model can see what it shows.
//!
//! Spends a little usage, so it's ignored by default. It runs the
//! recording profile's CLI homes (docs/TESTING.md, "Re-recording agent
//! fixtures"):
//!
//! ```sh
//! cargo test -p aitvaras-chat --test live_attachments -- --ignored --nocapture
//! ```

#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::transcript::Row;
use aitvaras_agents::{AgentKind, launch::Profile};
use aitvaras_chat::{ChatService, CliLauncher, StartOptions};
use aitvaras_model::{Mode, NoNotifier, ProjectId, RandomIds};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::{Store, StoreConfig, chats};
use aitvaras_testkit::ManualClock;
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL, profile_home};
use image::{ImageFormat, Rgba, RgbaImage};

/// A large high-density screenshot: the left half red, the right half
/// blue, far over every provider's pixel limit.
fn screenshot() -> Vec<u8> {
    let image = RgbaImage::from_fn(3000, 2000, |x, _| {
        if x < 1500 {
            Rgba([220, 20, 20, 255])
        } else {
            Rgba([20, 40, 220, 255])
        }
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

async fn wait_idle(store: &Store, id: aitvaras_model::ChatId) -> chats::ChatRecord {
    let mut changes = store.subscribe();
    tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            let chat = store.read(|conn| chats::get(conn, id)).unwrap().unwrap();
            if !chat.status.is_active() {
                break chat;
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("the turn should finish")
}

async fn live_screenshot(kind: AgentKind, cheapest: &str) {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile {
        name: "recording".into(),
        home: Some(profile_home(kind).expect("recording profile")),
        env: Vec::new(),
        mcp: Default::default(),
    };
    let store = Store::open(StoreConfig {
        path: dir.path().join("core.sqlite"),
        clock: ManualClock::new(),
        ids: Arc::new(RandomIds),
        readers: 2,
    })
    .unwrap();
    let engine = Engine::new(store.clone(), ToolRegistry::new(), Arc::new(NoNotifier));
    let launcher = CliLauncher::from_environment()
        .with_denied(vec![dir.path().to_path_buf()])
        .with_profile(profile, cheapest);
    let service = ChatService::new(
        store.clone(),
        engine,
        Arc::new(launcher),
        dir.path().join("workspace"),
        Arc::new(RandomIds),
    );
    service.recover().await.unwrap();

    // Pasted from the clipboard: data without a file.
    let staged = service
        .stage_attachment_data("screenshot.png".into(), screenshot())
        .await
        .unwrap();
    let id = service
        .start_chat_with(
            ProjectId::GENERAL,
            kind,
            "Look at the attached screenshot. What color is its left half? \
             Reply with one lowercase word and nothing else.",
            StartOptions {
                mode: Some(Mode::Ask),
                attachments: vec![staged.id],
                ..StartOptions::default()
            },
        )
        .await
        .unwrap();
    let chat = wait_idle(&store, id).await;
    assert_eq!(chat.status, chats::ChatStatus::Idle, "the turn ran");

    let rows: Vec<Row> = store
        .read(|conn| chats::range(conn, id, 1, chat.rows))
        .unwrap()
        .iter()
        .filter_map(|row| serde_json::from_str(&row.json).ok())
        .collect();
    let attached = rows
        .iter()
        .find_map(|row| match row {
            Row::User { attachments, .. } => Some(attachments.clone()),
            _ => None,
        })
        .expect("the user row");
    assert_eq!(attached.len(), 1, "{attached:?}");
    let sent = attached[0].sent.as_ref().expect("scaled before sending");
    assert!(
        sent.width < 3000 && sent.height < 2000,
        "{}×{}",
        sent.width,
        sent.height
    );
    let answer = rows
        .iter()
        .rev()
        .find_map(|row| match row {
            Row::Assistant {
                text,
                commentary: false,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default();
    println!(
        "{kind:?} saw a {}×{} copy and answered: {answer}",
        sent.width, sent.height
    );
    // The one word, not a word that merely contains it ("shared").
    let word: String = answer
        .chars()
        .filter(char::is_ascii_alphabetic)
        .collect::<String>()
        .to_lowercase();
    assert_eq!(word, "red", "{answer}");
    service.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Claude Code profile"]
async fn claude_sees_a_pasted_large_screenshot() {
    live_screenshot(AgentKind::Claude, CLAUDE_MODEL).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses a signed-in Codex profile"]
async fn codex_sees_a_pasted_large_screenshot() {
    live_screenshot(AgentKind::Codex, CODEX_MODEL).await;
}
