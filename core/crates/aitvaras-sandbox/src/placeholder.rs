//! Placeholders for protected paths that don't exist yet (Linux).
//!
//! Linux can only keep an existing path read-only (a mount over it), and a
//! folder the agent may write can't refuse one name in it. So before a
//! launch the launcher creates the placeholder of every missing protected
//! path ([`Policy::placeholders`]): an empty folder, or a file whose
//! contents read as "nothing set" (`{}`, an empty file, `.` for git's
//! `commondir`). The helper then mounts it read-only like any protected
//! path, so the agent can neither create the path nor anything inside it.
//! Outside the sandbox nothing is mounted: the user and their tools may
//! still write there.
//!
//! Launches running at once share a placeholder (two chats in one
//! project, any two sharing a CLI's home): removing it outside would also
//! take it away inside every sandbox that mounted it. When the last launch
//! holding it ends, it is removed if it is still the one created here and
//! unchanged; something the user or their tools put there stays. This
//! counts the launches of one process, which is what starts agents.
//!
//! The same holds for anything protected on Linux: a protected file the
//! user or another program deletes while a launch runs is gone inside its
//! sandbox too, and the agent could create it until the launch ends.
//!
//! macOS needs none of this: Seatbelt refuses to create a protected path
//! by its name.

use std::collections::HashMap;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::policy::{Placeholder, Policy};

/// The placeholders one launch holds; dropping this lets go of them.
/// Keep it until the launch's processes have ended.
#[derive(Debug, Default)]
pub struct Placeholders {
    held: Vec<PathBuf>,
}

/// Every placeholder in this process, with how many running launches
/// hold it. Two launches often protect the same path (two chats in one
/// project, any two sharing a CLI's home): the first to end must not
/// remove what the other one's sandbox has mounted read-only, because
/// removing it outside also takes it away inside, and the agent could
/// then create the path.
static HELD: Mutex<Option<HashMap<PathBuf, Held>>> = Mutex::new(None);

#[derive(Debug)]
struct Held {
    made: Made,
    launches: usize,
}

fn held() -> MutexGuard<'static, Option<HashMap<PathBuf, Held>>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
struct Made {
    path: PathBuf,
    dev: u64,
    ino: u64,
    /// Inode numbers are reused at once on Linux: a file deleted and made
    /// again can have the same one, but not the same change time.
    ctime: (i64, i64),
    contents: Option<String>,
}

impl Placeholders {
    /// Creates the placeholders of the policy's paths that are missing now,
    /// or shares the ones another running launch made, and notes them in
    /// the policy: call it before the policy goes to the helper. A path
    /// that exists otherwise (the user's own, or one that appeared since
    /// the policy was made) is left alone: the helper protects it as it is.
    /// Any other failure is an error, and the launch must not start: the
    /// path would stay open.
    pub fn create(policy: &mut Policy) -> io::Result<Self> {
        let mut this = Self::default();
        // Nothing mounts them in container mode.
        if policy.container {
            return Ok(this);
        }
        let mut guard = held();
        let all = guard.get_or_insert_with(HashMap::new);
        policy.renew_placeholders(&|path| all.get(path).is_some_and(|h| h.made.unchanged()));
        let mut wanted: Vec<_> = policy.placeholders.iter().collect();
        wanted.sort_by_key(|p| p.path.components().count());
        for placeholder in wanted {
            let path = &placeholder.path;
            let shared = all.get(path).is_some_and(|h| h.made.unchanged());
            if !shared {
                match make(placeholder) {
                    // A held one the user replaced or removed: a new one
                    // takes its place for every launch holding it.
                    Ok(made) => match all.get_mut(path) {
                        Some(h) => h.made = made,
                        None => {
                            all.insert(path.clone(), Held { made, launches: 0 });
                        }
                    },
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => {
                        drop(guard);
                        return Err(io::Error::new(
                            error.kind(),
                            format!("can't create the placeholder {}: {error}", path.display()),
                        ));
                    }
                }
            }
            if let Some(h) = all.get_mut(path) {
                h.launches += 1;
                this.held.push(path.clone());
            }
        }
        Ok(this)
    }

    /// The paths this launch holds, in order.
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.held.iter()
    }
}

/// Creates one placeholder (failing if anything is at its path already).
fn make(placeholder: &Placeholder) -> io::Result<Made> {
    let path = &placeholder.path;
    match &placeholder.contents {
        None => std::fs::create_dir(path)?,
        Some(text) => std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .and_then(|mut file| file.write_all(text.as_bytes()))?,
    }
    let meta = std::fs::symlink_metadata(path)?;
    Ok(Made {
        path: path.clone(),
        dev: meta.dev(),
        ino: meta.ino(),
        ctime: (meta.ctime(), meta.ctime_nsec()),
        contents: placeholder.contents.clone(),
    })
}

impl Made {
    /// Whether the path is still this placeholder, untouched.
    fn unchanged(&self) -> bool {
        let Ok(meta) = std::fs::symlink_metadata(&self.path) else {
            return false;
        };
        if meta.dev() != self.dev
            || meta.ino() != self.ino
            || (meta.ctime(), meta.ctime_nsec()) != self.ctime
        {
            return false;
        }
        match &self.contents {
            None => {
                meta.is_dir() && std::fs::read_dir(&self.path).is_ok_and(|mut d| d.next().is_none())
            }
            Some(text) => {
                meta.is_file()
                    && std::fs::read(&self.path).is_ok_and(|read| read == text.as_bytes())
            }
        }
    }

    fn remove_if_unchanged(&self) {
        if self.unchanged() {
            let _ = match self.contents {
                None => std::fs::remove_dir(&self.path),
                Some(_) => std::fs::remove_file(&self.path),
            };
        }
    }
}

impl Drop for Placeholders {
    fn drop(&mut self) {
        let mut guard = held();
        let Some(all) = guard.as_mut() else {
            return;
        };
        // Deepest first, so a folder is empty by the time it is removed.
        for path in self.held.iter().rev() {
            let Some(h) = all.get_mut(path) else {
                continue;
            };
            h.launches -= 1;
            if h.launches == 0
                && let Some(h) = all.remove(path)
            {
                h.made.remove_if_unchanged();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Missing;

    fn project() -> (tempfile::TempDir, PathBuf, Policy) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&root);
        policy.protect(&root.join(".mcp.json"), Missing::File("{}"));
        policy.protect(&root.join(".git/commondir"), Missing::File("."));
        policy.protect(&root.join(".claude/settings.json"), Missing::File("{}"));
        policy.protect(&root.join(".idea"), Missing::Folder);
        (dir, root, policy)
    }

    #[test]
    fn placeholders_exist_for_the_launch_and_go_afterwards() {
        let (_dir, root, mut policy) = project();
        let made = Placeholders::create(&mut policy).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(".mcp.json")).unwrap(),
            "{}"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".git/commondir")).unwrap(),
            "."
        );
        assert!(root.join(".claude").is_dir());
        assert!(root.join(".idea").is_dir());
        assert_eq!(made.paths().count(), 4);
        drop(made);
        for path in [".mcp.json", ".git/commondir", ".claude", ".idea"] {
            assert!(!root.join(path).exists(), "{path} was left behind");
        }
        assert!(root.join(".git").is_dir());
    }

    #[test]
    fn what_the_user_puts_there_during_the_launch_stays() {
        let (_dir, root, mut policy) = project();
        let made = Placeholders::create(&mut policy).unwrap();
        // An IDE opening the project, the user's own CLI saving a setting,
        // a checkout outside the sandbox replacing a file.
        std::fs::write(root.join(".idea/workspace.xml"), "<project/>").unwrap();
        std::fs::write(root.join(".mcp.json"), r#"{"mcpServers":{}}"#).unwrap();
        std::fs::remove_file(root.join(".git/commondir")).unwrap();
        std::fs::write(root.join(".git/commondir"), "../..\n").unwrap();
        drop(made);
        assert!(root.join(".idea/workspace.xml").exists());
        assert_eq!(
            std::fs::read_to_string(root.join(".mcp.json")).unwrap(),
            r#"{"mcpServers":{}}"#
        );
        assert!(root.join(".git/commondir").exists());
        // Untouched, so removed.
        assert!(!root.join(".claude").exists());
    }

    #[test]
    fn a_placeholder_stays_while_another_launch_still_holds_it() {
        let (_dir, root, mut policy) = project();
        let first = Placeholders::create(&mut policy).unwrap();
        // A second launch at the same time protects the same paths (two
        // chats in one project, or any two sharing the CLI's home).
        let second = Placeholders::create(&mut policy).unwrap();
        drop(first);
        for path in [".mcp.json", ".git/commondir", ".claude", ".idea"] {
            assert!(
                root.join(path).exists(),
                "{path} went while a launch still relies on it"
            );
        }
        drop(second);
        for path in [".mcp.json", ".git/commondir", ".claude", ".idea"] {
            assert!(!root.join(path).exists(), "{path} was left behind");
        }
    }

    /// The second launch's policy is made while the first one's
    /// placeholders exist.
    #[test]
    fn a_launch_holds_the_placeholders_it_found() {
        let (_dir, root, mut policy) = project();
        let first = Placeholders::create(&mut policy).unwrap();
        let mut later = Policy::new();
        later.write_dir(&root);
        later.protect(&root.join(".mcp.json"), Missing::File("{}"));
        later.protect(&root.join(".claude/settings.json"), Missing::File("{}"));
        later.protect(&root.join(".claude/skills"), Missing::Folder);
        let second = Placeholders::create(&mut later).unwrap();
        assert!(later.protect.contains(&root.join(".claude")));
        drop(first);
        assert!(root.join(".mcp.json").exists());
        assert!(root.join(".claude").exists());
        assert!(!root.join(".idea").exists(), "only the first one's");
        drop(second);
        for path in [".mcp.json", ".claude"] {
            assert!(!root.join(path).exists(), "{path} was left behind");
        }
    }

    /// The first launch ends between the second one's policy and its start.
    #[test]
    fn a_placeholder_that_went_before_the_start_is_made_again() {
        let (_dir, root, mut policy) = project();
        let first = Placeholders::create(&mut policy).unwrap();
        let mut later = Policy::new();
        later.write_dir(&root);
        later.protect(&root.join(".claude/settings.json"), Missing::File("{}"));
        drop(first);
        assert!(!root.join(".claude").exists());
        let second = Placeholders::create(&mut later).unwrap();
        assert!(root.join(".claude").is_dir());
        assert!(later.protect.contains(&root.join(".claude")));
        drop(second);
        assert!(!root.join(".claude").exists());
    }

    /// `.claude -> shared -> later`, and `later` is missing: the end of the
    /// links is held, by both launches, whichever policy was made first.
    #[test]
    fn a_placeholder_behind_links_is_shared_too() {
        let (_dir, root, _) = project();
        std::os::unix::fs::symlink("shared", root.join(".claude")).unwrap();
        std::os::unix::fs::symlink("later", root.join("shared")).unwrap();
        let policy = || {
            let mut policy = Policy::new();
            policy.write_dir(&root);
            policy.protect(&root.join(".claude/settings.json"), Missing::File("{}"));
            policy.protect(&root.join(".claude"), Missing::Folder);
            policy
        };
        let (mut one, mut two) = (policy(), policy());
        let first = Placeholders::create(&mut one).unwrap();
        let second = Placeholders::create(&mut two).unwrap();
        for policy in [&one, &two] {
            assert!(policy.protect.contains(&root.join("later")));
        }
        drop(first);
        assert!(root.join("later").is_dir());
        assert!(!root.join("later/settings.json").exists());
        drop(second);
        assert!(!root.join("later").exists(), "left behind");
    }

    /// A checkout replaces a folder with a link to nothing before the start.
    #[test]
    fn a_folder_that_became_a_link_is_held_at_its_end() {
        let (_dir, root, _) = project();
        std::fs::create_dir(root.join(".claude")).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&root);
        policy.protect(&root.join(".claude/settings.json"), Missing::File("{}"));
        std::fs::remove_dir(root.join(".claude")).unwrap();
        std::os::unix::fs::symlink("shared", root.join(".claude")).unwrap();
        let _held = Placeholders::create(&mut policy).unwrap();
        assert!(root.join("shared").is_dir());
        assert!(policy.protect.contains(&root.join("shared")));
        assert!(policy.on_the_way.contains(&root.join(".claude")));
    }

    /// The agent can't create anything outside its writable folders, and
    /// often this user can't either.
    #[test]
    fn nothing_stands_outside_the_writable_folders() {
        let (_dir, root, _) = project();
        let work = root.join("work");
        std::fs::create_dir(&work).unwrap();
        std::os::unix::fs::symlink("../volume", work.join(".claude")).unwrap();
        std::os::unix::fs::symlink(".idea", work.join(".idea")).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&work);
        policy.protect(&work.join(".claude/settings.json"), Missing::File("{}"));
        policy.protect(&work.join(".idea"), Missing::Folder);
        let held = Placeholders::create(&mut policy).unwrap();
        assert_eq!(held.paths().count(), 0);
        assert!(!root.join("volume").exists());
    }

    /// What the user put into another launch's placeholder is theirs: the
    /// folder is no placeholder any more.
    #[test]
    fn a_placeholder_the_user_filled_counts_as_there() {
        let (_dir, root, mut policy) = project();
        let first = Placeholders::create(&mut policy).unwrap();
        std::fs::write(root.join(".claude/notes.md"), "mine").unwrap();
        let mut later = Policy::new();
        later.write_dir(&root);
        later.protect(&root.join(".claude/settings.json"), Missing::File("{}"));
        let second = Placeholders::create(&mut later).unwrap();
        drop(first);
        assert!(root.join(".claude/settings.json").exists());
        drop(second);
        assert!(!root.join(".claude/settings.json").exists());
        assert!(root.join(".claude/notes.md").exists());
    }

    #[test]
    fn a_path_that_appeared_meanwhile_is_left_alone() {
        let (_dir, root, mut policy) = project();
        std::fs::write(root.join(".mcp.json"), "{}").unwrap();
        let made = Placeholders::create(&mut policy).unwrap();
        assert!(made.paths().all(|p| p != &root.join(".mcp.json")));
        drop(made);
        assert!(
            root.join(".mcp.json").exists(),
            "the user's file was removed"
        );
    }

    #[test]
    fn a_placeholder_that_cant_be_made_refuses_the_launch() {
        let (_dir, root, mut policy) = project();
        let name = "x".repeat(300);
        policy.protect(&root.join(&name), Missing::Folder);
        let error = Placeholders::create(&mut policy).unwrap_err();
        assert!(error.to_string().contains(&name), "{error}");
        // What was made before the failure is removed again.
        assert!(!root.join(".mcp.json").exists());
    }

    /// `.git` turned into a file, a worktree's: that is protected itself, as
    /// in a sandbox decided on now.
    #[test]
    fn a_file_in_a_folders_place_is_protected_itself() {
        let (_dir, root, mut policy) = project();
        std::fs::remove_dir(root.join(".git")).unwrap();
        std::fs::write(root.join(".git"), "gitdir: elsewhere").unwrap();
        let made = Placeholders::create(&mut policy).unwrap();
        assert!(policy.protect.contains(&root.join(".git")));
        assert!(made.paths().all(|p| !p.starts_with(root.join(".git"))));
        assert!(made.paths().any(|p| p == &root.join(".mcp.json")));
    }
}
