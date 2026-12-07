//! What one sandboxed process may touch. Paths are resolved (symlinks and
//! `..` removed) when they are added, because both kernels check the real
//! path: a symlink in the project that points outside it leads outside.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The network a sandboxed process gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Network {
    /// None at all.
    Off,
    /// Only the launch's proxy on loopback at this port. The proxy decides
    /// which hosts are reachable ([`crate::proxy`]).
    Proxy { port: u16 },
}

/// Files and network for one sandboxed process and everything it starts.
/// Everything not listed here is denied, except reading, which is allowed
/// everywhere outside [`Policy::deny_read`]. No Unix socket is ever
/// reachable; the MCP gateway is, through the proxy ([`crate::proxy`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    /// Folders it may write in, with everything below them.
    pub write_dirs: Vec<PathBuf>,
    /// Single files it may write, such as a CLI's state file in the home
    /// folder. On macOS its siblings named `<file>.<anything>` too, for
    /// atomic replacement and backups; Linux allows only the file itself.
    pub write_files: Vec<PathBuf>,
    /// Folders and files it may never read (or write), even below a
    /// writable folder. A writable folder or file inside a denied folder is
    /// carved out of it ([`Policy::carved_out`]): a project kept inside
    /// Aitvaras's state folder stays usable, the rest of that folder stays
    /// denied.
    pub deny_read: Vec<PathBuf>,
    /// Paths that stay read-only below a writable folder: files that run
    /// later, outside the sandbox (git hooks and config, shell startup
    /// files, a CLI's settings). Nothing may write, replace, move or delete
    /// them, nor move or delete the folders on the way to them from the
    /// writable folder. macOS covers paths that don't exist yet; Linux only
    /// those that exist when the process starts.
    pub protect: Vec<PathBuf>,
    pub network: Network,
}

impl Default for Policy {
    fn default() -> Self {
        Self::new()
    }
}

impl Policy {
    /// Reads everywhere, writes nowhere, no network.
    pub fn new() -> Self {
        Self {
            write_dirs: Vec::new(),
            write_files: Vec::new(),
            deny_read: Vec::new(),
            protect: Vec::new(),
            network: Network::Off,
        }
    }

    /// Allows writing in `dir`. A folder that doesn't exist is skipped:
    /// a rule for a path that appears later could be a symlink planted to
    /// widen it.
    pub fn write_dir(&mut self, dir: &Path) -> &mut Self {
        if let Ok(real) = dir.canonicalize()
            && real.is_dir()
            && !self.write_dirs.contains(&real)
        {
            self.write_dirs.push(real);
        }
        self
    }

    /// Allows writing one file, which may not exist yet. Its folder must.
    pub fn write_file(&mut self, file: &Path) -> &mut Self {
        if let Some(real) = resolve_leaf(file)
            && !real.is_dir()
            && !self.write_files.contains(&real)
        {
            self.write_files.push(real);
        }
        self
    }

    /// Denies reading `path` and everything below it. Paths that don't
    /// exist are kept as given, so one created later is covered on macOS;
    /// Linux only knows existing paths.
    pub fn deny_read(&mut self, path: &Path) -> &mut Self {
        let real = resolve_leaf(path).unwrap_or_else(|| path.to_path_buf());
        if !self.deny_read.contains(&real) {
            self.deny_read.push(real);
        }
        self
    }

    /// Keeps `path` read-only even below a writable folder (see
    /// [`Policy::protect`]). A path that doesn't exist is kept as given. A
    /// symlink is kept as itself (its folder resolved), so it can't be
    /// swapped, and as its target.
    pub fn protect(&mut self, path: &Path) -> &mut Self {
        let link = path
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .zip(path.file_name())
            .map(|(parent, name)| parent.join(name))
            .unwrap_or_else(|| path.to_path_buf());
        let real = resolve_leaf(path);
        for entry in std::iter::once(link).chain(real) {
            if !self.protect.contains(&entry) {
                self.protect.push(entry);
            }
        }
        self
    }

    /// The outermost writable folder or file that holds `path`, if any:
    /// pinning starts there, so no writable folder on the way can be moved
    /// (a project inside another writable folder included).
    pub fn writable_root(&self, path: &Path) -> Option<&Path> {
        self.write_dirs
            .iter()
            .chain(&self.write_files)
            .filter(|root| path.starts_with(root))
            .min_by_key(|root| root.components().count())
            .map(PathBuf::as_path)
    }

    /// The folders strictly between `path`'s writable root and `path`:
    /// they must stay where they are, or moving one would take `path` out
    /// of the rule. Empty when `path` isn't below a writable folder.
    pub fn ancestors_to_pin(&self, path: &Path) -> Vec<PathBuf> {
        let Some(root) = self.writable_root(path) else {
            return Vec::new();
        };
        let mut pins: Vec<PathBuf> = path
            .ancestors()
            .skip(1)
            .take_while(|dir| *dir != root && dir.starts_with(root))
            .map(Path::to_path_buf)
            .collect();
        pins.reverse();
        pins
    }

    /// Whether `path` (resolved) is denied for reading.
    pub fn is_read_denied(&self, path: &Path) -> bool {
        self.deny_read.iter().any(|denied| {
            path.starts_with(denied)
                && !self
                    .carved_out(denied)
                    .any(|carved| path.starts_with(carved))
        })
    }

    /// The writable folders and files strictly inside `denied`, which stay
    /// readable and writable.
    pub fn carved_out<'a>(&'a self, denied: &'a Path) -> impl Iterator<Item = &'a PathBuf> {
        self.write_dirs
            .iter()
            .chain(&self.write_files)
            .filter(move |path| path.starts_with(denied) && path.as_path() != denied)
    }

    /// Checks the policy is one the sandbox can enforce as written: every
    /// path absolute and valid UTF-8.
    pub fn validate(&self) -> Result<(), crate::SandboxError> {
        let all = self
            .write_dirs
            .iter()
            .chain(&self.write_files)
            .chain(&self.deny_read)
            .chain(&self.protect);
        for path in all {
            if !path.is_absolute() {
                return Err(crate::SandboxError::Policy(format!(
                    "{} isn't an absolute path",
                    path.display()
                )));
            }
            if path.to_str().is_none() {
                return Err(crate::SandboxError::Policy(format!(
                    "{} isn't valid UTF-8",
                    path.display()
                )));
            }
        }
        Ok(())
    }
}

/// The real path of `path` whose last part may not exist yet: its folder
/// resolved, plus the name.
fn resolve_leaf(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = path.canonicalize() {
        return Some(real);
    }
    let name = path.file_name()?;
    let parent = path.parent()?.canonicalize().ok()?;
    Some(parent.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_resolved_through_symlinks_and_dots() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&link);
        policy.write_dir(&dir.path().join("real/../real"));
        assert_eq!(policy.write_dirs, vec![real.canonicalize().unwrap()]);
    }

    #[test]
    fn missing_folders_are_never_writable() {
        let dir = tempfile::tempdir().unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&dir.path().join("later"));
        assert!(policy.write_dirs.is_empty());
    }

    #[test]
    fn a_file_may_be_missing_but_its_folder_may_not() {
        let dir = tempfile::tempdir().unwrap();
        let mut policy = Policy::new();
        policy.write_file(&dir.path().join("state.json"));
        policy.write_file(&dir.path().join("nowhere/state.json"));
        assert_eq!(
            policy.write_files,
            vec![dir.path().canonicalize().unwrap().join("state.json")]
        );
    }

    #[test]
    fn denied_paths_cover_everything_below_them() {
        let mut policy = Policy::new();
        policy.deny_read(Path::new("/nonexistent-aitvaras/secret"));
        assert!(policy.is_read_denied(Path::new("/nonexistent-aitvaras/secret/key")));
        assert!(!policy.is_read_denied(Path::new("/nonexistent-aitvaras/secrets")));
    }

    #[test]
    fn a_writable_folder_is_carved_out_of_a_denied_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("state/projects/general")).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&root.join("state/projects/general"));
        policy.write_file(&root.join("state/cli.json"));
        policy.deny_read(&root.join("state"));
        assert!(policy.is_read_denied(&root.join("state/core.sqlite")));
        assert!(policy.is_read_denied(&root.join("state/projects/other")));
        assert!(!policy.is_read_denied(&root.join("state/projects/general/a.md")));
        assert!(!policy.is_read_denied(&root.join("state/cli.json")));
    }

    #[test]
    fn a_denied_folder_inside_a_writable_one_stays_denied() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".ssh")).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&root);
        policy.deny_read(&root.join(".ssh"));
        assert!(policy.is_read_denied(&root.join(".ssh/id_ed25519")));
        assert!(!policy.is_read_denied(&root.join("notes.md")));
    }

    #[test]
    fn a_protected_path_pins_the_folders_on_its_way() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("project/.git/hooks")).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&root.join("project"));
        policy.protect(&root.join("project/.git/hooks"));
        policy.protect(&root.join("project/.claude/commands"));
        assert_eq!(
            policy.ancestors_to_pin(&root.join("project/.git/hooks")),
            vec![root.join("project/.git")]
        );
        // Kept as given although missing: macOS covers it once created.
        assert!(
            policy
                .protect
                .contains(&root.join("project/.claude/commands"))
        );
        assert!(
            policy
                .ancestors_to_pin(&root.join("elsewhere/x"))
                .is_empty()
        );
        assert!(
            policy
                .ancestors_to_pin(&root.join("project/.mcp.json"))
                .is_empty()
        );

        // A project inside another writable folder is pinned too.
        policy.write_dir(&root);
        assert_eq!(
            policy.ancestors_to_pin(&root.join("project/.git/hooks")),
            vec![root.join("project"), root.join("project/.git")]
        );
    }

    #[test]
    fn a_protected_symlink_keeps_itself_and_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".githooks")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::os::unix::fs::symlink("../.githooks", root.join(".git/hooks")).unwrap();
        let mut policy = Policy::new();
        policy.protect(&root.join(".git/hooks"));
        assert_eq!(
            policy.protect,
            vec![root.join(".git/hooks"), root.join(".githooks")]
        );
    }

    #[test]
    fn relative_paths_are_refused() {
        let mut policy = Policy::new();
        policy.deny_read.push(PathBuf::from("relative"));
        assert!(policy.validate().is_err());
    }
}
