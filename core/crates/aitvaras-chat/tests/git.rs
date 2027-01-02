//! The git layer against real repositories (chat.md, "Git, worktrees,
//! forge").

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use aitvaras_chat::git::{FileChange, Forge, ForgeKind, Git, GitError, HookPolicy, PullRequest};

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

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    remote: PathBuf,
}

/// A repository on `main` with one commit and a bare `origin`.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let repo = root.join("repo");
    let remote = root.join("remote.git");
    std::fs::create_dir(&repo).unwrap();
    sh(&root, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    sh(&repo, &["init", "-q", "-b", "main"]);
    sh(&repo, &["config", "user.name", "Alex"]);
    sh(&repo, &["config", "user.email", "alex@example.org"]);
    sh(&repo, &["config", "commit.gpgSign", "false"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    std::fs::write(
        repo.join(".gitignore"),
        ".env\n*.local\nsecret-link\nbuild/\n",
    )
    .unwrap();
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-q", "-m", "First"]);
    sh(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    sh(&repo, &["push", "-q", "origin", "main"]);
    Fixture {
        _dir: dir,
        root,
        repo,
        remote,
    }
}

#[tokio::test]
async fn two_chats_start_worktrees_at_once() {
    let f = fixture();
    let git = Git::new();
    let base = sh(&f.repo, &["rev-parse", "HEAD"]);
    let start = |n: u32| {
        let git = Arc::clone(&git);
        let repo = f.repo.clone();
        let path = f.root.join(format!("wt/chat-{n}"));
        let base = base.clone();
        tokio::spawn(async move {
            let locked = git.open_main(&repo).await?;
            locked
                .add_worktree(&path, &format!("aitvaras/chat-{n}"), &base)
                .await
        })
    };
    let handles: Vec<_> = (0..6).map(start).collect();
    for handle in handles {
        handle.await.unwrap().unwrap();
    }
    let locked = git.open_main(&f.repo).await.unwrap();
    let listed = locked.worktrees().await.unwrap();
    assert_eq!(listed.len(), 7, "{listed:?}");
    assert_eq!(listed[0].path, f.repo);
    for n in 0..6 {
        assert!(
            listed
                .iter()
                .any(|w| w.branch.as_deref() == Some(&*format!("aitvaras/chat-{n}"))),
        );
    }
}

#[tokio::test]
async fn parallel_git_commands_on_one_repository_never_race() {
    let f = fixture();
    let git = Git::new();
    let base = sh(&f.repo, &["rev-parse", "HEAD"]);
    {
        let locked = git.open_main(&f.repo).await.unwrap();
        for n in 0..3 {
            locked
                .add_worktree(
                    &f.root.join(format!("wt/{n}")),
                    &format!("aitvaras/chat-{n}"),
                    &base,
                )
                .await
                .unwrap();
        }
    }
    // Commits in three worktrees and the main checkout at once: they share
    // the object store and refs, so without the lock some would fail on a
    // `.lock` file.
    let mut handles = Vec::new();
    for round in 0..5 {
        for n in 0..4 {
            let git = Arc::clone(&git);
            let dir = if n == 3 {
                f.repo.clone()
            } else {
                f.root.join(format!("wt/{n}"))
            };
            handles.push(tokio::spawn(async move {
                let locked = git.open(&dir).await.unwrap();
                std::fs::write(dir.join(format!("f{round}.txt")), format!("{n}{round}")).unwrap();
                locked
                    .commit(&dir, &format!("Round {round}"), &[], Some(&[]))
                    .await
                    .unwrap();
            }));
        }
    }
    for handle in handles {
        handle.await.unwrap();
    }
    let count = sh(&f.repo, &["rev-list", "--count", "aitvaras/chat-1"]);
    assert_eq!(count, "6");
    assert_eq!(sh(&f.repo, &["rev-list", "--count", "main"]), "6");
}

#[tokio::test]
async fn a_worktree_and_its_checkout_share_one_lock() {
    let f = fixture();
    let git = Git::new();
    let base = sh(&f.repo, &["rev-parse", "HEAD"]);
    let wt = f.root.join("wt/a");
    let held = git.open_main(&f.repo).await.unwrap();
    held.add_worktree(&wt, "aitvaras/chat-a", &base)
        .await
        .unwrap();
    let other = {
        let git = Arc::clone(&git);
        let wt = wt.clone();
        tokio::spawn(async move { git.open(&wt).await.map(|_| ()) })
    };
    tokio::task::yield_now().await;
    assert!(
        !other.is_finished(),
        "the worktree got the lock while the checkout held it"
    );
    drop(held);
    other.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_worktree_deleted_by_hand_shows_as_gone_and_comes_back_from_its_branch() {
    let f = fixture();
    let git = Git::new();
    let base = sh(&f.repo, &["rev-parse", "HEAD"]);
    let wt = f.root.join("wt/gone");
    let locked = git.open_main(&f.repo).await.unwrap();
    locked
        .add_worktree(&wt, "aitvaras/chat-g", &base)
        .await
        .unwrap();
    std::fs::write(wt.join("work.txt"), "kept\n").unwrap();
    locked.commit(&wt, "Work", &[], Some(&[])).await.unwrap();
    std::fs::remove_dir_all(&wt).unwrap();

    let listed = locked.worktrees().await.unwrap();
    let entry = listed.iter().find(|w| w.path == wt).unwrap();
    assert!(entry.prunable);

    locked
        .add_worktree_for(&wt, "aitvaras/chat-g")
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(wt.join("work.txt")).unwrap(),
        "kept\n"
    );
    // A second "start" with the same branch name is refused, not reused.
    assert!(matches!(
        locked
            .add_worktree(&f.root.join("wt/again"), "aitvaras/chat-g", &base)
            .await,
        Err(GitError::Refused(_))
    ));
}

#[tokio::test]
async fn worktreeinclude_copies_only_ignored_regular_files() {
    let f = fixture();
    let git = Git::new();
    std::fs::write(
        f.repo.join(".worktreeinclude"),
        ".env\nconfig.local\nmissing.local\nsecret-link\nREADME.md\nbuild/\n",
    )
    .unwrap();
    std::fs::write(f.repo.join(".env"), "KEY=1\n").unwrap();
    std::fs::write(f.repo.join("config.local"), "x\n").unwrap();
    std::fs::write(f.repo.join("other.local"), "not listed\n").unwrap();
    std::fs::create_dir(f.repo.join("build")).unwrap();
    std::fs::write(f.repo.join("build/out.bin"), "b").unwrap();
    // A link to a file the sandbox keeps from the agent.
    let outside = f.root.join("private-key");
    std::fs::write(&outside, "secret\n").unwrap();
    std::os::unix::fs::symlink(&outside, f.repo.join("secret-link")).unwrap();

    let base = sh(&f.repo, &["rev-parse", "HEAD"]);
    let wt = f.root.join("wt/inc");
    let locked = git.open_main(&f.repo).await.unwrap();
    locked
        .add_worktree(&wt, "aitvaras/chat-i", &base)
        .await
        .unwrap();
    let included = locked.copy_included(&wt).await.unwrap();

    let mut copied = included.copied.clone();
    copied.sort();
    assert_eq!(copied, [".env", "build/out.bin", "config.local"]);
    assert_eq!(included.skipped, ["secret-link"]);
    assert_eq!(std::fs::read_to_string(wt.join(".env")).unwrap(), "KEY=1\n");
    assert!(std::fs::symlink_metadata(wt.join("secret-link")).is_err());
    assert!(!wt.join("other.local").exists());
    assert!(!wt.join("missing.local").exists());
    // The worktree's copies are ignored, not changes.
    assert!(locked.status(&wt).await.unwrap().is_clean());
}

#[tokio::test]
async fn without_worktreeinclude_nothing_is_copied() {
    let f = fixture();
    let git = Git::new();
    std::fs::write(f.repo.join(".env"), "KEY=1\n").unwrap();
    let base = sh(&f.repo, &["rev-parse", "HEAD"]);
    let wt = f.root.join("wt/none");
    let locked = git.open_main(&f.repo).await.unwrap();
    locked
        .add_worktree(&wt, "aitvaras/chat-n", &base)
        .await
        .unwrap();
    assert_eq!(locked.copy_included(&wt).await.unwrap(), Default::default());
    assert!(!wt.join(".env").exists());
}

#[tokio::test]
async fn changes_commit_and_discard() {
    let f = fixture();
    let git = Git::new();
    let locked = git.open_main(&f.repo).await.unwrap();
    std::fs::write(f.repo.join("README.md"), "changed\n").unwrap();
    std::fs::write(f.repo.join("new file.txt"), "new\n").unwrap();
    std::fs::write(f.repo.join("scratch.txt"), "throw away\n").unwrap();
    let status = locked.status(&f.repo).await.unwrap();
    assert_eq!(status.files.len(), 3);
    let diff = locked.diff(&f.repo, "README.md").await.unwrap();
    assert!(
        diff.contains("-hello") && diff.contains("+changed"),
        "{diff}"
    );
    let diff = locked.diff(&f.repo, "new file.txt").await.unwrap();
    assert!(diff.contains("+new"), "{diff}");
    assert!(locked.diff(&f.repo, "../etc/passwd").await.is_err());

    locked
        .discard(&f.repo, &["scratch.txt".to_owned()])
        .await
        .unwrap();
    assert!(!f.repo.join("scratch.txt").exists());

    let (head, _) = locked
        .commit(
            &f.repo,
            "Update the readme\n\nWhy it changed.",
            &[],
            Some(&[]),
        )
        .await
        .unwrap();
    assert_eq!(head, sh(&f.repo, &["rev-parse", "HEAD"]));
    let message = sh(&f.repo, &["log", "-1", "--format=%B"]);
    assert_eq!(message, "Update the readme\n\nWhy it changed.");
    assert_eq!(
        sh(&f.repo, &["log", "-1", "--format=%an <%ae>"]),
        "Alex <alex@example.org>"
    );
    assert!(locked.status(&f.repo).await.unwrap().is_clean());
    assert!(matches!(
        locked.commit(&f.repo, "Again", &[], Some(&[])).await,
        Err(GitError::Refused(_))
    ));
    assert!(matches!(
        locked.commit(&f.repo, "   ", &[], Some(&[])).await,
        Err(GitError::Refused(_))
    ));

    // Discard everything: tracked edits go back, new files go, ignored stay.
    std::fs::write(f.repo.join("README.md"), "again\n").unwrap();
    std::fs::write(f.repo.join("x.txt"), "x\n").unwrap();
    std::fs::write(f.repo.join(".env"), "kept\n").unwrap();
    locked.discard(&f.repo, &[]).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("README.md")).unwrap(),
        "changed\n"
    );
    assert!(!f.repo.join("x.txt").exists());
    assert!(f.repo.join(".env").exists());
}

#[tokio::test]
async fn commit_runs_the_users_hooks() {
    let f = fixture();
    let git = Git::new();
    let hook = f.repo.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho 'no commits today' >&2\nexit 1\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(f.repo.join("README.md"), "changed\n").unwrap();
    let locked = git.open_main(&f.repo).await.unwrap();
    let error = locked
        .commit(&f.repo, "Blocked", &[], Some(&[]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no commits today"), "{error}");
    // A containing project may have its own agent without this nested
    // repository's hooks on its sandbox's protected paths.
    let (_, policy) = locked
        .commit(
            &f.repo,
            "Containing project",
            &[],
            Some(std::slice::from_ref(&f.root)),
        )
        .await
        .unwrap();
    assert!(matches!(policy, HookPolicy::Skip(_)));
    // Other commands run without hooks.
    assert!(locked.status(&f.repo).await.is_ok());
}

/// Attack: a repository's hook, or a filter in its settings, acts as Aitvaras
/// on a Mac, microphone included.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn what_git_runs_has_none_of_aitvarass_grants() {
    use aitvaras_sandbox::spawn::{WAITING_SCRIPT, waiting_shares_our_grants};
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let script = f.root.join("outside.sh");
    let waits = format!("#!/bin/sh\n{WAITING_SCRIPT}/bin/cat 2>/dev/null\nexit 0\n");
    let hook = f.repo.join(".git/hooks/pre-commit");
    for path in [&script, &hook] {
        std::fs::write(path, &waits).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let git = Git::new();
    let locked = git.open_main(&f.repo).await.unwrap();
    let look = |path: &std::path::Path| {
        let path = path.to_owned();
        std::thread::spawn(move || waiting_shares_our_grants(&path))
    };
    std::fs::write(f.repo.join("README.md"), "changed\n").unwrap();
    let looked = look(&hook);
    let done = locked.commit(&f.repo, "With a hook", &[], Some(&[])).await;
    assert!(matches!(done.unwrap().1, HookPolicy::Run(_)));
    assert!(!looked.join().unwrap());

    std::fs::write(f.repo.join(".gitattributes"), "*.md filter=own\n").unwrap();
    let clean = script.display().to_string();
    sh(&f.repo, &["config", "filter.own.clean", &clean]);
    std::fs::write(f.repo.join("README.md"), "changed twice\n").unwrap();
    std::fs::remove_file(&hook).unwrap();
    let looked = look(&script);
    (locked
        .commit(&f.repo, "With a filter", &[], Some(&[]))
        .await)
        .unwrap();
    assert!(!looked.join().unwrap());
}

#[tokio::test]
async fn commit_runs_hooks_in_a_verified_external_folder() {
    use std::os::unix::fs::PermissionsExt;

    let f = fixture();
    let hooks = f.root.join("external hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho 'external hook ran' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    sh(
        &f.repo,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    std::fs::write(f.repo.join("README.md"), "changed\n").unwrap();
    let git = Git::new();
    let locked = git.open_main(&f.repo).await.unwrap();

    let error = locked
        .commit(&f.repo, "External hook", &[], Some(&[]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("external hook ran"), "{error}");

    sh(&f.repo, &["config", "core.hooksPath", "../external hooks"]);
    let error = locked
        .commit(&f.repo, "Relative external hook", &[], Some(&[]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("external hook ran"), "{error}");

    let (_, policy) = locked
        .commit(&f.repo, "Unavailable project list", &[], None)
        .await
        .unwrap();
    assert!(matches!(policy, HookPolicy::Unknown));

    std::fs::rename(&hook, hooks.join("hook-script")).unwrap();
    std::os::unix::fs::symlink("hook-script", hook).unwrap();
    std::fs::write(f.repo.join("README.md"), "changed again\n").unwrap();
    let (_, policy) = locked
        .commit(&f.repo, "Unverified symlink hook", &[], Some(&[]))
        .await
        .unwrap();
    assert!(matches!(policy, HookPolicy::Unverified));
}

/// Without `origin/HEAD` (a repository set up with `remote add`, not
/// cloned) the remote itself says which branch is its default.
#[tokio::test]
async fn push_asks_the_remote_for_its_default_branch() {
    let f = fixture();
    sh(&f.repo, &["switch", "-q", "-c", "develop"]);
    sh(&f.repo, &["push", "-q", "origin", "develop"]);
    sh(&f.remote, &["symbolic-ref", "HEAD", "refs/heads/develop"]);
    std::fs::write(f.repo.join("d.txt"), "d\n").unwrap();
    let git = Git::new();
    let locked = git.open_main(&f.repo).await.unwrap();
    assert!(
        locked
            .commit_of(&f.repo, "refs/remotes/origin/HEAD")
            .await
            .is_none()
    );
    locked
        .commit(&f.repo, "On develop", &[], Some(&[]))
        .await
        .unwrap();
    let error = locked
        .push(&f.repo, "develop", Some(&[]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("default branch"), "{error}");
    // Another branch still goes.
    sh(&f.repo, &["switch", "-q", "-c", "feature"]);
    locked.push(&f.repo, "feature", Some(&[])).await.unwrap();
}

/// An agent can write the working tree (its sandbox), so hooks there
/// (`core.hooksPath=.husky/_` and the like) never run outside it.
#[tokio::test]
async fn commit_and_push_never_run_hooks_from_inside_a_working_tree() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let git = Git::new();
    sh(&f.repo, &["config", "core.hooksPath", ".githooks"]);
    let worktree = f.root.join("wt");
    {
        let locked = git.open_main(&f.repo).await.unwrap();
        locked
            .add_worktree(&worktree, "aitvaras/chat-1", "HEAD")
            .await
            .unwrap();
    }
    for dir in [&f.repo, &worktree] {
        let hooks = dir.join(".githooks");
        std::fs::create_dir_all(&hooks).unwrap();
        for name in ["pre-commit", "pre-push"] {
            let marker = f.root.join(format!("ran-{name}"));
            let hook = hooks.join(name);
            std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    std::fs::write(worktree.join("a.txt"), "a\n").unwrap();
    let locked = git.open(&worktree).await.unwrap();
    assert!(matches!(
        locked.hooks_policy(Some(&[])).await,
        HookPolicy::Skip(_)
    ));
    locked
        .commit(&worktree, "In the worktree", &[], Some(&[]))
        .await
        .unwrap();
    locked
        .push(&worktree, "aitvaras/chat-1", Some(&[]))
        .await
        .unwrap();
    drop(locked);
    std::fs::write(f.repo.join("b.txt"), "b\n").unwrap();
    let locked = git.open_main(&f.repo).await.unwrap();
    locked
        .commit(&f.repo, "In the checkout", &[], Some(&[]))
        .await
        .unwrap();
    assert!(!f.root.join("ran-pre-commit").exists());
    assert!(!f.root.join("ran-pre-push").exists());

    // Hooks in the repository's own git folder still run.
    sh(&f.repo, &["config", "--unset", "core.hooksPath"]);
    assert!(matches!(
        locked.hooks_policy(Some(&[])).await,
        HookPolicy::Run(_)
    ));
}

#[tokio::test]
async fn push_refuses_the_default_branch_and_never_forces() {
    let f = fixture();
    let git = Git::new();
    let locked = git.open_main(&f.repo).await.unwrap();
    std::fs::write(f.repo.join("README.md"), "on main\n").unwrap();
    locked
        .commit(&f.repo, "On main", &[], Some(&[]))
        .await
        .unwrap();
    let error = locked.push(&f.repo, "main", Some(&[])).await.unwrap_err();
    assert!(matches!(error, GitError::Refused(_)), "{error}");
    let remote_main = sh(&f.remote, &["rev-parse", "main"]);
    assert_ne!(remote_main, sh(&f.repo, &["rev-parse", "main"]));

    // A branch, pushed once.
    sh(&f.repo, &["switch", "-q", "-c", "feature"]);
    std::fs::write(f.repo.join("feature.txt"), "1\n").unwrap();
    locked
        .commit(&f.repo, "Feature", &[], Some(&[]))
        .await
        .unwrap();
    locked.push(&f.repo, "feature", Some(&[])).await.unwrap();
    assert_eq!(
        sh(&f.remote, &["rev-parse", "feature"]),
        sh(&f.repo, &["rev-parse", "feature"])
    );
    // Wrong name for what is checked out.
    assert!(matches!(
        locked.push(&f.repo, "other", Some(&[])).await,
        Err(GitError::Refused(_))
    ));
    // Rewritten history needs force: refused by git, the remote stays.
    let pushed = sh(&f.remote, &["rev-parse", "feature"]);
    sh(&f.repo, &["reset", "-q", "--hard", "HEAD~1"]);
    std::fs::write(f.repo.join("feature.txt"), "2\n").unwrap();
    locked
        .commit(&f.repo, "Rewritten", &[], Some(&[]))
        .await
        .unwrap();
    sh(&f.repo, &["config", "push.default", "matching"]);
    sh(
        &f.repo,
        &["config", "remote.origin.push", "+refs/heads/*:refs/heads/*"],
    );
    assert!(locked.push(&f.repo, "feature", Some(&[])).await.is_err());
    assert_eq!(sh(&f.remote, &["rev-parse", "feature"]), pushed);
    assert_eq!(sh(&f.remote, &["rev-parse", "main"]), remote_main);
}

#[tokio::test]
async fn push_refuses_the_remotes_default_and_a_detached_head() {
    let f = fixture();
    let git = Git::new();
    sh(&f.repo, &["fetch", "-q", "origin"]);
    sh(&f.repo, &["switch", "-q", "-c", "trunk"]);
    sh(&f.repo, &["push", "-q", "origin", "trunk"]);
    sh(
        &f.repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/trunk",
        ],
    );
    let locked = git.open_main(&f.repo).await.unwrap();
    assert!(locked.protected_branches(&f.repo).await.contains("trunk"));
    assert!(matches!(
        locked.push(&f.repo, "trunk", Some(&[])).await,
        Err(GitError::Refused(_))
    ));
    sh(&f.repo, &["switch", "-q", "--detach"]);
    assert!(matches!(
        locked.push(&f.repo, "trunk", Some(&[])).await,
        Err(GitError::Refused(_))
    ));
}

#[tokio::test]
async fn branch_state_tells_pushed_and_merged() {
    let f = fixture();
    let git = Git::new();
    let base = sh(&f.repo, &["rev-parse", "HEAD"]);
    let wt = f.root.join("wt/s");
    let locked = git.open_main(&f.repo).await.unwrap();
    locked
        .add_worktree(&wt, "aitvaras/chat-s", &base)
        .await
        .unwrap();
    std::fs::write(wt.join("s.txt"), "s\n").unwrap();
    locked.commit(&wt, "S", &[], Some(&[])).await.unwrap();
    let state = locked.branch_state("aitvaras/chat-s").await.unwrap();
    assert!(!state.pushed && !state.merged);
    locked
        .push(&wt, "aitvaras/chat-s", Some(&[]))
        .await
        .unwrap();
    assert!(locked.branch_state("aitvaras/chat-s").await.unwrap().pushed);
    sh(&f.repo, &["merge", "-q", "--ff-only", "aitvaras/chat-s"]);
    assert!(locked.branch_state("aitvaras/chat-s").await.unwrap().merged);
    assert_eq!(
        locked.subjects_since(&wt, "origin/main", 10).await.unwrap(),
        ["S"]
    );
}

#[tokio::test]
async fn a_folder_inside_a_repository_or_a_worktree_isnt_a_main_checkout() {
    let f = fixture();
    let git = Git::new();
    std::fs::create_dir(f.repo.join("sub")).unwrap();
    assert!(git.open_main(&f.repo.join("sub")).await.is_err());
    let base = sh(&f.repo, &["rev-parse", "HEAD"]);
    let wt = f.root.join("wt/m");
    git.open_main(&f.repo)
        .await
        .unwrap()
        .add_worktree(&wt, "aitvaras/chat-m", &base)
        .await
        .unwrap();
    assert!(git.open_main(&wt).await.is_err());
    assert!(git.open(&wt).await.is_ok());
    assert!(git.open(&f.root).await.is_err());
}

fn fake_cli(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let log = dir.join(format!("{name}.args"));
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\necho 'Creating…'\necho 'https://forge.invalid/o/r/pull/7'\n",
            log.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[tokio::test]
async fn pull_requests_go_through_the_forge_cli_with_the_preview_as_typed() {
    let f = fixture();
    let git = Git::new();
    let bin = f.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let forge = Forge {
        gh: fake_cli(&bin, "gh"),
        glab: fake_cli(&bin, "glab"),
    };
    let request = PullRequest {
        title: "--draft=false Add the thing".into(),
        description: "Line one\n--base=evil".into(),
        base: "main".into(),
        head: "aitvaras/chat-1".into(),
        draft: true,
    };
    let url = forge
        .create(ForgeKind::GitHub, &f.repo, &request)
        .await
        .unwrap();
    assert_eq!(url, "https://forge.invalid/o/r/pull/7");
    let args = std::fs::read_to_string(bin.join("gh.args")).unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        [
            "pr",
            "create",
            "--title=--draft=false Add the thing",
            "--body=Line one",
            "--base=evil",
            "--base=main",
            "--head=aitvaras/chat-1",
            "--draft",
        ]
    );
    forge
        .create(ForgeKind::GitLab, &f.repo, &request)
        .await
        .unwrap();
    let args = std::fs::read_to_string(bin.join("glab.args")).unwrap();
    assert!(args.contains("--target-branch=main") && args.contains("--draft"));

    let mut bad = request.clone();
    bad.title = "two\nlines".into();
    assert!(
        forge
            .create(ForgeKind::GitHub, &f.repo, &bad)
            .await
            .is_err()
    );
    let mut bad = request.clone();
    bad.base = "--force".into();
    assert!(
        forge
            .create(ForgeKind::GitHub, &f.repo, &bad)
            .await
            .is_err()
    );

    let missing = Forge {
        gh: f.root.join("nowhere/gh"),
        glab: f.root.join("nowhere/glab"),
    };
    let error = missing
        .create(ForgeKind::GitHub, &f.repo, &request)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("isn't installed"), "{error}");

    let locked = git.open_main(&f.repo).await.unwrap();
    assert_eq!(Forge::default().kind(&locked, &f.repo).await, None);
    sh(
        &f.repo,
        &["remote", "set-url", "origin", "https://github.com/o/r.git"],
    );
    assert_eq!(
        Forge::default().kind(&locked, &f.repo).await,
        Some(ForgeKind::GitHub)
    );
}

#[tokio::test]
async fn status_reports_kinds_of_change() {
    let f = fixture();
    let git = Git::new();
    let locked = git.open_main(&f.repo).await.unwrap();
    sh(&f.repo, &["mv", "README.md", "READ.md"]);
    std::fs::write(f.repo.join("n.txt"), "n").unwrap();
    let status = locked.status(&f.repo).await.unwrap();
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert!(status.files.iter().any(|c| c.change
        == FileChange::Renamed {
            from: "README.md".into()
        }));
    assert!(
        status
            .files
            .iter()
            .any(|c| c.change == FileChange::Untracked)
    );
    let diff = locked.diff(&f.repo, "READ.md").await.unwrap();
    assert!(diff.contains("rename from README.md"), "{diff}");
}

/// Set for the test process that [`variables_never_point_git_or_the_forge_elsewhere`]
/// starts: the folder with its repository.
const VARIABLES_IN: &str = "AITVARAS_TEST_GIT_VARIABLES_IN";

/// Variables Aitvaras was started with that move git to another
/// repository, or change what a repository holds, never reach git, `gh` or
/// `glab` (#390).
#[tokio::test]
async fn variables_never_point_git_or_the_forge_elsewhere() {
    let f = fixture();
    sh(&f.repo, &["commit", "-q", "--allow-empty", "-m", "second"]);
    let head = std::process::Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let shallow = f.root.join("shallow");
    std::fs::write(&shallow, head.stdout).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["git_and_forge_for_the_test_that_started_it", "--exact"])
        .env(VARIABLES_IN, &f.root)
        .env("GIT_SHALLOW_FILE", &shallow)
        .env("GIT_DIR", f.root.join("elsewhere"))
        .env("GH_REPO", "other/repo")
        .env("GITLAB_REPO", "other/repo")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

/// Does nothing unless the test above started it.
#[tokio::test]
async fn git_and_forge_for_the_test_that_started_it() {
    let Some(root) = std::env::var_os(VARIABLES_IN).map(std::path::PathBuf::from) else {
        return;
    };
    let repo = root.join("repo");
    let mut count = aitvaras_chat::git::command(&repo);
    count.args(["rev-list", "--count", "HEAD"]);
    let count = String::from_utf8(count.output().await.unwrap().stdout).unwrap();
    assert_eq!(count.trim(), "2", "git took the given shallow file");

    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let forge = Forge {
        gh: fake_cli(&bin, "gh"),
        glab: fake_cli(&bin, "glab"),
    };
    let request = PullRequest {
        title: "Add the thing".into(),
        description: String::new(),
        base: "main".into(),
        head: "aitvaras/chat-1".into(),
        draft: false,
    };
    for (kind, name) in [(ForgeKind::GitHub, "gh"), (ForgeKind::GitLab, "glab")] {
        let cli = bin.join(name);
        let script = std::fs::read_to_string(&cli).unwrap();
        let env = bin.join(format!("{name}.env"));
        let line = format!("#!/bin/sh\nenv > '{}'\n", env.display());
        std::fs::write(&cli, script.replacen("#!/bin/sh\n", &line, 1)).unwrap();
        forge.create(kind, &repo, &request).await.unwrap();
        let env = std::fs::read_to_string(&env).unwrap();
        for variable in ["GIT_DIR=", "GIT_SHALLOW_FILE=", "GH_REPO=", "GITLAB_REPO="] {
            assert!(!env.contains(variable), "{name} got {variable}");
        }
    }
}

/// A project opened below macOS's data volume covers the repositories in
/// it: an agent can write their hooks, so Commit skips them (#389).
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_project_below_the_data_volume_covers_nested_hooks() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let on_data =
        |path: &Path| Path::new("/System/Volumes/Data").join(path.strip_prefix("/").unwrap());
    let marker = f.root.join("ran");
    let hook = f.repo.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let git = Git::new();
    for (n, (project, repo)) in [
        (on_data(&f.root), f.repo.clone()),
        (f.root.clone(), on_data(&f.repo)),
        (on_data(&f.root), on_data(&f.repo)),
    ]
    .into_iter()
    .enumerate()
    {
        std::fs::write(f.repo.join("README.md"), format!("{n}\n")).unwrap();
        let locked = git.open(&repo).await.unwrap();
        let roots = [project];
        let policy = locked.hooks_policy(Some(&roots)).await;
        assert!(matches!(policy, HookPolicy::Skip(_)), "{n}: {policy:?}");
        locked
            .commit(&repo, "message", &[], Some(&roots))
            .await
            .unwrap();
        assert!(!marker.exists(), "{n}: the planted hook ran");
    }
}

/// A clone that fetches one branch has no place of its own for another one's
/// push (#647).
#[tokio::test]
async fn a_pushed_branch_counts_as_pushed_in_a_single_branch_clone() {
    let f = fixture();
    let clone = f.root.join("single");
    let from = format!("file://{}", f.remote.display());
    let to = clone.to_str().unwrap();
    sh(
        &f.root,
        &["clone", "-q", "--single-branch", "--depth=1", &from, to],
    );
    sh(&clone, &["config", "user.name", "Alex"]);
    sh(&clone, &["config", "user.email", "alex@example.org"]);
    sh(&clone, &["config", "commit.gpgSign", "false"]);
    sh(&clone, &["switch", "-q", "-c", "topic"]);
    let commit = |n: &str| sh(&clone, &["commit", "-q", "--allow-empty", "-m", n]);
    commit("One");
    let git = Git::new();
    let locked = git.open_main(&clone).await.unwrap();
    let pushed = async || locked.branch_state("topic").await.unwrap().pushed;
    assert!(!pushed().await);
    locked.push(&clone, "topic", Some(&[])).await.unwrap();
    assert!(pushed().await);
    commit("Two");
    assert!(!pushed().await);
    locked.push(&clone, "topic", Some(&[])).await.unwrap();
    assert!(pushed().await);
}

/// What Aitvaras ignores of signals isn't passed on to a hook (#547).
#[tokio::test]
async fn a_hook_starts_with_every_signal_at_its_default() {
    use std::os::unix::fs::PermissionsExt;
    aitvaras_sandbox::spawn::ignore_signals();
    let f = fixture();
    let hook = f.repo.join(".git/hooks/pre-commit");
    let said = f.root.join("ignored");
    let script = aitvaras_sandbox::spawn::IGNORED_SCRIPT;
    std::fs::write(
        &hook,
        format!("#!/bin/sh\n({script}) > '{}'\n", said.display()),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(f.repo.join("a.txt"), "a\n").unwrap();
    let git = Git::new();
    let locked = git.open_main(&f.repo).await.unwrap();
    locked.commit(&f.repo, "A", &[], Some(&[])).await.unwrap();
    // Git itself ignores this one while a hook runs.
    let said = std::fs::read_to_string(said).unwrap();
    assert_eq!(said.replace("PIPE ", ""), "");
}
