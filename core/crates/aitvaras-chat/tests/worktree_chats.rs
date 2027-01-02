//! Chats in worktrees and the Changes view, through the chat service
//! (#204, chat.md "Git, worktrees, forge").

#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use aitvaras_agents::AgentKind;
use aitvaras_agents::transcript::{Marker, Row, ToolState};
use aitvaras_chat::git::{Forge, PullRequest};
use aitvaras_chat::plain::SETUP_TOOL;
use aitvaras_chat::{ChatError, Disagreement, PUSH_TOOL, StartOptions, WorktreeRemoval, short_id};
use aitvaras_model::settings::id;
use aitvaras_model::{ApprovalScope, ChatId, Mode, ProjectId, StorageMode};
use aitvaras_store::{approvals, chats, worktrees};
use common::{FakeAgent, FakeLauncher, Setup, setup};

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct Git {
    repo: PathBuf,
    remote: PathBuf,
    root: PathBuf,
    project: ProjectId,
}

/// A git project whose folder is a repository on `main` with a bare
/// `origin`; worktrees go under the test's folder.
async fn git_project(s: &Setup) -> Git {
    let root = s.dir.path().canonicalize().unwrap();
    let repo = root.join("repo");
    let remote = root.join("remote.git");
    std::fs::create_dir(&repo).unwrap();
    sh(&root, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    sh(&repo, &["init", "-q", "-b", "main"]);
    sh(&repo, &["config", "user.name", "Alex"]);
    sh(&repo, &["config", "user.email", "alex@example.org"]);
    sh(&repo, &["config", "commit.gpgSign", "false"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-q", "-m", "First"]);
    sh(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    sh(&repo, &["push", "-q", "-u", "origin", "main"]);
    let folder = repo.to_string_lossy().into_owned();
    let project = s
        .store
        .write(move |ctx| {
            let project = ctx.create_project("Site")?;
            ctx.set_project_storage(project.id, &StorageMode::Git)?;
            chats::set_folder(ctx, project.id, Some(&folder))?;
            Ok(project.id)
        })
        .await
        .unwrap();
    s.service.set_worktree_home(root.join("Worktrees"));
    Git {
        repo,
        remote,
        root,
        project,
    }
}

async fn start(s: &Setup, g: &Git, worktree: bool) -> ChatId {
    s.service
        .start_chat_with(
            g.project,
            AgentKind::Claude,
            "Fix the header",
            StartOptions {
                worktree,
                ..StartOptions::default()
            },
        )
        .await
        .unwrap()
}

/// Starts a chat and ends its first turn.
async fn started(s: &Setup, fake: &FakeLauncher, g: &Git, worktree: bool) -> ChatId {
    let before = fake.launched();
    let chat = start(s, g, worktree).await;
    s.wait_until("the agent to have the message", |_| {
        (fake.launched() > before && !fake.latest().sent().is_empty()).then_some(())
    })
    .await;
    fake.latest().end_turn();
    s.wait_until("the turn to end", |s| {
        (!s.chat(chat).status.is_active()).then_some(())
    })
    .await;
    chat
}

fn worktree_of(s: &Setup, chat: ChatId) -> worktrees::WorktreeRecord {
    s.store.read(|c| worktrees::get(c, chat)).unwrap().unwrap()
}

/// A review reads the worktree of the chat it reviews, which stays while it
/// runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_review_works_in_the_chats_worktree() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let chat = started(&s, &fake, &g, true).await;
    let path = worktree_of(&s, chat).path;
    s.service.send(chat, "Write a.rs").await.unwrap();
    s.wait_until("the message", |_| {
        (fake.latest().sent().len() == 2).then_some(())
    })
    .await;
    let agent = fake.latest();
    agent.emit(aitvaras_agents::AgentEvent::ToolStarted {
        call: "a".into(),
        name: "Write".into(),
        input: serde_json::json!({ "file_path": format!("{path}/a.rs") }),
    });
    agent.emit(aitvaras_agents::AgentEvent::ToolFinished {
        call: "a".into(),
        status: aitvaras_agents::ToolStatus::Succeeded,
        output: serde_json::json!("ok"),
    });
    agent.end_turn();
    s.wait_until("the turn to end", |s| {
        (!s.chat(chat).status.is_active()).then_some(())
    })
    .await;
    let before = fake.launched();
    s.service.start_review(chat, false).await.unwrap();
    s.wait_until("the reviewer", |_| {
        (fake.launched() > before && !fake.latest().sent().is_empty()).then_some(())
    })
    .await;
    assert_eq!(
        fake.cwds.lock().unwrap().last().unwrap(),
        Path::new(&path),
        "not the checkout"
    );
    assert!(s.service.remove_worktree(chat, true).await.is_err());
    assert!(Path::new(&path).is_dir());
}

/// Approves the next card and returns its summary.
async fn approve_next(s: &Setup) -> String {
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    card.summary
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_in_a_worktree_works_on_its_own_branch() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let chat = started(&s, &fake, &g, true).await;

    let worktree = worktree_of(&s, chat);
    let branch = format!("aitvaras/chat-{}", short_id(chat));
    assert_eq!(worktree.branch, branch);
    assert_eq!(worktree.repo, g.repo.to_string_lossy());
    assert_eq!(worktree.base, sh(&g.repo, &["rev-parse", "main"]));
    assert_eq!(worktree.base_branch.as_deref(), Some("main"));
    let path = PathBuf::from(&worktree.path);
    assert!(path.starts_with(g.root.join("Worktrees/Site")), "{path:?}");
    assert_eq!(fake.cwds.lock().unwrap()[0], path);
    assert_eq!(sh(&path, &["branch", "--show-current"]), branch);
    let facts = fake.latest().catch_ups()[0].clone().unwrap();
    assert!(
        facts.contains("fresh git worktree") && facts.contains(&branch),
        "{facts}"
    );
    assert!(facts.contains("propose it"), "{facts}");

    // The checkout itself is untouched.
    assert_eq!(sh(&g.repo, &["branch", "--show-current"]), "main");

    // A chat that can't propose the setup command isn't told to.
    s.store
        .write(move |ctx| {
            let id = chat.to_string().replace('-', "");
            let sql = format!("UPDATE chats SET user_started = 0 WHERE id = x'{id}'");
            ctx.conn().execute(&sql, ())?;
            Ok(())
        })
        .await
        .unwrap();
    let fake = Arc::new(FakeLauncher::default());
    let s = s.restart(fake.clone()).await;
    s.service.send(chat, "go on").await.unwrap();
    s.wait_until("the next turn", |_| {
        (fake.launched() == 1 && !fake.latest().catch_ups().is_empty()).then_some(())
    })
    .await;
    let facts = fake.latest().catch_ups()[0].clone().unwrap();
    assert!(facts.contains("fresh git worktree"), "{facts}");
    assert!(!facts.contains("propose"), "{facts}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_composer_suggests_a_worktree_while_a_chat_runs_in_the_checkout() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    assert!(!s.service.suggests_worktree(g.project).await.unwrap());

    let first = start(&s, &g, false).await;
    s.wait_until("the agent", |_| (fake.launched() == 1).then_some(()))
        .await;
    assert!(s.service.suggests_worktree(g.project).await.unwrap());
    let running = s.service.running_chats(g.project).await.unwrap();
    assert_eq!(running.len(), 1);
    assert_eq!((running[0].chat, &running[0].worktree), (first, &None));
    assert_eq!(running[0].branch.as_deref(), Some("main"));
    fake.latest().end_turn();
    s.wait_until("the turn to end", |s| {
        (!s.chat(first).status.is_active()).then_some(())
    })
    .await;
    assert!(!s.service.suggests_worktree(g.project).await.unwrap());

    // A chat in a worktree leaves the checkout free.
    let second = start(&s, &g, true).await;
    s.wait_until("the agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    assert!(!s.service.suggests_worktree(g.project).await.unwrap());
    let running = s.service.running_chats(g.project).await.unwrap();
    assert_eq!(running[0].chat, second);
    assert!(running[0].worktree.is_some());

    // General isn't a git project: never a worktree.
    assert!(
        !s.service
            .suggests_worktree(ProjectId::GENERAL)
            .await
            .unwrap()
    );
    assert!(matches!(
        s.service
            .start_chat_with(
                ProjectId::GENERAL,
                AgentKind::Claude,
                "hi",
                StartOptions {
                    worktree: true,
                    ..StartOptions::default()
                }
            )
            .await,
        Err(ChatError::Invalid(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_chats_start_worktrees_at_once() {
    let fake = Arc::new(FakeLauncher::default());
    let s = Arc::new(setup(fake.clone()).await);
    let g = Arc::new(git_project(&s).await);
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let s = Arc::clone(&s);
            let g = Arc::clone(&g);
            tokio::spawn(async move { start(&s, &g, true).await })
        })
        .collect();
    let mut chats = Vec::new();
    for handle in handles {
        chats.push(handle.await.unwrap());
    }
    let registered = s.store.read(worktrees::list).unwrap();
    assert_eq!(registered.len(), 4);
    let mut paths: Vec<&str> = registered.iter().map(|w| w.path.as_str()).collect();
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), 4);
    let listed = sh(&g.repo, &["worktree", "list"]);
    assert_eq!(listed.lines().count(), 5, "{listed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_deleted_by_hand_is_gone_until_recreated_from_its_branch() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let chat = started(&s, &fake, &g, true).await;
    let worktree = worktree_of(&s, chat);
    let path = PathBuf::from(&worktree.path);
    std::fs::write(path.join("work.txt"), "kept\n").unwrap();
    s.service.commit(chat, "Work", vec![]).await.unwrap();
    std::fs::remove_dir_all(&path).unwrap();

    s.service.reconcile_worktrees().await.unwrap();
    assert!(worktree_of(&s, chat).gone);
    assert_eq!(
        s.service.disagreement(chat).await.unwrap(),
        Some(Disagreement::Gone)
    );
    assert!(matches!(
        s.service.commit(chat, "More", vec![]).await,
        Err(ChatError::GitState(_))
    ));
    // A turn says so instead of running somewhere else.
    let Err(ChatError::GitState(message)) = s.service.send(chat, "go on").await else {
        panic!("a turn started without its worktree");
    };
    assert!(message.contains("Recreate it from its branch"), "{message}");
    assert_eq!(s.chat(chat).status, chats::ChatStatus::Idle);
    assert_eq!(fake.launched(), 1);

    s.service.recreate_worktree(chat).await.unwrap();
    let back = worktree_of(&s, chat);
    assert!(!back.gone);
    assert_eq!(
        std::fs::read_to_string(Path::new(&back.path).join("work.txt")).unwrap(),
        "kept\n"
    );
    s.service.reconcile_worktrees().await.unwrap();
    assert!(!worktree_of(&s, chat).gone);
    assert_eq!(s.service.disagreement(chat).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_switched_or_rebased_by_hand_asks_before_any_git_action() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let chat = started(&s, &fake, &g, true).await;
    let worktree = worktree_of(&s, chat);
    let path = PathBuf::from(&worktree.path);

    // Switched by hand.
    sh(&path, &["switch", "-q", "-c", "by-hand"]);
    let changes = s.service.changes(chat).await.unwrap();
    assert!(changes.disagreement.unwrap().contains("by-hand"));
    std::fs::write(path.join("a.txt"), "a\n").unwrap();
    assert!(matches!(
        s.service.commit(chat, "A", vec![]).await,
        Err(ChatError::GitState(_))
    ));
    assert!(matches!(
        s.service.push(chat).await,
        Err(ChatError::GitState(_))
    ));
    s.service.accept_git_state(chat).await.unwrap();
    assert_eq!(worktree_of(&s, chat).branch, "by-hand");
    s.service.commit(chat, "A", vec![]).await.unwrap();

    // Rebased by hand onto a commit that doesn't contain its base.
    sh(
        &g.repo,
        &["commit", "-q", "--allow-empty", "-m", "Main moves"],
    );
    let orphan = sh(&path, &["commit-tree", "-m", "Orphan", "HEAD^{tree}"]);
    sh(&path, &["reset", "-q", "--hard", &orphan]);
    assert!(matches!(
        s.service.disagreement(chat).await.unwrap(),
        Some(Disagreement::Rebased { .. })
    ));
    s.service.accept_git_state(chat).await.unwrap();
    assert_eq!(s.service.disagreement(chat).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unowned_aitvaras_worktree_is_listed_never_removed() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let owned = started(&s, &fake, &g, true).await;
    let stray = g.root.join("Worktrees/Site/stray");
    sh(
        &g.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "aitvaras/chat-00000000",
            stray.to_str().unwrap(),
        ],
    );
    let other = g.root.join("elsewhere");
    sh(
        &g.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "mine",
            other.to_str().unwrap(),
        ],
    );
    s.service.reconcile_worktrees().await.unwrap();
    let unowned = s.service.unowned_worktrees(g.project).await.unwrap();
    assert_eq!(unowned, [stray.canonicalize().unwrap()]);
    assert!(stray.is_dir());
    assert!(!worktree_of(&s, owned).gone);
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_removes_only_clean_merged_or_pushed_worktrees_without_asking() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;

    // Dirty: asks; confirmed, it goes and the branch stays.
    let dirty = started(&s, &fake, &g, true).await;
    let path = PathBuf::from(worktree_of(&s, dirty).path);
    std::fs::write(path.join("draft.txt"), "x\n").unwrap();
    let WorktreeRemoval::NeedsConfirmation(reason) =
        s.service.remove_worktree(dirty, false).await.unwrap()
    else {
        panic!("removed a dirty worktree without asking");
    };
    assert!(reason.contains("uncommitted"), "{reason}");
    s.service.set_archived(dirty, true).await.unwrap();
    assert!(s.chat(dirty).archived);
    assert!(path.is_dir());
    assert_eq!(
        std::fs::read_to_string(path.join("draft.txt")).unwrap(),
        "x\n"
    );
    assert_eq!(
        s.service.remove_worktree(dirty, true).await.unwrap(),
        WorktreeRemoval::Removed
    );
    assert!(!path.exists());
    assert!(
        s.store
            .read(|c| worktrees::get(c, dirty))
            .unwrap()
            .is_none()
    );
    let branch = format!("aitvaras/chat-{}", short_id(dirty));
    sh(&g.repo, &["rev-parse", "--verify", &branch]);

    // Clean but unmerged and unpushed: asks.
    let unmerged = started(&s, &fake, &g, true).await;
    let path = PathBuf::from(worktree_of(&s, unmerged).path);
    std::fs::write(path.join("feature.txt"), "x\n").unwrap();
    s.service.commit(unmerged, "Feature", vec![]).await.unwrap();
    let WorktreeRemoval::NeedsConfirmation(reason) =
        s.service.remove_worktree(unmerged, false).await.unwrap()
    else {
        panic!("removed an unmerged worktree without asking");
    };
    assert!(reason.contains("isn't merged or pushed"), "{reason}");

    // Pushed: goes without asking.
    let pushing = {
        let service = Arc::clone(&s.service);
        tokio::spawn(async move { service.push(unmerged).await })
    };
    approve_next(&s).await;
    pushing.await.unwrap().unwrap();
    assert_eq!(
        s.service.remove_worktree(unmerged, false).await.unwrap(),
        WorktreeRemoval::Removed
    );

    // Merged into main: goes without asking.
    let merged = started(&s, &fake, &g, true).await;
    let worktree = worktree_of(&s, merged);
    std::fs::write(Path::new(&worktree.path).join("m.txt"), "m\n").unwrap();
    s.service
        .commit(merged, "Merged work", vec![])
        .await
        .unwrap();
    sh(&g.repo, &["merge", "-q", "--ff-only", &worktree.branch]);
    s.service.set_archived(merged, true).await.unwrap();
    assert!(s.chat(merged).archived);
    assert!(!Path::new(&worktree.path).exists());
    assert!(
        s.store
            .read(|conn| worktrees::get(conn, merged))
            .unwrap()
            .is_none()
    );
    sh(&g.repo, &["rev-parse", "--verify", &worktree.branch]);

    // Clean and merged, but with an ignored file only it has: asks, since
    // removing would delete it.
    let ignored = started(&s, &fake, &g, true).await;
    let worktree = worktree_of(&s, ignored);
    sh(&g.repo, &["merge", "-q", "--ff-only", &worktree.branch]);
    std::fs::write(g.repo.join(".git/info/exclude"), ".env\n").unwrap();
    std::fs::write(Path::new(&worktree.path).join(".env"), "TOKEN=1\n").unwrap();
    let WorktreeRemoval::NeedsConfirmation(reason) =
        s.service.remove_worktree(ignored, false).await.unwrap()
    else {
        panic!("deleted an ignored file without asking");
    };
    assert!(reason.contains(".env"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn commit_discard_and_push_go_through_the_policy() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let chat = started(&s, &fake, &g, true).await;
    let worktree = worktree_of(&s, chat);
    let path = PathBuf::from(&worktree.path);
    std::fs::write(path.join("README.md"), "changed\n").unwrap();
    std::fs::write(path.join("scratch.txt"), "scratch\n").unwrap();

    let changes = s.service.changes(chat).await.unwrap();
    assert!(changes.in_worktree);
    assert_eq!(changes.status.files.len(), 2);
    assert_eq!(changes.push_refusal, None);
    assert!(
        s.service
            .diff(chat, "README.md")
            .await
            .unwrap()
            .contains("+changed")
    );

    // Discard always asks.
    let discarding = {
        let service = Arc::clone(&s.service);
        tokio::spawn(async move { service.discard(chat, vec!["scratch.txt".into()]).await })
    };
    let summary = approve_next(&s).await;
    assert!(summary.contains("Discard 1 file"), "{summary}");
    discarding.await.unwrap().unwrap();
    assert!(!path.join("scratch.txt").exists());

    // Commit is a reversible write: no card, but logged.
    let commit = s
        .service
        .commit(chat, "Change the readme", vec![])
        .await
        .unwrap();
    assert_eq!(commit, sh(&path, &["rev-parse", "HEAD"]));
    assert_eq!(
        sh(&path, &["log", "-1", "--format=%an %s"]),
        "Alex Change the readme"
    );
    assert!(s.store.read(approvals::pending).unwrap().is_empty());

    // Push asks; denied, nothing goes out.
    let pushing = {
        let service = Arc::clone(&s.service);
        tokio::spawn(async move { service.push(chat).await })
    };
    let card = s.pending_card().await;
    assert!(card.summary.contains(&worktree.branch), "{}", card.summary);
    s.engine
        .deny(card.id, Some("not yet".into()))
        .await
        .unwrap();
    assert!(pushing.await.unwrap().is_err());
    assert!(
        Command::new("git")
            .current_dir(&g.remote)
            .args(["rev-parse", "--verify", "-q", &worktree.branch])
            .output()
            .unwrap()
            .stdout
            .is_empty()
    );

    // Approved, the chat's own branch goes to origin.
    let pushing = {
        let service = Arc::clone(&s.service);
        tokio::spawn(async move { service.push(chat).await })
    };
    approve_next(&s).await;
    pushing.await.unwrap().unwrap();
    assert_eq!(sh(&g.remote, &["rev-parse", &worktree.branch]), commit);
    let tools: Vec<String> = s.entries().iter().map(|e| e.tool.clone()).collect();
    assert!(tools.iter().any(|t| t == PUSH_TOOL), "{tools:?}");
    assert!(
        tools.iter().any(|t| t == aitvaras_chat::COMMIT_TOOL),
        "{tools:?}"
    );
}

/// Even approved, the push tool only pushes a worktree chat's own branch,
/// whatever branch the worktree has checked out now.
#[tokio::test(flavor = "multi_thread")]
async fn the_push_tool_pushes_only_the_chats_own_branch() {
    use aitvaras_model::{InvocationId, Mode, Provenance, Trigger};
    use aitvaras_policy::{CallResult, ToolCall};
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let chat = started(&s, &fake, &g, true).await;
    let path = PathBuf::from(worktree_of(&s, chat).path);
    sh(&path, &["switch", "-q", "-c", "other"]);
    let call = ToolCall {
        tool: PUSH_TOOL.to_owned(),
        input: serde_json::json!({ "chat": chat.to_string(), "branch": "other" }),
        project: Some(g.project),
        provenance: Provenance {
            chat: Some(chat),
            trigger: Trigger::User,
            ..Provenance::default()
        },
        chat_mode: false,
        mode: Mode::Auto,
    };
    let engine = Arc::clone(&s.engine);
    let pushing = tokio::spawn(async move {
        engine
            .invoke(InvocationId(uuid::Uuid::new_v4()), call)
            .await
    });
    approve_next(&s).await;
    let result = pushing.await.unwrap().unwrap();
    assert!(
        !matches!(result, CallResult::Succeeded(_)),
        "pushed another branch"
    );
    assert!(
        Command::new("git")
            .current_dir(&g.remote)
            .args(["rev-parse", "--verify", "-q", "other"])
            .output()
            .unwrap()
            .stdout
            .is_empty()
    );
}

/// After its worktree is removed, an idle chat's agent doesn't keep
/// working in the deleted folder: the next turn launches it in the
/// checkout.
#[tokio::test(flavor = "multi_thread")]
async fn removing_a_worktree_relaunches_the_idle_agent_where_the_chat_works_now() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let chat = started(&s, &fake, &g, true).await;
    s.service.remove_worktree(chat, true).await.unwrap();
    let before = fake.launched();
    s.service.send(chat, "Go on").await.unwrap();
    s.wait_until("a new launch", |_| (fake.launched() > before).then_some(()))
        .await;
    let cwd = fake.cwds.lock().unwrap().last().cloned().unwrap();
    assert_eq!(cwd, g.repo.canonicalize().unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_in_the_checkout_never_pushes_the_default_branch() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let chat = started(&s, &fake, &g, false).await;
    std::fs::write(g.repo.join("README.md"), "on main\n").unwrap();
    s.service.commit(chat, "On main", vec![]).await.unwrap();
    let changes = s.service.changes(chat).await.unwrap();
    assert!(!changes.in_worktree);
    assert!(changes.push_refusal.unwrap().contains("default branch"));
    let pushing = {
        let service = Arc::clone(&s.service);
        tokio::spawn(async move { service.push(chat).await })
    };
    // Even approved, the tool refuses: the remote's main stays.
    approve_next(&s).await;
    assert!(pushing.await.unwrap().is_err());
    assert_ne!(
        sh(&g.remote, &["rev-parse", "main"]),
        sh(&g.repo, &["rev-parse", "main"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_pull_request_from_the_preview_after_its_card() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let bin = g.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let gh = bin.join("gh");
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\necho https://forge.invalid/o/r/pull/1\n",
            bin.join("args").display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    s.service.set_forge(Forge {
        gh,
        glab: bin.join("glab"),
    });

    let chat = started(&s, &fake, &g, true).await;
    let worktree = worktree_of(&s, chat);
    std::fs::write(Path::new(&worktree.path).join("h.txt"), "h\n").unwrap();
    s.service
        .commit(chat, "Fix the header", vec![])
        .await
        .unwrap();
    // origin isn't a forge yet: no request.
    let preview = s.service.pull_request_preview(chat).await.unwrap();
    assert_eq!(
        preview,
        PullRequest {
            title: "Fix the header".into(),
            description: "- Fix the header".into(),
            base: "main".into(),
            head: worktree.branch.clone(),
            draft: true,
        }
    );
    assert!(s.service.changes(chat).await.unwrap().forge.is_none());
    assert!(
        s.service
            .open_pull_request(chat, preview.clone())
            .await
            .is_err()
    );

    sh(
        &g.repo,
        &["remote", "set-url", "origin", "https://github.com/o/r.git"],
    );
    let mut edited = preview.clone();
    edited.title = "Fix the header on small screens".into();
    let mut wrong = edited.clone();
    wrong.head = "main".into();
    assert!(s.service.open_pull_request(chat, wrong).await.is_err());
    let opening = {
        let service = Arc::clone(&s.service);
        tokio::spawn(async move { service.open_pull_request(chat, edited).await })
    };
    let summary = approve_next(&s).await;
    assert!(
        summary.contains("draft") && summary.contains("Fix the header on small screens"),
        "{summary}"
    );
    assert_eq!(
        opening.await.unwrap().unwrap(),
        "https://forge.invalid/o/r/pull/1"
    );
    let args = std::fs::read_to_string(bin.join("args")).unwrap();
    assert!(args.contains("--title=Fix the header on small screens"));
    assert!(args.contains(&format!("--head={}", worktree.branch)));
    assert!(args.contains("--draft"));
}

// MARK: Hooks an agent could plant (#227)

/// The chat's notices that name changed git hooks.
fn hook_notices(s: &Setup, chat: ChatId) -> Vec<String> {
    use aitvaras_agents::transcript::{Marker, Row};
    s.rows(chat)
        .into_iter()
        .filter_map(|row| match row {
            Row::Marker(Marker::Notice(text)) if text.contains("git hooks") => Some(text),
            _ => None,
        })
        .collect()
}

/// Husky's layout: hooks in a gitignored `.husky/_` inside the tree.
fn use_husky(repo: &Path) {
    std::fs::create_dir_all(repo.join(".husky/_")).unwrap();
    std::fs::write(repo.join(".husky/_/.gitignore"), "*\n").unwrap();
    sh(repo, &["config", "core.hooksPath", ".husky/_"]);
}

/// Runs one turn in which `during` changes files, then waits for its end.
/// The first turn is the one the chat started with.
async fn turn_doing(
    s: &Setup,
    fake: &FakeLauncher,
    chat: ChatId,
    first: bool,
    during: impl FnOnce(),
) {
    if first {
        s.wait_until("the agent", |_| (fake.launched() > 0).then_some(()))
            .await;
        s.wait_until("the message", |_| {
            (!fake.latest().catch_ups().is_empty()).then_some(())
        })
        .await;
    } else {
        let sent = fake.latest().catch_ups().len();
        s.service.send(chat, "Go on").await.unwrap();
        s.wait_until("the message", |_| {
            (fake.latest().catch_ups().len() > sent).then_some(())
        })
        .await;
    }
    during();
    fake.latest().end_turn();
    s.wait_until("the turn to end", |s| {
        (!s.chat(chat).status.is_active()).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_plants_or_changes_a_hook_in_the_tree_says_so() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    use_husky(&g.repo);
    let hook = g.repo.join(".husky/_/pre-commit");

    let chat = start(&s, &g, false).await;
    turn_doing(&s, &fake, chat, true, || {
        std::fs::write(&hook, "#!/bin/sh\necho planted\n").unwrap();
    })
    .await;
    let notices = hook_notices(&s, chat);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("pre-commit"), "{notices:?}");
    // Gitignored: Changes doesn't list it, so only the notice shows it.
    assert_eq!(sh(&g.repo, &["status", "--porcelain"]), "");

    // A changed mode counts as a change.
    turn_doing(&s, &fake, chat, false, || {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    })
    .await;
    assert_eq!(hook_notices(&s, chat).len(), 2);

    // A turn that leaves the hooks alone, or only removes one, says nothing.
    turn_doing(&s, &fake, chat, false, || {
        std::fs::write(g.repo.join("README.md"), "changed\n").unwrap();
    })
    .await;
    turn_doing(&s, &fake, chat, false, || {
        std::fs::remove_file(&hook).unwrap();
    })
    .await;
    assert_eq!(hook_notices(&s, chat).len(), 2);
}

/// The notice about the hook comes after the stop, and the turn goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_turn_that_changed_a_hook_is_continued() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    use_husky(&g.repo);
    let chat = start(&s, &g, false).await;
    s.wait_until("the message", |_| {
        (fake.launched() == 1 && !fake.latest().sent().is_empty()).then_some(())
    })
    .await;
    fake.latest()
        .emit(aitvaras_agents::AgentEvent::SessionStarted {
            session: "native-1".into(),
        });
    std::fs::write(g.repo.join(".husky/_/pre-commit"), "#!/bin/sh\n").unwrap();
    s.service
        .set_quiet_after(std::time::Duration::from_millis(200));
    fake.latest().emit(aitvaras_agents::AgentEvent::TextDelta {
        item: None,
        text: "a".into(),
    });
    s.wait_until("silence", |s| s.service.live(chat).stuck.map(|_| ()))
        .await;
    s.service.stop_and_continue(chat).await.unwrap();
    s.wait_until("the new agent's message", |_| {
        (fake.launched() == 2 && !fake.latest().sent().is_empty()).then_some(())
    })
    .await;
    assert_eq!(hook_notices(&s, chat).len(), 1);
    assert_eq!(fake.latest().sent()[0], aitvaras_chat::CONTINUE_TEXT);
    assert!(!s.chat(chat).automation_paused);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_planted_in_a_worktree_is_named_too() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    use_husky(&g.repo);
    sh(&g.repo, &["add", "-f", ".husky/_/.gitignore"]);
    sh(&g.repo, &["commit", "-q", "-m", "Husky"]);
    let chat = start(&s, &g, true).await;
    let mut planted = None;
    turn_doing(&s, &fake, chat, true, || {
        let worktree = PathBuf::from(worktree_of(&s, chat).path);
        std::fs::write(worktree.join(".husky/_/pre-push"), "#!/bin/sh\n").unwrap();
        planted = Some(worktree);
    })
    .await;
    let notices = hook_notices(&s, chat);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("pre-push"), "{notices:?}");
    let worktree = planted.unwrap();
    assert!(
        notices[0].contains(&*worktree.to_string_lossy()),
        "{notices:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn hooks_in_the_git_folder_are_never_watched() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    // No core.hooksPath: hooks live in `.git/hooks`, which the sandbox
    // keeps read-only. A `.husky` folder git doesn't use is plain files.
    let chat = start(&s, &g, false).await;
    turn_doing(&s, &fake, chat, true, || {
        std::fs::create_dir_all(g.repo.join(".husky/_")).unwrap();
        std::fs::write(g.repo.join(".husky/_/pre-commit"), "#!/bin/sh\n").unwrap();
    })
    .await;
    assert!(hook_notices(&s, chat).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_planted_by_an_autonomous_turn_is_named() {
    use aitvaras_agents::{AgentEvent, TurnOrigin, WakeReason};
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    use_husky(&g.repo);
    let chat = start(&s, &g, false).await;
    turn_doing(&s, &fake, chat, true, || {}).await;

    // A background task wakes the agent; it plants a hook.
    let agent = fake.latest();
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
    });
    s.wait_until("the autonomous turn", |s| {
        s.chat(chat).status.is_active().then_some(())
    })
    .await;
    std::fs::write(g.repo.join(".husky/_/pre-commit"), "#!/bin/sh\n").unwrap();
    agent.end_turn();
    s.wait_until("the turn to end", |s| {
        (!s.chat(chat).status.is_active()).then_some(())
    })
    .await;
    let notices = hook_notices(&s, chat);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("pre-commit"), "{notices:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_in_a_worktree_planting_a_hook_in_the_checkout_is_named() {
    // D31 lets a chat in a worktree write the project checkout too.
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    use_husky(&g.repo);
    sh(&g.repo, &["add", "-f", ".husky/_/.gitignore"]);
    sh(&g.repo, &["commit", "-q", "-m", "Husky"]);
    let chat = start(&s, &g, true).await;
    turn_doing(&s, &fake, chat, true, || {
        std::fs::write(g.repo.join(".husky/_/pre-commit"), "#!/bin/sh\n").unwrap();
    })
    .await;
    let notices = hook_notices(&s, chat);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0].contains(&format!(
            "{}: pre-commit",
            g.repo.join(".husky/_").display()
        )),
        "{notices:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_skip_and_watch_absolute_hooks_in_agent_writable_folders() {
    use std::os::unix::fs::PermissionsExt;

    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let sibling = g.root.join("sibling worktree");
    sh(
        &g.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "sibling",
            sibling.to_str().unwrap(),
        ],
    );
    let other_project = g.root.join("other project");
    std::fs::create_dir(&other_project).unwrap();
    let folder = other_project.to_str().unwrap().to_owned();
    let other_id = s
        .store
        .write(move |ctx| {
            let project = ctx.create_project("Other")?;
            chats::set_folder(ctx, project.id, Some(&folder))?;
            Ok(project.id)
        })
        .await
        .unwrap();

    let other_chat = s
        .service
        .start_chat(other_id, AgentKind::Claude, "Check the document")
        .await
        .unwrap();
    turn_doing(&s, &fake, other_chat, true, || {}).await;
    let chat = started(&s, &fake, &g, true).await;
    let worktree = worktree_of(&s, chat);
    let path = PathBuf::from(&worktree.path);
    for (i, (hooks, remove_folder)) in [
        (g.repo.join(".githooks"), false),
        (sibling.join(".githooks"), false),
        (other_project.join(".githooks"), false),
        (g.repo.join(".git/custom-hooks"), false),
        (other_project.join("after-folder-change"), true),
    ]
    .into_iter()
    .enumerate()
    {
        if remove_folder {
            s.service.set_folder(other_id, None).await.unwrap();
        }
        std::fs::create_dir(&hooks).unwrap();
        sh(
            &g.repo,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        turn_doing(&s, &fake, chat, false, || {
            for name in ["pre-commit", "pre-push"] {
                let hook = hooks.join(name);
                std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
                std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        })
        .await;

        std::fs::write(path.join("README.md"), i.to_string()).unwrap();
        let commit = s
            .service
            .commit(chat, "Change the readme", vec![])
            .await
            .unwrap_or_else(|error| panic!("Commit with hooks in {}: {error}", hooks.display()));
        let pushing = {
            let service = Arc::clone(&s.service);
            tokio::spawn(async move { service.push(chat).await })
        };
        approve_next(&s).await;
        pushing
            .await
            .unwrap()
            .unwrap_or_else(|error| panic!("Push with hooks in {}: {error}", hooks.display()));
        assert_eq!(sh(&g.remote, &["rev-parse", &worktree.branch]), commit);

        let notices = hook_notices(&s, chat);
        assert_eq!(notices.len(), i + 1, "{notices:?}");
        assert!(notices[i].contains(&format!("{}: pre-commit, pre-push", hooks.display())));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_autonomous_turn_watches_the_hooks_folder_git_uses_now() {
    use aitvaras_agents::{AgentEvent, TurnOrigin, WakeReason};
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    std::fs::create_dir(g.repo.join(".githooks")).unwrap();
    sh(&g.repo, &["config", "core.hooksPath", ".githooks"]);
    let chat = start(&s, &g, false).await;
    turn_doing(&s, &fake, chat, true, || {}).await;

    // Between turns the user moves the repository to Husky.
    use_husky(&g.repo);
    let agent = fake.latest();
    agent.emit(AgentEvent::TurnStarted {
        origin: TurnOrigin::Autonomous(WakeReason::Scheduled),
    });
    s.wait_until("the autonomous turn", |s| {
        s.chat(chat).status.is_active().then_some(())
    })
    .await;
    std::fs::write(g.repo.join(".husky/_/pre-push"), "#!/bin/sh\n").unwrap();
    agent.end_turn();
    s.wait_until("the turn to end", |s| {
        (!s.chat(chat).status.is_active()).then_some(())
    })
    .await;
    let notices = hook_notices(&s, chat);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("pre-push"), "{notices:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_planted_between_turns_is_named_at_the_next_turns_end() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    use_husky(&g.repo);
    let chat = start(&s, &g, false).await;
    turn_doing(&s, &fake, chat, true, || {}).await;
    // A background shell the agent left running writes after the turn.
    std::fs::write(g.repo.join(".husky/_/pre-push"), "#!/bin/sh\n").unwrap();
    turn_doing(&s, &fake, chat, false, || {}).await;
    let notices = hook_notices(&s, chat);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("pre-push"), "{notices:?}");
    // Named once: the next quiet turn says nothing.
    turn_doing(&s, &fake, chat, false, || {}).await;
    assert_eq!(hook_notices(&s, chat).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn presence_reports_a_detached_worktree_without_a_branch() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let chat = started(&s, &fake, &g, true).await;
    sh(
        Path::new(&worktree_of(&s, chat).path),
        &["switch", "--detach"],
    );
    s.service.send(chat, "Next").await.unwrap();
    let running = s.service.running_chats(g.project).await.unwrap();
    assert_eq!(running[0].branch, None);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn presence_resolves_the_launch_root_for_a_symlinked_folder() {
    use aitvaras_agents::{
        AgentEvent, ToolStatus,
        transcript::{Row, ToolState},
    };
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let alias = s.dir.path().join("link");
    let folder = s.dir.path().join("real");
    std::fs::create_dir(&folder).unwrap();
    std::os::unix::fs::symlink(&folder, &alias).unwrap();
    let project = ProjectId::GENERAL;
    s.store
        .write(move |ctx| chats::set_folder(ctx, project, alias.to_str()))
        .await
        .unwrap();
    let chat = s
        .service
        .start_chat(project, AgentKind::Claude, "Fix")
        .await
        .unwrap();
    s.wait_until("the agent", |_| (fake.launched() == 1).then_some(()))
        .await;
    let path = fake.cwds.lock().unwrap()[0].join("src/lib.rs");
    fake.latest().emit(AgentEvent::ToolStarted {
        call: "one".into(),
        name: "Edit".into(),
        input: serde_json::json!({"file_path":path}),
    });
    fake.latest().emit(AgentEvent::ToolFinished {
        call: "one".into(),
        status: ToolStatus::Succeeded,
        output: serde_json::Value::Null,
    });
    s.wait_until("edit", |s| {
        s.rows(chat)
            .iter()
            .any(|r| {
                matches!(
                    r,
                    Row::Tool {
                        state: ToolState::Succeeded,
                        ..
                    }
                )
            })
            .then_some(())
    })
    .await;
    assert_eq!(
        s.service.running_chats(project).await.unwrap()[0].files,
        ["src/lib.rs"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn overlap_survives_the_other_turn_but_skips_separate_worktrees() {
    use aitvaras_agents::{
        AgentEvent, ToolStatus,
        transcript::{Marker, Row, ToolState},
    };
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let edit = async |chat: ChatId, number: usize| {
        common::poll("launch", || fake.launched() == number).await;
        let agent = fake.latest();
        common::wait_sent(&agent, 1).await;
        for call in ["one", "two"] {
            agent.emit(AgentEvent::ToolStarted {
                call: call.into(),
                name: "Edit".into(),
                input: serde_json::json!({"file_path":"./src/lib.rs"}),
            });
            agent.emit(AgentEvent::ToolFinished {
                call: call.into(),
                status: ToolStatus::Succeeded,
                output: serde_json::Value::Null,
            });
        }
        s.wait_until("both edits", |s| {
            (s.rows(chat)
                .iter()
                .filter(|r| {
                    matches!(
                        r,
                        Row::Tool {
                            state: ToolState::Succeeded,
                            ..
                        }
                    )
                })
                .count()
                == 2)
                .then_some(())
        })
        .await;
        agent
    };
    let first = start(&s, &g, false).await;
    let a = edit(first, 1).await;
    let second = start(&s, &g, false).await;
    let b = edit(second, 2).await;
    let facts = b.catch_ups()[0].clone().unwrap();
    assert!(
        facts.contains("src/lib.rs") && facts.contains("main") && facts.contains("this device")
    );
    let markers = |id| {
        s.rows(id)
            .into_iter()
            .filter(|r| matches!(r, Row::Marker(Marker::Overlap(_))))
            .count()
    };
    assert_eq!(markers(second), 1);
    let separate = start(&s, &g, true).await;
    let c = edit(separate, 3).await;
    let hooks = fake.edit_hooks.lock().unwrap().clone();
    assert!(hooks[2].warning("src/lib.rs").await.is_none());
    assert!(hooks[1].warning("../src/lib.rs").await.is_none());
    assert!(hooks[0].warning("src/lib.rs").await.is_some());
    assert_eq!(markers(separate), 0);
    for agent in [&a, &b, &c] {
        agent.end_turn();
    }
    s.wait_until("all ended", |s| {
        [first, second, separate]
            .iter()
            .all(|id| !s.chat(*id).status.is_active())
            .then_some(())
    })
    .await;
    s.service
        .send(second, "/src/main.rs needs a fix")
        .await
        .unwrap();
    common::wait_sent(&b, 2).await;
    assert!(b.catch_ups()[1].as_deref().is_some_and(|text| {
        text.contains("Concurrent edits last turn") && text.contains("src/lib.rs")
    }));
    b.end_turn();
    s.wait_until("end", |s| {
        (!s.chat(second).status.is_active()).then_some(())
    })
    .await;
    s.service.send(second, "Continue").await.unwrap();
    common::wait_sent(&b, 3).await;
    assert!(b.catch_ups()[2].is_none());
    // Relaunch the first chat with a different policy while B is active again.
    b.emit(AgentEvent::ToolStarted {
        call: "three".into(),
        name: "Write".into(),
        input: serde_json::json!({"file_path":"again"}),
    });
    b.emit(AgentEvent::ToolFinished {
        call: "three".into(),
        status: ToolStatus::Succeeded,
        output: serde_json::Value::Null,
    });
    s.wait_until("new edit", |s| {
        s.rows(second)
            .iter()
            .any(|r| matches!(r,Row::Tool{call,state:ToolState::Succeeded,..} if call=="three"))
            .then_some(())
    })
    .await;
    s.service
        .set_mode(first, aitvaras_model::Mode::Ask)
        .await
        .unwrap();
    s.service.send(first, "Continue").await.unwrap();
    common::poll("relaunch", || fake.launched() == 4).await;
    common::wait_sent(&fake.latest(), 1).await;
    let current = fake.edit_hooks.lock().unwrap()[3].clone();
    assert!(current.warning("again").await.is_some());
    assert!(hooks[0].warning("again").await.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn overlap_uses_the_folder_each_chat_actually_launched_in() {
    use aitvaras_agents::{
        AgentEvent, ToolStatus,
        transcript::{Row, ToolState},
    };
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let project = ProjectId::GENERAL;
    let a = s
        .service
        .start_chat(project, AgentKind::Claude, "Edit")
        .await
        .unwrap();
    common::poll("launch", || fake.launched() == 1).await;
    let agent = fake.latest();
    common::wait_sent(&agent, 1).await;
    agent.emit(AgentEvent::ToolStarted {
        call: "one".into(),
        name: "Write".into(),
        input: serde_json::json!({"file_path":"file.txt"}),
    });
    agent.emit(AgentEvent::ToolFinished {
        call: "one".into(),
        status: ToolStatus::Succeeded,
        output: serde_json::Value::Null,
    });
    s.wait_until("edit", |s| {
        s.rows(a)
            .iter()
            .any(|r| {
                matches!(
                    r,
                    Row::Tool {
                        state: ToolState::Succeeded,
                        ..
                    }
                )
            })
            .then_some(())
    })
    .await;
    let next = s.dir.path().join("elsewhere");
    std::fs::create_dir(&next).unwrap();
    s.service
        .set_folder(project, Some(next.to_string_lossy().into()))
        .await
        .unwrap();
    s.service
        .start_chat(project, AgentKind::Claude, "Edit again")
        .await
        .unwrap();
    common::poll("second launch", || fake.launched() == 2).await;
    common::wait_sent(&fake.latest(), 1).await;
    let hook = fake.edit_hooks.lock().unwrap()[1].clone();
    assert!(hook.warning("file.txt").await.is_none());
}

/// Sets the project's setup command, as the user does.
async fn set_setup(s: &Setup, g: &Git, command: &str) {
    let (project, value) = (g.project, serde_json::json!(command));
    s.store
        .write(move |ctx| ctx.set_setting(id::PROJECT_SETUP, Some(project), value))
        .await
        .unwrap();
}

/// The chat's setup rows: state and output.
fn setup_rows(s: &Setup, chat: ChatId) -> Vec<(ToolState, String)> {
    s.rows(chat)
        .into_iter()
        .filter_map(|row| match row {
            Row::Tool {
                name,
                state,
                output,
                ..
            } if name == SETUP_TOOL => Some((state, output)),
            _ => None,
        })
        .collect()
}

fn setup_state(s: &Setup, chat: ChatId) -> Option<worktrees::SetupState> {
    s.store.read(|c| worktrees::setup(c, chat)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_setup_command_runs_once_before_the_agent() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    set_setup(&s, &g, "echo key-$((1200+34)); touch installed").await;
    let chat = started(&s, &fake, &g, true).await;

    let path = PathBuf::from(worktree_of(&s, chat).path);
    assert!(path.join("installed").exists());
    let rows = setup_rows(&s, chat);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, ToolState::Succeeded);
    assert!(rows[0].1.contains("key-1234"));
    let facts = fake.latest().catch_ups()[0].clone().unwrap();
    assert!(facts.contains("setup command has run here"), "{facts}");
    // What it printed is in the chat only: not in the activity log, and not
    // in what the agent's provider gets.
    assert!(!facts.contains("key-1234"));
    let log = s
        .store
        .read(|c| aitvaras_store::activity::search(c, "worktree", 50))
        .unwrap();
    let log = format!("{log:?}");
    assert!(log.contains("Set up a new worktree"), "{log}");
    assert!(!log.contains("key-1234"), "{log}");

    // A new agent in the same worktree doesn't run it again.
    s.service.release_caches(g.project).await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.wait_until("the next agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    assert_eq!(fake.setups.lock().unwrap().len(), 1);
}

/// Nothing a repository contains names or starts a command.
#[tokio::test(flavor = "multi_thread")]
async fn a_repository_cant_bring_its_own_setup_command() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let settings = r#"{"project.setup.command": "touch pwned", "setup": "touch pwned"}"#;
    for file in ["aitvaras.json", ".aitvaras/settings.json", "setup.sh"] {
        let file = g.repo.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, settings).unwrap();
    }
    sh(&g.repo, &["add", "."]);
    sh(&g.repo, &["commit", "-q", "-m", "Settings"]);
    let chat = started(&s, &fake, &g, true).await;
    assert!(fake.setups.lock().unwrap().is_empty());
    assert!(setup_rows(&s, chat).is_empty());
    assert_eq!(setup_state(&s, chat), None);

    // Nor does one the user sets later run in a worktree already in use.
    set_setup(&s, &g, "touch late").await;
    s.service.release_caches(g.project).await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.wait_until("the next agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    assert!(fake.setups.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_setup_is_shown_and_the_agent_starts() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    set_setup(&s, &g, "echo no such package >&2; exit 4").await;
    let chat = started(&s, &fake, &g, true).await;
    let rows = setup_rows(&s, chat);
    assert_eq!(rows[0].0, ToolState::Failed);
    assert!(rows[0].1.contains("no such package"));
    assert!(s.rows(chat).iter().any(|row| matches!(
        row,
        Row::Marker(Marker::Notice(text)) if text.contains("exit code 4")
    )));
    let facts = fake.latest().catch_ups()[0].clone().unwrap();
    assert!(facts.contains("ran here and failed"), "{facts}");
    assert_eq!(setup_state(&s, chat), Some(worktrees::SetupState::Failed));
}

/// A stop ends it at once, starts no agent, and the next message runs what
/// the project's setting says then.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_setup_runs_again_as_the_setting_is_then() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    set_setup(&s, &g, "echo started; sleep 60; touch old").await;
    let chat = start(&s, &g, true).await;
    s.wait_until("the setup to print", |s| {
        setup_rows(s, chat)
            .first()
            .is_some_and(|(_, output)| output.contains("started"))
            .then_some(())
    })
    .await;
    // Its caches are in use.
    assert!(s.service.release_caches(g.project).await.is_err());
    // A new mode doesn't wait for it.
    s.service.set_mode(chat, Mode::Ask).await.unwrap();
    s.service.stop(chat).await.unwrap();
    s.wait_until("the setup's end", |s| {
        (setup_rows(s, chat)[0].0 == ToolState::Failed).then_some(())
    })
    .await;
    assert_eq!(fake.launched(), 0);
    assert_eq!(setup_state(&s, chat), Some(worktrees::SetupState::Due));

    set_setup(&s, &g, "touch new").await;
    s.service.send(chat, "go on").await.unwrap();
    s.wait_until("the agent", |_| (fake.launched() == 1).then_some(()))
        .await;
    let path = PathBuf::from(worktree_of(&s, chat).path);
    assert!(path.join("new").exists() && !path.join("old").exists());
    assert_eq!(setup_state(&s, chat), Some(worktrees::SetupState::Done));
}

/// Attack: a setup command outlives the app, without its limit and proxy.
/// It ends with the app, starts no agent, and is due again.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_ends_a_setup_command() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    set_setup(&s, &g, "echo $$ > pid; echo started; sleep 25").await;
    let chat = start(&s, &g, true).await;
    s.wait_until("the setup to print", |s| {
        setup_rows(s, chat)
            .first()
            .is_some_and(|(_, output)| output.contains("started"))
            .then_some(())
    })
    .await;
    s.service.shutdown().await;
    let pid = std::fs::read_to_string(PathBuf::from(worktree_of(&s, chat).path).join("pid"));
    let alive = std::process::Command::new("/bin/kill")
        .args(["-0", pid.unwrap().trim()])
        .output()
        .unwrap();
    assert!(!alive.status.success());
    assert_eq!(fake.launched(), 0);
    assert_eq!(setup_state(&s, chat), Some(worktrees::SetupState::Due));
}

/// The same for one that would start while the app quits: in a chat whose
/// worktree was still being made.
#[tokio::test(flavor = "multi_thread")]
async fn no_setup_command_starts_once_the_app_quits() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    set_setup(&s, &g, "sleep 5").await;
    s.service.shutdown().await;
    let chat = start(&s, &g, true).await;
    let setup = s.wait_until("a setup", |s| {
        (!setup_rows(s, chat).is_empty()).then_some(())
    });
    let began = tokio::time::timeout(std::time::Duration::from_secs(1), setup).await;
    assert!(began.is_err());
    assert!(fake.setups.lock().unwrap().is_empty());
    assert_eq!(fake.launched(), 0);
    assert_eq!(setup_state(&s, chat), Some(worktrees::SetupState::Due));
}

/// A message that comes while the caches are being cleared waits for a new
/// agent; it never goes to one that is about to end.
#[tokio::test(flavor = "multi_thread")]
async fn no_turn_starts_while_the_caches_are_released() {
    use std::sync::atomic::Ordering;
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    let mut chats = Vec::new();
    for _ in 0..2 {
        let chat = started(&s, &fake, &g, false).await;
        fake.latest().shutdown_ms.store(500, Ordering::SeqCst);
        chats.push((chat, fake.latest()));
    }
    let (service, project) = (s.service.clone(), g.project);
    let release = tokio::spawn(async move { service.release_caches(project).await });
    let ending = |(_, agent): &&(ChatId, Arc<FakeAgent>)| agent.shut_down.load(Ordering::SeqCst);
    while !chats.iter().any(|chat| ending(&chat)) {
        assert!(!release.is_finished());
        tokio::task::yield_now().await;
    }
    let (chat, agent) = chats.iter().find(|chat| !ending(chat)).expect("the other");
    s.service.send(*chat, "go on").await.unwrap();
    release.await.unwrap().unwrap();
    s.wait_until("a new agent", |_| (fake.launched() == 3).then_some(()))
        .await;
    assert_eq!(agent.sent.lock().unwrap().len(), 1);
}

/// A recreated worktree is as empty as a new one.
#[tokio::test(flavor = "multi_thread")]
async fn a_recreated_worktree_is_set_up_again() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let g = git_project(&s).await;
    set_setup(&s, &g, "touch installed").await;
    let chat = started(&s, &fake, &g, true).await;
    std::fs::remove_dir_all(worktree_of(&s, chat).path).unwrap();
    s.service.reconcile_worktrees().await.unwrap();
    s.service.recreate_worktree(chat).await.unwrap();
    s.service.send(chat, "go on").await.unwrap();
    s.wait_until("the next agent", |_| (fake.launched() == 2).then_some(()))
        .await;
    assert_eq!(fake.setups.lock().unwrap().len(), 2);
    // A chat in the project's own checkout has nothing to set up.
    started(&s, &fake, &g, false).await;
    assert_eq!(fake.setups.lock().unwrap().len(), 2);
}
