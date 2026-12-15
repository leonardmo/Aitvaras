//! Two isolated chat launches in one temporary folder. Count the callback
//! separately from the marker so a generic fallback cannot pass as a hook.
#![allow(clippy::unwrap_used)]
mod common;

use aitvaras_agents::{
    Agent, AgentKind, SessionStart,
    claude::EditHook,
    launch::Profile,
    transcript::{Marker, Row},
};
use aitvaras_chat::{ChatLaunch, CliLauncher, LaunchError, LaunchMode, Launched, Launcher};
use aitvaras_model::{Mode, ProjectId};
use aitvaras_store::chats::ChatStatus;
use aitvaras_testkit::record::{CLAUDE_MODEL, check_profile, profile_home};
use async_trait::async_trait;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[derive(Debug)]
struct Probe(Arc<dyn EditHook>, Arc<AtomicBool>);
#[async_trait]
impl EditHook for Probe {
    async fn warning(&self, path: &str) -> Option<String> {
        let note = self.0.warning(path).await?;
        if note.contains("shared.txt") {
            self.1.store(true, Ordering::SeqCst);
        }
        Some(note)
    }
}

#[derive(Debug)]
struct Live(CliLauncher, Arc<AtomicBool>);
#[async_trait]
impl Launcher for Live {
    async fn launch(
        &self,
        k: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        self.0.launch(k, cwd, start, mode).await
    }
    async fn launch_chat(
        &self,
        k: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: LaunchMode,
        chat: &ChatLaunch,
    ) -> Result<Launched, LaunchError> {
        let mut launch = chat.clone();
        launch.edit_hook = Some(Arc::new(Probe(
            launch.edit_hook.take().unwrap(),
            self.1.clone(),
        )));
        if k == AgentKind::Codex {
            return recording(k, aitvaras_testkit::record::CODEX_MODEL)
                .launch_chat(k, cwd, start, mode, &launch)
                .await;
        }
        self.0.launch_chat(k, cwd, start, mode, &launch).await
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: two Claude Code launches in the recording profile"]
async fn live_overlap() {
    check_overlap(AgentKind::Claude).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: Claude Code and Codex in recording profiles"]
async fn live_overlap_mixed() {
    check_overlap(AgentKind::Codex).await;
}

fn recording(kind: AgentKind, model: &str) -> CliLauncher {
    let home = profile_home(kind).unwrap();
    check_profile(kind, &home).unwrap();
    CliLauncher::from_environment().with_profile(
        Profile {
            name: "recording".into(),
            home: Some(home),
            env: vec![],
            mcp: Default::default(),
        },
        model,
    )
}

async fn check_overlap(editor: AgentKind) {
    let kind = AgentKind::Claude;
    let launcher = recording(kind, CLAUDE_MODEL);
    let observed = Arc::new(AtomicBool::new(false));
    let s = common::setup(Arc::new(Live(launcher, observed.clone()))).await;
    let project = ProjectId::GENERAL;
    let folder = s
        .service
        .folder(project)
        .await
        .unwrap()
        .canonicalize()
        .unwrap();
    s.store
        .write(move |ctx| aitvaras_store::chats::set_folder(ctx, project, folder.to_str()))
        .await
        .unwrap();
    let mut changes = s.store.subscribe();
    let mut wait = async |id, question: bool| {
        tokio::time::timeout(Duration::from_secs(90), async {
            while s.chat(id).status.is_active() {
                if let Some(card) = s
                    .store
                    .read(aitvaras_store::approvals::pending)
                    .unwrap()
                    .first()
                {
                    panic!("Unexpected approval for {}", card.tool);
                }
                if question
                    && s.chat(id).status == ChatStatus::NeedsYou
                    && s.service
                        .live(id)
                        .open_requests
                        .iter()
                        .any(|r| r.invocation.is_none())
                {
                    break;
                }
                changes.recv().await.unwrap();
            }
            s.chat(id).status
        })
        .await
        .unwrap()
    };
    let request = "Use Write to create shared.txt with the single line alpha. Then use \
        AskUserQuestion to ask me whether to add beta or gamma. Wait for the answer.";
    let first = s
        .service
        .start_chat_in_mode(project, kind, request, Some(Mode::Auto))
        .await
        .unwrap();
    assert_eq!(wait(first, true).await, ChatStatus::NeedsYou);
    assert_eq!(
        s.service.running_chats(project).await.unwrap()[0].files,
        ["shared.txt"]
    );
    let request = "Read shared.txt and use Edit to append a second line delta, preserving the \
        first. This is an intentional concurrent edit. Do not use shell commands.";
    let request = if editor == AgentKind::Codex {
        request.replace("use Edit", "use apply_patch")
    } else {
        request.to_owned()
    };
    let second = s
        .service
        .start_chat_in_mode(project, editor, &request, Some(Mode::Auto))
        .await
        .unwrap();
    let status = wait(second, false).await;
    s.service.shutdown().await;
    assert_eq!(status, ChatStatus::Idle);
    assert_eq!(observed.load(Ordering::SeqCst), editor == AgentKind::Claude);
    assert!(
        s.rows(second)
            .iter()
            .any(|r| matches!(r,Row::Marker(Marker::Overlap(note)) if note.contains("shared.txt")))
    );
    let file = std::fs::read_to_string(s.dir.path().join("workspace/general/shared.txt")).unwrap();
    assert!(file.contains("alpha") && file.contains("delta"));
}
