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
//! When the launch ends, each placeholder is removed if it is still the
//! one created here and unchanged. Something the user or their tools put
//! there during the launch stays. macOS needs none of this: Seatbelt
//! refuses to create a protected path by its name.

use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use crate::policy::Policy;

/// The placeholders one launch created; dropping this removes the ones
/// still unchanged. Keep it until the launch's processes have ended.
#[derive(Debug, Default)]
pub struct Placeholders {
    made: Vec<Made>,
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
    /// Creates the policy's placeholders that are still missing. A path
    /// that has appeared since the policy was made is left alone: it
    /// exists, so the helper protects it as it is. Any other failure is an
    /// error, and the launch must not start: the path would stay open.
    pub fn create(policy: &Policy) -> io::Result<Self> {
        let mut made = Self::default();
        let mut wanted: Vec<_> = policy.placeholders.iter().collect();
        wanted.sort_by_key(|p| p.path.components().count());
        for placeholder in wanted {
            let path = &placeholder.path;
            let created = match &placeholder.contents {
                None => std::fs::create_dir(path),
                Some(text) => std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .and_then(|mut file| file.write_all(text.as_bytes())),
            };
            match created {
                Ok(()) => {
                    let meta = std::fs::symlink_metadata(path)?;
                    made.made.push(Made {
                        path: path.clone(),
                        dev: meta.dev(),
                        ino: meta.ino(),
                        ctime: (meta.ctime(), meta.ctime_nsec()),
                        contents: placeholder.contents.clone(),
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(io::Error::new(
                        error.kind(),
                        format!("can't create the placeholder {}: {error}", path.display()),
                    ));
                }
            }
        }
        Ok(made)
    }

    /// The paths created, in order.
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.made.iter().map(|m| &m.path)
    }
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
}

impl Drop for Placeholders {
    fn drop(&mut self) {
        for made in self.made.iter().rev() {
            if made.unchanged() {
                let _ = match made.contents {
                    None => std::fs::remove_dir(&made.path),
                    Some(_) => std::fs::remove_file(&made.path),
                };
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
        let (_dir, root, policy) = project();
        let made = Placeholders::create(&policy).unwrap();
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
        let (_dir, root, policy) = project();
        let made = Placeholders::create(&policy).unwrap();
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
    fn a_path_that_appeared_meanwhile_is_left_alone() {
        let (_dir, root, policy) = project();
        std::fs::write(root.join(".mcp.json"), "{}").unwrap();
        let made = Placeholders::create(&policy).unwrap();
        assert!(made.paths().all(|p| p != &root.join(".mcp.json")));
        drop(made);
        assert!(
            root.join(".mcp.json").exists(),
            "the user's file was removed"
        );
    }

    #[test]
    fn a_placeholder_that_cant_be_made_refuses_the_launch() {
        let (_dir, root, policy) = project();
        // `.git` turned into a file: `.git/commondir` can't be created.
        std::fs::remove_dir(root.join(".git")).unwrap();
        std::fs::write(root.join(".git"), "gitdir: elsewhere").unwrap();
        let error = Placeholders::create(&policy).unwrap_err();
        assert!(error.to_string().contains("commondir"), "{error}");
        // What was made before the failure is removed again.
        assert!(!root.join(".mcp.json").exists());
    }
}
