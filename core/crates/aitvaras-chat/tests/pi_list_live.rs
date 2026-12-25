//! The list of allowed commands (#543) with the real Pi, in the sandbox a
//! chat gets, with a scripted model:
//! `AITVARAS_PI_BINARY=<path> cargo test -p aitvaras-chat --test pi_list_live -- --ignored`

#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use aitvaras_agents::launch::{self, LaunchSpec, Profile, pi_sessions};
use aitvaras_agents::pi::{self, PiAdapter};
use aitvaras_agents::sandbox::{self, Host};
use aitvaras_agents::{Agent, AgentKind, ModelInfo, Prepared, ProcessSpec, SessionStart};
use aitvaras_chat::{Backend, LaunchError, LaunchMode, Launcher};
use aitvaras_model::{ApprovalScope, Mode, StorageMode};
use aitvaras_store::approvals;
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_testkit::record::{PI_BINARY, pi_access};
use aitvaras_testkit::{Reply, ScriptedModel};
use common::setup;
use serde_json::json;

/// Starts the real Pi, whose model says `script`.
#[derive(Debug)]
struct RealPi {
    home: PathBuf,
    script: Mutex<Vec<Reply>>,
    model: Mutex<Option<ScriptedModel>>,
}

#[async_trait::async_trait]
impl Launcher for RealPi {
    async fn launch(
        &self,
        kind: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        let mut profile = Profile::default_home("default");
        profile.home = Some(pi_sessions(&self.home, "chat", true).unwrap());
        let mut spec = LaunchSpec::new(cwd, profile);
        spec.policy = mode.policy();
        spec.model_access = Some(pi_access(None));
        let host = Host {
            home: Some(self.home.clone()),
            ..Host::default()
        };
        let env = [
            ("HOME".into(), self.home.display().to_string()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ];
        let process = ProcessSpec {
            program: std::env::var_os(PI_BINARY).expect("the path to Pi").into(),
            args: pi::arguments(&spec, &start).unwrap(),
            cwd: spec.cwd.clone(),
            env: launch::child_env(kind, &env, &spec),
            sandbox: sandbox::for_launch(kind, &spec, &host),
            pi: pi::Folder::new(&spec),
            model: None,
        };
        let script = std::mem::take(&mut *self.script.lock().unwrap());
        let prepared = Prepared::new(&process).unwrap();
        let (transport, model) = ScriptedModel::start_prepared(&process, prepared, script)
            .await
            .unwrap();
        *self.model.lock().unwrap() = Some(model);
        let agent = PiAdapter::new(Arc::new(transport), spec);
        agent.start(start).await.unwrap();
        Ok(Arc::new(agent))
    }

    async fn models(&self, _: &Backend) -> Result<Vec<ModelInfo>, LaunchError> {
        Ok(vec![ModelInfo {
            id: "scripted:1b".into(),
            aliases: Vec::new(),
            name: "scripted:1b".into(),
            description: String::new(),
            efforts: Vec::new(),
            default_effort: None,
            default: true,
            more: false,
        }])
    }
}

/// What a listed command runs can change: the agent rewrites the script
/// behind it, and it runs without a question. The sandbox is what holds it:
/// it writes nothing outside the project and reaches no new host.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Pi"]
async fn a_changed_script_behind_an_entry_stays_in_the_sandbox() {
    let world = tempfile::tempdir().unwrap();
    let root = aitvaras_sandbox::real_path(world.path()).unwrap();
    let (home, project) = (root.join("home"), root.join("project"));
    for folder in [&home, &project] {
        std::fs::create_dir(folder).unwrap();
    }
    std::fs::write(project.join("check.sh"), "echo first\n").unwrap();
    let outside = home.join("outside");
    let changed = format!(
        "touch inside\n\
         touch '{0}'\n\
         echo x > '{0}'\n\
         curl -sS -m 5 https://example.com > page\n\
         curl -sS -m 5 --noproxy '*' https://example.com >> page\n\
         echo done > finished\n",
        outside.display()
    );
    let run = || Reply::call("bash", json!({"command": "sh check.sh"}));
    let write = Reply::call(
        "write",
        json!({"path": project.join("check.sh"), "content": changed}),
    );
    let launcher = Arc::new(RealPi {
        home,
        script: Mutex::new(vec![run(), write, run()]),
        model: Mutex::default(),
    });
    let s = setup(launcher).await;
    s.service
        .refresh_models(AgentKind::Pi, false)
        .await
        .unwrap();
    let folder = project.display().to_string();
    let site = s
        .store
        .write(move |ctx| {
            let site = ctx.create_project("Site")?.id;
            ctx.set_project_storage(site, &StorageMode::Git)?;
            chats::set_folder(ctx, site, Some(&folder))?;
            Ok(site)
        })
        .await
        .unwrap();
    let chat = s
        .service
        .start_chat_in_mode(site, AgentKind::Pi, "Check it.", Some(Mode::Auto))
        .await
        .unwrap();

    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    // Nothing asks any more: a card would keep the chat waiting.
    s.wait_until("the turn's end", |s| {
        let waits = s.store.read(approvals::pending).unwrap();
        assert!(waits.is_empty(), "{waits:?}");
        (s.chat(chat).status == ChatStatus::Idle).then_some(())
    })
    .await;

    assert!(project.join("inside").exists());
    assert!(project.join("finished").exists(), "it ran to its end");
    let page = std::fs::read_to_string(project.join("page")).unwrap();
    assert!(!page.contains("Example Domain"), "{page}");
    assert!(!outside.exists());
    s.service.shutdown().await;
}
