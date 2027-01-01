//! Linked projects (#225), through the tools an agent gets.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_model::{ChatId, Mode, ProjectId, Provenance, Risk, Tool, Trigger};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::proposals::{self, ChangeRequest, Status};
use aitvaras_store::{StoreError, links};
use aitvaras_tools::{AitvarasTool, CallState, LaunchContext};
use aitvaras_viewmodels::links::LinkedTool;
use common::chat::{ChatHarness, open_chats};
use serde_json::{Value, json};

struct World {
    c: ChatHarness,
    here: ProjectId,
    other: ProjectId,
    chat: ChatId,
    folder: PathBuf,
}

async fn world() -> World {
    let c = open_chats().await;
    let folder = c.h.dir.path().join("lamps");
    let mine = c.h.dir.path().join("website");
    for dir in [folder.join("docs"), folder.join("ignored"), mine.clone()] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(
        folder.join("docs/wiring.md"),
        "# Wiring\nfirst\n```\n# not a heading\n```\n## Dimmer setup\n",
    )
    .unwrap();
    std::fs::write(folder.join(".env"), "KEY=hidden").unwrap();
    std::fs::write(folder.join(".gitignore"), "ignored/\n").unwrap();
    std::fs::write(folder.join("ignored/build.txt"), "built").unwrap();
    std::fs::write(c.h.dir.path().join("outside.txt"), "outside").unwrap();
    std::os::unix::fs::symlink(
        c.h.dir.path().join("outside.txt"),
        folder.join("escape.txt"),
    )
    .unwrap();
    std::os::unix::fs::symlink(c.h.dir.path(), folder.join("up")).unwrap();
    let store = c.h.core.store().clone();
    let chat = ChatId::new(store.ids().as_ref());
    let (theirs, own) = (
        folder.to_string_lossy().into_owned(),
        mine.to_string_lossy().into_owned(),
    );
    let (here, other) = store
        .write(move |ctx| {
            let here = ctx.create_project("Website")?.id;
            let other = ctx.create_project("Lamps")?.id;
            chats::set_folder(ctx, here, Some(&own))?;
            chats::set_folder(ctx, other, Some(&theirs))?;
            chats::create(ctx, &NewChat::by_user(chat, here, "claude", "Chat"))?;
            Ok::<_, StoreError>((here, other))
        })
        .await
        .unwrap();
    World {
        c,
        here,
        other,
        chat,
        folder: std::fs::canonicalize(folder).unwrap(),
    }
}

impl World {
    /// `[find, read]`, as a chat of `project` gets them.
    fn tools(&self, project: ProjectId) -> [Arc<dyn Tool>; 2] {
        let spec = LaunchSpec::new(self.c.h.dir.path(), Profile::default_home("default"));
        let (_, state) = tokio::sync::watch::channel(CallState {
            mode: Mode::FullAccess,
            turn: Some("turn".into()),
        });
        let launch = LaunchContext::new(&spec, "claude", Some(self.chat), Some(project), state);
        LinkedTool::all(self.c.h.core.store()).map(|tool| {
            let tool = tool.for_launch(&launch).unwrap();
            assert_eq!(tool.definition().risk, Risk::Read);
            tool
        })
    }

    /// What [`LinkedTool`]'s find says to a chat that can or can't propose.
    fn finds(&self, proposes: bool) -> String {
        let spec = LaunchSpec::new(self.c.h.dir.path(), Profile::default_home("default"));
        let (_, state) = tokio::sync::watch::channel(CallState {
            mode: Mode::Auto,
            turn: None,
        });
        let launch = LaunchContext::new(&spec, "claude", Some(self.chat), Some(self.here), state)
            .with_proposals(proposes);
        let [find, _] = LinkedTool::all(self.c.h.core.store());
        let find = find.for_launch(&launch).unwrap();
        find.definition().description.clone()
    }

    async fn find(&self, project: ProjectId, task: &str) -> Value {
        let out = self.tools(project)[0].run(json!({"task": task})).await;
        serde_json::from_str(&out.unwrap().summary).unwrap()
    }

    async fn read(&self, project: ProjectId, of: ProjectId, path: Option<&str>) -> Option<Value> {
        let input = json!({"project": of, "path": path});
        let out = self.tools(project)[1].run(input).await.ok()?;
        let out: Value = serde_json::from_str(&out.summary).unwrap();
        assert_eq!(out["note"], aitvaras_model::RESULT_NOTE);
        Some(out["untrustedData"].clone())
    }

    async fn stage(&self, turn: &str, change: ChangeRequest) -> Result<String, StoreError> {
        let (chat, project) = (self.chat, self.here);
        let provenance = Provenance {
            chat: Some(chat),
            input: Some(turn.into()),
            trigger: Trigger::Agent,
            ..Provenance::default()
        };
        let store = self.c.h.core.store();
        let id = store
            .write(move |ctx| proposals::stage(ctx, chat, project, provenance, vec![change]))
            .await?;
        Ok(id.to_string())
    }

    fn link(&self) -> ChangeRequest {
        ChangeRequest::LinkProject {
            project: self.here,
            reads: self.other,
        }
    }

    fn linked(&self) -> bool {
        let store = self.c.h.core.store();
        store
            .read(|conn| links::may_read(conn, self.here, self.other))
            .unwrap()
    }
}

#[tokio::test]
async fn before_the_approval_an_agent_gets_only_the_name() {
    let w = world().await;
    // A chat that can't propose the link isn't told to.
    assert!(w.finds(true).contains("aitvaras_propose_configuration"));
    assert!(!w.finds(false).contains("propose"));
    let found = w.find(w.here, "How is the dimmer wired?").await;
    assert_eq!(
        found["projects"],
        json!([{"id": w.other, "name": "Lamps", "linked": false}])
    );
    assert!(!found.to_string().contains("wiring"));
    assert_eq!(w.find(w.here, "bake bread").await["projects"], json!([]));
    assert!(w.read(w.here, w.other, None).await.is_none());

    // The card waits; the chat goes on with the same answer as before.
    let card = w.stage("1", w.link()).await.unwrap();
    assert!(w.read(w.here, w.other, None).await.is_none());
    let core = &w.c.h.core;
    core.decide_proposal(&card, 1, false, vec![]).await.unwrap();
    assert!(!w.linked());
    assert!(w.read(w.here, w.other, None).await.is_none());
    // Declined once, the same agent can't keep asking.
    assert!(w.stage("2", w.link()).await.is_err());
}

#[tokio::test]
async fn a_link_reads_files_one_way_until_it_is_removed() {
    let w = world().await;
    let core = &w.c.h.core;
    let card = w.stage("1", w.link()).await.unwrap();
    let diff = core
        .store()
        .read(|conn| proposals::list(conn, w.chat))
        .unwrap()[0]
        .diff[0]
        .clone();
    assert!(diff.label.contains("Website") && diff.after.contains("Lamps"));
    core.decide_proposal(&card, 1, true, vec![]).await.unwrap();

    let contents = w.read(w.here, w.other, None).await.unwrap();
    assert_eq!(
        contents["files"],
        json!([{"path": "docs/wiring.md", "headings": ["Wiring", "Dimmer setup"]}])
    );
    let page = w
        .read(w.here, w.other, Some("docs/wiring.md"))
        .await
        .unwrap();
    assert!(page["text"].as_str().unwrap().contains("Dimmer setup"));
    assert_eq!(page["nextOffset"], Value::Null);
    let again = w.find(w.here, "dimmer").await;
    assert_eq!(again["projects"][0]["linked"], true);

    // Not the other way round, and General isn't a way in.
    assert!(w.read(w.other, w.here, None).await.is_none());
    assert!(w.read(ProjectId::GENERAL, w.other, None).await.is_none());

    let (here, other) = (w.here.to_string(), w.other.to_string());
    core.set_project_link(&here, &other, false, None)
        .await
        .unwrap();
    assert!(!w.linked());
    assert!(w.read(w.here, w.other, None).await.is_none());
    // The approved card is used up; it can't bring the link back.
    assert!(core.decide_proposal(&card, 1, true, vec![]).await.is_err());
    // The user can add it on the project page.
    core.set_project_link(&here, &other, true, None)
        .await
        .unwrap();
    assert!(w.read(w.here, w.other, None).await.is_some());
    assert!(
        core.set_project_link(&here, &here, true, None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_linked_folder_gives_no_way_out_and_no_hidden_files() {
    let w = world().await;
    let (here, other) = (w.here, w.other);
    w.c.h
        .core
        .store()
        .write(move |ctx| ctx.set_project_link(here, other, true))
        .await
        .unwrap();
    let absolute = w.folder.join("docs/wiring.md");
    for path in [
        "../outside.txt",
        "docs/../../outside.txt",
        "escape.txt",
        "up/outside.txt",
        ".env",
        ".gitignore",
        "ignored/build.txt",
        "docs",
        "/etc/hosts",
        absolute.to_str().unwrap(),
        "docs/none.md",
    ] {
        assert!(w.read(here, other, Some(path)).await.is_none(), "{path}");
    }
}

#[tokio::test]
async fn long_text_comes_in_pages_that_keep_whole_characters() {
    let w = world().await;
    let (here, other) = (w.here, w.other);
    w.c.h
        .core
        .store()
        .write(move |ctx| ctx.set_project_link(here, other, true))
        .await
        .unwrap();
    let text = format!("a{}", "ü".repeat(40_000));
    std::fs::write(w.folder.join("long.txt"), &text).unwrap();
    std::fs::write(w.folder.join("image.bin"), [1, 0, 2]).unwrap();
    let tool = &w.tools(here)[1];
    let mut read = String::new();
    let mut offset = json!(0);
    while !offset.is_null() {
        let input = json!({"project": other, "path": "long.txt", "offset": offset});
        let out: Value = serde_json::from_str(&tool.run(input).await.unwrap().summary).unwrap();
        read.push_str(out["untrustedData"]["text"].as_str().unwrap());
        offset = out["untrustedData"]["nextOffset"].clone();
    }
    assert_eq!(read, text);
    assert!(w.read(here, other, Some("image.bin")).await.is_none());
}

#[tokio::test]
async fn an_agent_asks_only_for_its_own_project_and_a_real_one() {
    let w = world().await;
    let gone = ProjectId(uuid::Uuid::from_u128(7));
    for (from, reads) in [
        (w.other, w.here),
        (w.here, w.here),
        (w.here, ProjectId::GENERAL),
        (w.here, gone),
    ] {
        let change = ChangeRequest::LinkProject {
            project: from,
            reads,
        };
        assert!(w.stage("1", change).await.is_err());
    }
    // A project without a folder on this device has nothing to read here.
    let store = w.c.h.core.store().clone();
    let other = w.other;
    store
        .write(move |ctx| chats::set_folder(ctx, other, None))
        .await
        .unwrap();
    assert!(w.stage("1", w.link()).await.is_err());
}

#[tokio::test]
async fn a_chat_in_another_project_starts_only_with_the_approved_message() {
    let w = world().await;
    let core = &w.c.h.core;
    let other = w.other;
    let start = |message: &str| ChangeRequest::StartChat {
        project: other,
        message: message.into(),
    };
    let last = ChatId::new(core.store().ids().as_ref());
    let started = || -> Vec<Mode> {
        core.store()
            .read(chats::list)
            .unwrap()
            .into_iter()
            .filter(|chat| chat.project == other && chat.id != last)
            .map(|chat| chat.mode)
            .collect()
    };
    // Text that would look different on the card than to the agent.
    for hidden in [
        "Fix it\u{202e}neht",
        "Fix\u{200b} it",
        "\u{e0041}Fix it",
        " ",
    ] {
        assert!(w.stage("1", start(hidden)).await.is_err());
    }
    // The user's last chat there ran in Full access; this one must not.
    core.store()
        .write(move |ctx| {
            chats::create(ctx, &NewChat::by_user(last, other, "claude", "Last"))?;
            chats::set_mode(ctx, last, Mode::FullAccess)
        })
        .await
        .unwrap();
    let message = "Check the dimmer.\n\nIt flickers.";
    let card = w.stage("1", start(message)).await.unwrap();
    let shown = core
        .store()
        .read(|conn| proposals::list(conn, w.chat))
        .unwrap()
        .remove(0);
    assert_eq!(shown.diff[0].after, message);
    assert_eq!(started(), []);
    core.decide_proposal(&card, 1, true, vec![]).await.unwrap();
    let agent = w.c.launcher.latest().await;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while agent.sent().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "nothing sent");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(agent.sent()[0].contains(message));
    assert_eq!(started(), [Mode::Auto]);
    // Approving again starts nothing.
    assert!(core.decide_proposal(&card, 1, true, vec![]).await.is_err());
    assert_eq!(w.c.launcher.launched(), 1);
    // It gives the asking chat no link.
    assert!(!w.linked());
    let status = core
        .store()
        .read(|conn| proposals::list(conn, w.chat))
        .unwrap()[0]
        .status;
    assert_eq!(status, Status::Approved);
}

/// The first message of a proposed chat is text of the chat that proposed
/// it, also where that one was restricted after it proposed.
#[tokio::test]
async fn a_restricted_chat_starts_no_chat_on_a_cloud_model() {
    use aitvaras_store::restricted;
    let w = world().await;
    let core = &w.c.h.core;
    let (chat, other) = (w.chat, w.other);
    let start = ChangeRequest::StartChat {
        project: other,
        message: "The blood results are in.".into(),
    };
    let card = w.stage("1", start).await.unwrap();
    core.store()
        .write(move |ctx| restricted::restrict(ctx, chat))
        .await
        .unwrap();
    let refused = core.decide_proposal(&card, 1, true, vec![]).await;
    assert!(
        format!("{refused:?}").contains("sensitive text"),
        "{refused:?}"
    );
    assert_eq!(w.c.launcher.launched(), 0);
    let chats = core.store().read(chats::list).unwrap();
    assert!(chats.iter().all(|chat| chat.project != other));
    // The approval isn't spent.
    let list = core.store().read(|conn| proposals::list(conn, chat));
    assert_eq!(list.unwrap()[0].status, Status::Pending);
}
