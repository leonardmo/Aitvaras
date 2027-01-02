//! The Changes view of a chat on a server, used from a Mac: real git there,
//! over the in-memory mesh, and the attacks on that path.
#![allow(clippy::unwrap_used)]

mod approving;
mod common;
mod elsewhere;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::worktrees::{self, WorktreeRecord};
use aitvaras_store::{activity, approvals, chats};
use aitvaras_viewmodels::{CoreError, DeviceRole, ProjectStorage};
use elsewhere::{Devices, devices, peer, raw, send_again};
use serde_json::{Value, json};
use uuid::Uuid;

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct Site {
    d: Devices,
    chat: String,
    repo: PathBuf,
    /// The bare repository `origin` is.
    origin: PathBuf,
}

/// A chat on the server in a git project, on the branch `feature`, with one
/// changed file.
async fn site() -> Site {
    let d = devices(&[]).await;
    let root = d.server.dir.path().canonicalize().unwrap();
    let (repo, origin) = (root.join("repo"), root.join("origin.git"));
    std::fs::create_dir(&repo).unwrap();
    sh(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    sh(&repo, &["init", "-q", "-b", "main"]);
    sh(&repo, &["config", "user.name", "Alex"]);
    sh(&repo, &["config", "user.email", "alex@example.org"]);
    sh(&repo, &["config", "commit.gpgSign", "false"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-q", "-m", "First"]);
    sh(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    sh(&repo, &["push", "-q", "origin", "main"]);
    sh(&repo, &["remote", "set-head", "origin", "main"]);
    sh(&repo, &["switch", "-q", "-c", "feature"]);
    std::fs::write(repo.join("README.md"), "hello there\n").unwrap();
    std::fs::write(root.join("secret.txt"), "a secret\n").unwrap();

    let core = &d.server.core;
    let project = core.create_project("Garden").await.unwrap().id;
    core.set_project_storage(&project, ProjectStorage::Git)
        .await
        .unwrap();
    core.set_project_folder(&project, Some(repo.to_string_lossy().into()))
        .await
        .unwrap();
    let chat = ChatId(Uuid::new_v4());
    let project: ProjectId = project.parse().unwrap();
    core.store()
        .write(move |ctx| {
            let new = chats::NewChat::by_user(chat, project, "claude", "Plant");
            chats::create(ctx, &new)?;
            Ok(())
        })
        .await
        .unwrap();
    Site {
        d,
        chat: chat.to_string(),
        repo,
        origin,
    }
}

impl Site {
    /// Gives the chat a worktree of its own.
    async fn worktree(&self) -> PathBuf {
        let tree = self.repo.with_file_name("tree");
        let branch = "aitvaras/chat-1";
        sh(
            &self.repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                tree.to_str().unwrap(),
            ],
        );
        let record = WorktreeRecord {
            chat: self.chat.parse().unwrap(),
            repo: self.repo.to_string_lossy().into(),
            path: tree.to_string_lossy().into(),
            branch: branch.into(),
            base_branch: Some("feature".into()),
            base: sh(&self.repo, &["rev-parse", "HEAD"]),
            created_ms: 0,
            gone: false,
        };
        let store = self.d.server.core.store();
        store
            .write(move |ctx| worktrees::insert(ctx, &record))
            .await
            .unwrap();
        tree
    }

    async fn card(&self) -> String {
        for _ in 0..2_000 {
            let store = self.d.server.core.store();
            if let Some(card) = store.read(approvals::pending).unwrap().first() {
                return card.id.to_string();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no card came");
    }

    fn cards(&self) -> usize {
        let store = self.d.server.core.store();
        store.read(approvals::pending).unwrap().len()
    }

    /// What ran with git on the server, with who asked for it.
    fn log(&self) -> Vec<(String, String)> {
        let store = self.d.server.core.store();
        let entries = store.read(|conn| activity::range(conn, 1, 1_000)).unwrap();
        entries
            .into_iter()
            .filter(|entry| entry.tool.starts_with("git."))
            .map(|entry| (entry.tool, entry.provenance.input.unwrap_or_default()))
            .collect()
    }

    fn head(&self) -> String {
        sh(&self.repo, &["log", "-1", "--format=%s"])
    }

    fn pushed(&self) -> bool {
        !sh(&self.origin, &["branch", "--list", "feature"]).is_empty()
    }

    fn start(&self, id: Uuid, act: &Value) -> Value {
        action(json!({ "type": "start", "id": id, "chat": self.chat, "act": act }))
    }

    /// Everything here, as a device that skips its own core would send it.
    fn requests(&self) -> Vec<Value> {
        let chat = &self.chat;
        let pull = json!({ "title": "a", "description": "", "base": "main", "head": "feature", "draft": true });
        let acts = [
            json!({ "type": "commit", "message": "Sneak in", "paths": [] }),
            json!({ "type": "discard", "paths": ["README.md"] }),
            json!({ "type": "push" }),
            json!({ "type": "openPullRequest", "request": pull }),
            json!({ "type": "acceptGitState" }),
            json!({ "type": "recreateWorktree" }),
        ];
        [
            action(json!({ "type": "show", "chat": chat })),
            action(json!({ "type": "diff", "chat": chat, "path": "README.md" })),
            action(json!({ "type": "pullRequest", "chat": chat })),
        ]
        .into_iter()
        .chain(acts.iter().map(|act| self.start(Uuid::new_v4(), act)))
        .collect()
    }

    fn nothing_happened(&self) {
        assert_eq!(self.head(), "First");
        assert_eq!(sh(&self.repo, &["status", "--porcelain"]), "M README.md");
        assert!(!self.pushed());
        assert_eq!((self.cards(), self.log()), (0, vec![]));
    }
}

/// Polls all of them together.
async fn join<F: Future>(all: Vec<F>) -> Vec<F::Output> {
    let mut all: Vec<_> = all.into_iter().map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        for (future, done) in all.iter_mut().filter(|(_, done)| done.is_none()) {
            if let std::task::Poll::Ready(answer) = future.as_mut().poll(cx) {
                *done = Some(answer);
            }
        }
        match all.iter().all(|(_, done)| done.is_some()) {
            true => std::task::Poll::Ready(()),
            false => std::task::Poll::Pending,
        }
    })
    .await;
    all.into_iter().filter_map(|(_, done)| done).collect()
}

fn action(action: Value) -> Value {
    json!({ "type": "action", "action": { "type": "changes", "action": action } })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_are_read_committed_and_pushed_from_the_mac() {
    let s = site().await;
    let remote = s.d.remote();
    let view = remote.chat_changes(&s.chat).await.unwrap();
    assert_eq!(view, s.d.server.core.chat_changes(&s.chat).await.unwrap());
    assert_eq!(view.branch.as_deref(), Some("feature"));
    assert_eq!((view.files.len(), view.more_files), (1, 0));
    let diff = remote.chat_diff(&s.chat, "README.md").await.unwrap();
    assert!(diff.contains("+hello there"), "{diff}");

    let commit = remote
        .commit_changes(&s.chat, "Greet", vec![])
        .await
        .unwrap();
    assert!(commit.starts_with(&sh(&s.repo, &["rev-parse", "HEAD"])[..7]));
    assert_eq!(s.head(), "Greet");

    // A push waits for its card, however long the user takes: longer than
    // the device holds one request open.
    let pushing = tokio::spawn({
        let (remote, chat) = (s.d.remote(), s.chat.clone());
        async move { remote.push_chat_branch(&chat).await }
    });
    let card = s.card().await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(!pushing.is_finished() && !s.pushed());
    remote.approve(&card, false).await.unwrap();
    pushing.await.unwrap().unwrap();
    assert!(s.pushed());

    std::fs::write(s.repo.join("README.md"), "oops\n").unwrap();
    std::fs::write(s.repo.join("later.txt"), "stays\n").unwrap();
    let discarding = tokio::spawn({
        let (remote, chat) = (s.d.remote(), s.chat.clone());
        async move {
            remote
                .discard_changes(&chat, vec!["README.md".into()])
                .await
        }
    });
    remote.approve(&s.card().await, false).await.unwrap();
    discarding.await.unwrap().unwrap();
    let left = sh(&s.repo, &["status", "--porcelain"]);
    assert_eq!(left, "?? later.txt", "only what was shown is discarded");

    let from = format!("request from device {}", &s.d.mac.id.to_hex()[..12]);
    let log = s.log();
    let tools: Vec<_> = log.iter().map(|(tool, _)| tool.as_str()).collect();
    assert_eq!(tools, ["git.commit", "git.push", "git.discard"]);
    assert!(log.iter().all(|(_, by)| *by == from), "{log:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_denied_push_goes_nowhere_and_says_so() {
    let s = site().await;
    let pushing = tokio::spawn({
        let (remote, chat) = (s.d.remote(), s.chat.clone());
        async move { remote.push_chat_branch(&chat).await }
    });
    let card = s.card().await;
    s.d.remote().deny(&card, None).await.unwrap();
    assert!(matches!(
        pushing.await.unwrap(),
        Err(CoreError::Invalid { .. })
    ));
    assert!(!s.pushed());
}

/// The connection breaks while the card waits: the push is done once, and
/// the app still hears of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_survives_a_lost_connection_and_happens_once() {
    let s = site().await;
    let pushing = tokio::spawn({
        let (remote, chat) = (s.d.remote(), s.chat.clone());
        async move { remote.push_chat_branch(&chat).await }
    });
    let card = s.card().await;
    s.d.net.set_online(s.d.server.id, false);
    s.d.server.core.approve(&card, false).await.unwrap();
    for _ in 0..2_000 {
        if s.pushed() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    s.d.net.set_online(s.d.server.id, true);
    pushing.await.unwrap().unwrap();
    // The request that started it, sent again: its result, no second push.
    let start = s.d.server.wire.with(r#""type":"start""#);
    assert_eq!(start.len(), 1);
    let again = loop {
        // A call from while the server was away may still count it as away.
        if let Some(answer) = send_again(&s.d.mac, &s.d.server, start[0].clone()).await {
            break answer;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(again["reply"]["said"].is_string(), "{again}");
    assert_eq!((s.cards(), s.log().len()), (0, 1));
}

/// The start itself is lost, and the app can't know whether it arrived: the
/// same one goes out again, and there is one card and one push.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_whose_start_got_no_answer_happens_once() {
    let s = site().await;
    s.d.remote().chat_changes(&s.chat).await.unwrap();
    *s.d.server.wire.drops.lock().unwrap() = Some(r#""type":"start""#);
    let pushing = tokio::spawn({
        let (remote, chat) = (s.d.remote(), s.chat.clone());
        async move { remote.push_chat_branch(&chat).await }
    });
    let start = loop {
        if let Some(start) = s.d.server.wire.with(r#""type":"start""#).pop() {
            break start;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    // It did arrive.
    while send_again(&s.d.mac, &s.d.server, start.clone())
        .await
        .is_none()
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!pushing.is_finished());
    s.d.net.bring_back(s.d.server.id);
    let card = s.card().await;
    s.d.server.core.approve(&card, false).await.unwrap();
    pushing.await.unwrap().unwrap();
    assert!(s.pushed());
    assert_eq!((s.cards(), s.log().len()), (0, 1));
}

/// Another device that may use this one can't fetch a result with the ID.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_result_is_only_for_the_device_that_asked() {
    let s = site().await;
    let other = peer(&s.d.net, 3, DeviceRole::Screen).await;
    let link = s.d.server.mesh.open_pairing().encode();
    other.core.pair(&link).await.unwrap();
    approving::let_in(&s.d.mac.core, &other.core).await;
    approving::may_use_each_other(&[&s.d.server.core, &other.core]).await;
    let id = Uuid::new_v4();
    let commit = json!({ "type": "commit", "message": "Greet", "paths": [] });
    let answer = raw(&s.d.mac, &s.d.server, s.start(id, &commit)).await;
    assert!(answer.unwrap()["reply"]["said"].is_string());
    let ask = action(json!({ "type": "result", "id": id }));
    let mine = raw(&s.d.mac, &s.d.server, ask.clone()).await.unwrap();
    assert!(mine["reply"]["said"].is_string(), "{mine}");
    let theirs = raw(&other, &s.d.server, ask).await.unwrap();
    assert_eq!(theirs["error"]["kind"], "invalid", "{theirs}");
}

/// Both pass the policy on the server and are in its log, for this chat and
/// with who asked, whether another device or the user there did it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worktrees_state_is_accepted_and_recreated_from_the_mac() {
    let s = site().await;
    let tree = s.worktree().await;
    sh(&tree, &["switch", "-q", "-c", "by-hand"]);
    let remote = s.d.remote();
    let view = remote.chat_changes(&s.chat).await.unwrap();
    assert!(view.disagreement.is_some_and(|d| d.contains("by-hand")));
    remote.accept_git_state(&s.chat).await.unwrap();
    let view = remote.chat_changes(&s.chat).await.unwrap();
    assert_eq!(view.disagreement, None);

    std::fs::remove_dir_all(&tree).unwrap();
    remote.recreate_worktree(&s.chat).await.unwrap();
    assert!(tree.join("README.md").exists());
    s.d.server.core.recreate_worktree(&s.chat).await.unwrap();

    let from = format!("request from device {}", &s.d.mac.id.to_hex()[..12]);
    let log = s.log();
    let log: Vec<_> = log
        .iter()
        .map(|(t, by)| (t.as_str(), by.as_str()))
        .collect();
    let recreated = "git.recreate_worktree";
    assert_eq!(
        log,
        [
            ("git.accept_state", from.as_str()),
            (recreated, from.as_str()),
            (recreated, "")
        ]
    );
    let store = s.d.server.core.store();
    let entries = store.read(|conn| activity::range(conn, 1, 1_000)).unwrap();
    let git = entries.iter().filter(|e| e.tool.starts_with("git."));
    for entry in git {
        let chat = entry.provenance.chat.map(|chat| chat.to_string());
        assert_eq!(chat.as_ref(), Some(&s.chat));
    }
}

/// The card says which folder. When the chat's worktree goes while it waits,
/// the files of the same names in the project's folder stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_discard_never_moves_to_another_folder() {
    let s = site().await;
    let tree = s.worktree().await;
    std::fs::write(tree.join("README.md"), "in the worktree\n").unwrap();
    let discarding = tokio::spawn({
        let (remote, chat) = (s.d.remote(), s.chat.clone());
        async move {
            let paths = vec!["README.md".into()];
            remote.discard_changes(&chat, paths).await
        }
    });
    let card = s.card().await;
    let chat: ChatId = s.chat.parse().unwrap();
    let store = s.d.server.core.store();
    store
        .write(move |ctx| worktrees::remove(ctx, chat).map(drop))
        .await
        .unwrap();
    s.d.remote().approve(&card, false).await.unwrap();
    assert!(discarding.await.unwrap().is_err());
    let kept = std::fs::read_to_string(s.repo.join("README.md")).unwrap();
    assert_eq!(kept, "hello there\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_without_the_permission_sees_and_does_nothing() {
    let s = site().await;
    let stranger = peer(&s.d.net, 3, DeviceRole::Screen).await;
    for request in s.requests() {
        assert_eq!(raw(&stranger, &s.d.server, request).await, None);
    }
    s.d.allow(&s.d.mac, false).await;
    for request in s.requests() {
        let answer = raw(&s.d.mac, &s.d.server, request.clone()).await.unwrap();
        assert_eq!(answer["error"]["kind"], "notAllowed", "{request}: {answer}");
        assert!(!answer.to_string().contains("hello"));
    }
    s.nothing_happened();
}

/// The server may use the Mac too, but has no user who looks or clicks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_without_a_screen_sees_and_does_nothing() {
    let s = site().await;
    for request in s.requests() {
        let answer = raw(&s.d.server, &s.d.mac, request.clone()).await.unwrap();
        assert_eq!(answer["error"]["kind"], "notAllowed", "{request}: {answer}");
    }
    let store = s.d.mac.core.store();
    assert!(store.read(approvals::pending).unwrap().is_empty());
}

/// The permission is taken back while a push waits: nothing more is told,
/// and what was sent before does nothing when it's sent again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_device_hears_nothing_more() {
    for unpair in [false, true] {
        let s = site().await;
        let pushing = tokio::spawn({
            let (remote, chat) = (s.d.remote(), s.chat.clone());
            async move { remote.push_chat_branch(&chat).await }
        });
        let card = s.card().await;
        if unpair {
            s.d.server.core.unpair(&s.d.mac.id.to_hex()).await.unwrap();
        } else {
            s.d.allow(&s.d.mac, false).await;
        }
        assert!(s.d.remote().approve(&card, false).await.is_err());
        let start = s.d.server.wire.with(r#""type":"start""#).remove(0);
        let again = send_again(&s.d.mac, &s.d.server, start).await;
        assert!(again.is_none_or(|answer| answer["type"] == "failed"));
        assert_eq!(s.cards(), 1);
        pushing.abort();
        assert!(!s.pushed());
    }
}

/// Only files git lists as changed have a diff, so none outside the folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paths_outside_the_changes_are_refused() {
    let s = site().await;
    let absolute = s.repo.join("../secret.txt").to_string_lossy().into_owned();
    for path in ["../secret.txt", absolute.as_str(), ".git/config", ":/", "*"] {
        let diff = s.d.remote().chat_diff(&s.chat, path).await;
        assert!(diff.is_err(), "{path}: {diff:?}");
    }
    let sneaky =
        s.d.remote()
            .commit_changes(&s.chat, "x", vec!["../secret.txt".into()])
            .await;
    assert!(sneaky.is_err());
    assert_eq!(s.head(), "First");
}

/// An ID from before a restart gets nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_action_has_no_result() {
    let s = site().await;
    let ask = action(json!({ "type": "result", "id": Uuid::new_v4() }));
    let answer = raw(&s.d.mac, &s.d.server, ask).await.unwrap();
    assert_eq!(answer["type"], "failed", "{answer}");
}

/// Cards can't be piled up without end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_few_actions_wait_at_once() {
    let s = site().await;
    let push = json!({ "type": "push" });
    let all = (0..12).map(|_| s.start(Uuid::new_v4(), &push));
    let mut refused = 0;
    // Each waits for its "not yet", so they go at the same time.
    let d = &s.d;
    let answers: Vec<_> = all.map(|request| raw(&d.mac, &d.server, request)).collect();
    for answer in join(answers).await {
        refused += usize::from(answer.unwrap()["type"] == "failed");
    }
    assert_eq!((refused, s.cards()), (4, 8));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_or_offline_server_says_why() {
    let s = site().await;
    let remote = s.d.remote();
    *s.d.server.wire.unknown.lock().unwrap() = vec![r#""type":"changes""#];
    for (offline, why) in [(false, "needs an update for this."), (true, "is offline.")] {
        if offline {
            s.d.server.wire.unknown.lock().unwrap().clear();
            s.d.net.set_online(s.d.server.id, false);
        }
        for answer in [
            remote.chat_changes(&s.chat).await.map(drop),
            remote.commit_changes(&s.chat, "x", vec![]).await.map(drop),
            remote.push_chat_branch(&s.chat).await.map(drop),
        ] {
            let Err(CoreError::Unreachable { message }) = answer else {
                panic!("{answer:?}");
            };
            assert!(message.ends_with(why), "{message}");
        }
    }
    s.d.net.set_online(s.d.server.id, true);
    s.nothing_happened();
}
