//! What one sandboxed process may touch. Paths are resolved (symlinks and
//! `..` removed) when they are added, because both kernels check the real
//! path: a symlink in the project that points outside it leads outside.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::real::{behind_dangling_link, real_or_later, real_path};

/// The network a sandboxed process gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Network {
    /// None at all.
    Off,
    /// Only the launch's proxy on loopback at this port. The proxy decides
    /// which hosts are reachable ([`crate::proxy`]).
    Proxy { port: u16 },
    /// It answers at this port and connects to nothing: the engine that
    /// runs local models. Neither system can hold it to loopback, only to
    /// the port (macOS lets a server on `0.0.0.0` pass as `localhost`), so
    /// whoever starts it has to choose loopback and check it.
    Serve { port: u16 },
}

/// A TCP port of this device that a sandboxed command may use besides its
/// [`Network`] ([`crate::ports`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPort {
    pub port: u16,
    /// It may listen there, too; else it only connects.
    pub serve: bool,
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
    /// Folders inside a denied folder that stay readable, never writable:
    /// a chat's own attachments inside Aitvaras's state folder. Unlike a
    /// writable folder, one outside every denied folder adds nothing,
    /// because reading is allowed there anyway.
    #[serde(default)]
    pub read_dirs: Vec<PathBuf>,
    /// Paths that stay read-only below a writable folder: files that run
    /// later, outside the sandbox (git hooks and config, shell startup
    /// files, a CLI's settings). Nothing may write, replace, move or delete
    /// them, nor move or delete the folders on the way to them from the
    /// writable folder. One that doesn't exist yet can't be created either:
    /// its first missing part is protected too ([`Policy::placeholders`]).
    pub protect: Vec<PathBuf>,
    /// What stands in for a protected path that doesn't exist at launch:
    /// its first missing part, as an empty folder or a harmless file. macOS
    /// refuses to create it by name; Linux can only make an existing path
    /// read-only, so there the launcher creates each placeholder before the
    /// process starts and removes it afterwards
    /// ([`crate::placeholder::Placeholders`]).
    #[serde(default)]
    pub placeholders: Vec<Placeholder>,
    /// Every path given to [`Policy::protect`], its folder resolved, and
    /// what it would be: which of them are missing is decided again when the
    /// launch starts.
    #[serde(skip)]
    wanted: Vec<(PathBuf, Missing)>,
    /// Inside a container whose own confinement is the outer wall (the
    /// server image sets `AITVARAS_SANDBOX=container`, [`container_mode`]):
    /// Linux skips the user, mount and PID namespace, which a container
    /// with Docker's default confinement can't create. Files, network and
    /// syscalls stay restricted (Landlock, seccomp, the proxy); protected
    /// paths stay writable, except [`Policy::locked`] ones, and processes
    /// the agent leaves behind aren't ended with the launch (D31).
    #[serde(default)]
    pub container: bool,
    /// Protected paths that must stay read-only in container mode too,
    /// because every later launch loads them (a CLI's own settings). There
    /// the container must already hold them read-only for this user
    /// ([`crate::locked::check`]), or the launch is refused.
    #[serde(default)]
    pub locked: Vec<PathBuf>,
    /// What decides where a denied or protected path leads: the links on its way, and
    /// its missing folders. In a writable folder such a link can't be
    /// removed or replaced, and (macOS) a missing folder can't be created,
    /// since a link could be. Linux leaves a folder around a denied path
    /// without new entries anyway.
    #[serde(default)]
    pub on_the_way: Vec<PathBuf>,
    pub network: Network,
    /// macOS only: elsewhere [`crate::wrap`] refuses them.
    #[serde(default)]
    pub ports: Vec<LocalPort>,
    /// macOS only, like the ports: a word nobody else knows, by which
    /// [`crate::spawn::is_marked`] finds what runs in this sandbox. Letters
    /// and digits.
    #[serde(default)]
    pub mark: Option<String>,
    /// It may compute on the GPU (macOS: Metal). It never opens a window.
    #[serde(default)]
    pub gpu: bool,
}

/// Whether this process runs in a container that asked for container
/// mode (`AITVARAS_SANDBOX=container` in its own environment, set by the
/// server image; an agent can't change it). Linux only, and only inside a
/// container (Docker's or Podman's marker file): set on a host, it
/// changes nothing, so it can't switch the namespaces off there.
pub fn container_mode() -> bool {
    container_mode_in(
        Path::new("/"),
        std::env::var_os("AITVARAS_SANDBOX").as_deref(),
    )
}

/// [`container_mode`] for a root folder and a variable's value (tests).
pub fn container_mode_in(root: &Path, value: Option<&std::ffi::OsStr>) -> bool {
    cfg!(target_os = "linux")
        && value.is_some_and(|value| value == "container")
        && (root.join(".dockerenv").exists() || root.join("run/.containerenv").exists())
}

/// What a missing protected path would be, so a placeholder for it is
/// harmless to everything that reads it outside the sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// An empty folder.
    Folder,
    /// A file with these contents: empty, `{}` for JSON, `.` for git's
    /// `commondir` (which git can't read empty).
    File(&'static str),
}

/// A placeholder for a protected path that doesn't exist yet
/// ([`Policy::placeholders`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placeholder {
    pub path: PathBuf,
    /// The file's contents, or `None` for an empty folder.
    pub contents: Option<String>,
}

/// How many links the system follows on the way to one path.
const KERNEL_LINKS: usize = 40;

/// How many links to something missing are followed one after another.
const MAX_LINKS: usize = 8;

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
            read_dirs: Vec::new(),
            protect: Vec::new(),
            placeholders: Vec::new(),
            wanted: Vec::new(),
            container: container_mode(),
            locked: Vec::new(),
            on_the_way: Vec::new(),
            network: Network::Off,
            ports: Vec::new(),
            mark: None,
            gpu: false,
        }
    }

    /// Allows writing in `dir`. A folder that doesn't exist is skipped:
    /// a rule for a path that appears later could be a symlink planted to
    /// widen it. It is allowed, like every path here, under the path the
    /// kernel reports ([`crate::real_path`]).
    pub fn write_dir(&mut self, dir: &Path) -> &mut Self {
        match real_path(dir) {
            Some(real) => self.write_real_dir(real),
            None => self,
        }
    }

    /// [`Policy::write_dir`] for a path [`crate::real_path`] gave, which
    /// isn't resolved again: whoever checked it allows that very path, not
    /// where a link that has taken its place since leads. The kernel's rules
    /// don't follow one either.
    pub fn write_real_dir(&mut self, real: PathBuf) -> &mut Self {
        if std::fs::symlink_metadata(&real).is_ok_and(|meta| meta.is_dir())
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

    /// Denies reading `path` and everything below it. It is
    /// denied under the path the kernel reports ([`crate::real`]), also when
    /// it doesn't exist yet, so one created later is covered on macOS;
    /// Linux only knows existing paths. What decides where it leads is
    /// kept too ([`Policy::on_the_way`]).
    pub fn deny_read(&mut self, path: &Path) -> &mut Self {
        self.keep_the_way(path);
        // A link to something missing, such as a volume that isn't mounted,
        // is denied as itself and as its target. Links can lead in a circle.
        let mut next = Some(path.to_path_buf());
        for _ in 0..MAX_LINKS {
            let Some(path) = next else { break };
            let real = real_or_later(&path);
            if !self.deny_read.contains(&real) {
                self.deny_read.push(real);
            }
            next = behind_dangling_link(&path);
        }
        self
    }

    fn keep_the_way(&mut self, path: &Path) {
        for part in crate::real::on_the_way(path) {
            if !self.on_the_way.contains(&part) {
                self.on_the_way.push(part);
            }
        }
    }

    /// Keeps `dir` readable (and only readable) even inside a denied
    /// folder ([`Policy::read_dirs`]). Like [`Policy::write_dir`], a
    /// folder that doesn't exist is skipped, so a path that appears later
    /// can't be a planted symlink.
    pub fn read_dir(&mut self, dir: &Path) -> &mut Self {
        if let Some(real) = real_path(dir)
            && real.is_dir()
            && !self.read_dirs.contains(&real)
        {
            self.read_dirs.push(real);
        }
        self
    }

    /// Keeps `path` read-only even below a writable folder (see
    /// [`Policy::protect`]). A symlink is kept as itself (its folder
    /// resolved), so it can't be swapped, and as its target, and so are the
    /// links in between ([`Policy::on_the_way`]). A path (or a
    /// symlink's target) that doesn't exist gets its first missing part
    /// protected as well, with a placeholder that is `missing` when that
    /// part is the path itself and an empty folder otherwise.
    pub fn protect(&mut self, path: &Path, missing: Missing) -> &mut Self {
        self.keep_the_way(path);
        let link = path
            .parent()
            .and_then(real_path)
            .zip(path.file_name())
            .map(|(parent, name)| parent.join(name))
            .unwrap_or_else(|| real_or_later(path));
        let real = resolve_leaf(path);
        let wanted = link.clone();
        let mut entries: Vec<PathBuf> = std::iter::once(link).chain(real).collect();
        entries.extend(self.stand_in(path, missing, &|_| false));
        for entry in entries {
            if !self.protect.contains(&entry) {
                self.protect.push(entry);
            }
        }
        self.wanted.push((wanted, missing));
        self
    }

    /// Returns what `path` leads to, to protect it. If that is missing, it
    /// is the first missing part, and its placeholder is added. What `made`
    /// says yes to counts as missing.
    fn stand_in(
        &mut self,
        path: &Path,
        missing: Missing,
        made: &dyn Fn(&Path) -> bool,
    ) -> Option<PathBuf> {
        let (first, is_target) = match walk(path, made)? {
            End::There(end) => return Some(end),
            End::Missing(first, is_target) => (first, is_target),
        };
        let contents = match missing {
            Missing::File(text) if is_target => Some(text.to_owned()),
            _ => None,
        };
        if !self.placeholders.iter().any(|p| p.path == first) {
            self.placeholders.push(Placeholder {
                path: first.clone(),
                contents,
            });
        }
        Some(first)
    }

    /// Decides again, when the launch starts, which protected paths are
    /// missing. One that exists only as the placeholder another running
    /// launch made (`made`) is missing: it goes with that launch, unless
    /// this one holds it too. Outside the writable folders nothing can be
    /// created, so nothing needs to stand there.
    pub(crate) fn renew_placeholders(&mut self, made: &dyn Fn(&Path) -> bool) {
        self.placeholders.clear();
        for (path, missing) in self.wanted.clone() {
            // A folder may have become a link since.
            self.keep_the_way(&path);
            if let Some(first) = self.stand_in(&path, missing, made)
                && !self.protect.contains(&first)
            {
                self.protect.push(first);
            }
        }
        let mut placeholders = std::mem::take(&mut self.placeholders);
        placeholders.retain(|p| self.writable_root(&p.path).is_some());
        self.placeholders = placeholders;
    }

    /// [`Policy::protect`], and in container mode a launch is refused
    /// unless the container already holds `path` read-only
    /// ([`Policy::locked`]).
    pub fn protect_locked(&mut self, path: &Path, missing: Missing) -> &mut Self {
        self.protect(path, missing);
        let link = path
            .parent()
            .and_then(real_path)
            .zip(path.file_name())
            .map(|(parent, name)| parent.join(name))
            .unwrap_or_else(|| real_or_later(path));
        if !self.locked.contains(&link) {
            self.locked.push(link);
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

    /// Every writable folder, and the folders between it and the writable
    /// one around it. Whoever moves one away can put a link in its place,
    /// and the next launch would be allowed to write where that leads.
    pub fn folders_to_keep(&self) -> Vec<PathBuf> {
        let mut keep: Vec<PathBuf> = Vec::new();
        for dir in &self.write_dirs {
            for dir in self.ancestors_to_pin(dir).into_iter().chain([dir.clone()]) {
                if !keep.contains(&dir) {
                    keep.push(dir);
                }
            }
        }
        keep
    }

    /// The [`Policy::on_the_way`] entries below a writable folder; the
    /// others can't be changed anyway.
    pub fn ways_to_keep(&self) -> impl Iterator<Item = &PathBuf> {
        self.on_the_way
            .iter()
            .filter(|path| self.writable_root(path).is_some())
    }

    /// Whether `path` (resolved) is denied for reading.
    pub fn is_read_denied(&self, path: &Path) -> bool {
        self.deny_read.iter().any(|denied| {
            path.starts_with(denied)
                && !self
                    .carved_out(denied)
                    .chain(self.readable_in(denied))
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

    /// The denied folders above one carved out of them, from the denied
    /// path itself down.
    pub fn ways_to_carved(&self) -> Vec<PathBuf> {
        let mut ways: Vec<PathBuf> = Vec::new();
        for denied in &self.deny_read {
            for carved in self.carved_out(denied).chain(self.readable_in(denied)) {
                for dir in carved.ancestors().skip(1) {
                    if !dir.starts_with(denied) {
                        break;
                    }
                    if !ways.iter().any(|known| known == dir) {
                        ways.push(dir.to_owned());
                    }
                }
            }
        }
        ways
    }

    /// The read-only folders strictly inside `denied`
    /// ([`Policy::read_dirs`]).
    pub fn readable_in<'a>(&'a self, denied: &'a Path) -> impl Iterator<Item = &'a PathBuf> {
        self.read_dirs
            .iter()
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
            .chain(&self.read_dirs)
            .chain(&self.protect)
            .chain(&self.locked)
            .chain(&self.on_the_way)
            .chain(self.placeholders.iter().map(|p| &p.path));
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

/// Where the way to a path ends, with the folder before it resolved.
enum End {
    /// Everything on the way exists. Also a file where the way needs a
    /// folder, which the system itself doesn't open (behind a link that ends
    /// in `/`, or with more of the way left): a folder could take the file's
    /// place.
    There(PathBuf),
    /// The first part that is missing, and whether it is what the path
    /// itself leads to.
    Missing(PathBuf, bool),
}

/// Follows the way to `path`, through links one after another too. What
/// `made` says yes to counts as missing. `None` when the links lead in a
/// circle: nothing can be created through one.
fn walk(path: &Path, made: &dyn Fn(&Path) -> bool) -> Option<End> {
    let parts = |path: &Path| -> Vec<PathBuf> {
        let parts = path.components().rev();
        parts.map(|part| PathBuf::from(part.as_os_str())).collect()
    };
    // What is left of the way, the next part last.
    let mut rest = parts(path);
    let mut at = PathBuf::new();
    let mut links = 0;
    while let Some(part) = rest.pop() {
        if part.as_os_str() == ".." {
            at.pop();
            continue;
        }
        // The root replaces what came before it.
        let next = at.join(&part);
        let meta = std::fs::symlink_metadata(&next);
        if meta
            .as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotADirectory)
        {
            break;
        }
        if meta.is_err() || made(&next) {
            let first = real_path(&at)?.join(part);
            return Some(End::Missing(first, rest.is_empty()));
        }
        if let Ok(to) = std::fs::read_link(&next) {
            links += 1;
            if links > KERNEL_LINKS {
                return None;
            }
            rest.extend(parts(&to));
        } else {
            at = next;
        }
    }
    real_path(&at).map(End::There)
}

/// The real path of `path` whose last part may not exist yet: its folder
/// resolved, plus the name.
fn resolve_leaf(path: &Path) -> Option<PathBuf> {
    if let Some(real) = real_path(path) {
        return Some(real);
    }
    let name = path.file_name()?;
    let parent = real_path(path.parent()?)?;
    Some(parent.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The path was checked before; a link there now took its place.
    #[test]
    fn a_checked_folder_isnt_resolved_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (target, link) = (root.join("target"), root.join("link"));
        std::fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut policy = Policy::new();
        policy.write_real_dir(link);
        assert!(policy.write_dirs.is_empty());
        policy.write_real_dir(target.clone());
        assert_eq!(policy.write_dirs, vec![target]);
    }

    #[test]
    fn container_mode_needs_a_container() {
        let root = tempfile::tempdir().unwrap();
        let on = Some(std::ffi::OsStr::new("container"));
        // Set on a host, the variable changes nothing.
        assert!(!container_mode_in(root.path(), on));
        std::fs::write(root.path().join(".dockerenv"), "").unwrap();
        assert_eq!(
            container_mode_in(root.path(), on),
            cfg!(target_os = "linux")
        );
        assert!(!container_mode_in(root.path(), None));
        assert!(!container_mode_in(
            root.path(),
            Some(std::ffi::OsStr::new("1"))
        ));
    }

    #[test]
    fn locked_paths_are_protected_too() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&home);
        policy.protect_locked(&home.join("settings.json"), Missing::File("{}"));
        assert_eq!(policy.locked, vec![home.join("settings.json")]);
        assert!(policy.protect.contains(&home.join("settings.json")));
    }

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
    fn a_read_only_folder_is_carved_out_of_a_denied_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("state/attachments/a")).unwrap();
        std::fs::create_dir_all(root.join("state/attachments/b")).unwrap();
        let mut policy = Policy::new();
        policy.deny_read(&root.join("state"));
        policy.read_dir(&root.join("state/attachments/a"));
        // A folder that doesn't exist yet is never added.
        policy.read_dir(&root.join("state/attachments/later"));
        assert_eq!(policy.read_dirs, vec![root.join("state/attachments/a")]);
        assert!(!policy.is_read_denied(&root.join("state/attachments/a/shot.png")));
        assert!(policy.is_read_denied(&root.join("state/attachments/b/shot.png")));
        assert!(policy.is_read_denied(&root.join("state/core.sqlite")));
        // Never writable.
        assert_eq!(
            policy.writable_root(&root.join("state/attachments/a/x")),
            None
        );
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
        policy.protect(&root.join("project/.git/hooks"), Missing::Folder);
        policy.protect(&root.join("project/.claude/commands"), Missing::Folder);
        assert_eq!(
            policy.ancestors_to_pin(&root.join("project/.git/hooks")),
            vec![root.join("project/.git")]
        );
        // Kept as given although missing, and so is its first missing part.
        assert!(
            policy
                .protect
                .contains(&root.join("project/.claude/commands"))
        );
        assert!(policy.protect.contains(&root.join("project/.claude")));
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
        policy.protect(&root.join(".git/hooks"), Missing::Folder);
        assert_eq!(
            policy.protect,
            vec![root.join(".git/hooks"), root.join(".githooks")]
        );
        assert!(policy.placeholders.is_empty());
    }

    #[test]
    fn a_file_behind_a_link_for_a_folder_is_protected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("x"), "").unwrap();
        std::fs::create_dir(root.join(".claude")).unwrap();
        std::os::unix::fs::symlink("../x/", root.join(".claude/skills")).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&root);
        policy.protect(&root.join(".claude/skills"), Missing::Folder);
        assert!(policy.protect.contains(&root.join("x")), "{policy:?}");
        assert!(policy.placeholders.is_empty());
    }

    #[test]
    fn a_missing_path_gets_a_placeholder_for_its_first_missing_part() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".claude/skills")).unwrap();
        std::fs::create_dir_all(root.join("wt/.git")).unwrap();
        std::os::unix::fs::symlink("../.githooks", root.join("wt/.git/hooks")).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&root);
        policy.protect(&root.join(".mcp.json"), Missing::File("{}"));
        policy.protect(&root.join(".git/commondir"), Missing::File("."));
        policy.protect(&root.join(".claude/settings.json"), Missing::File("{}"));
        policy.protect(&root.join(".codex/config.toml"), Missing::File(""));
        policy.protect(&root.join(".vscode"), Missing::Folder);
        // A symlink whose target is missing: the target's first missing
        // part stands in.
        policy.protect(&root.join("wt/.git/hooks"), Missing::Folder);
        // An existing path needs none.
        policy.protect(&root.join(".claude/skills"), Missing::Folder);

        let placeholder = |path: &str, contents: Option<&str>| Placeholder {
            path: root.join(path),
            contents: contents.map(str::to_owned),
        };
        assert_eq!(
            policy.placeholders,
            vec![
                placeholder(".mcp.json", Some("{}")),
                placeholder(".git/commondir", Some(".")),
                placeholder(".claude/settings.json", Some("{}")),
                // Not the file: the folder it would be in.
                placeholder(".codex", None),
                placeholder(".vscode", None),
                placeholder("wt/.githooks", None),
            ]
        );
        for p in &policy.placeholders {
            assert!(policy.protect.contains(&p.path), "{}", p.path.display());
        }
        // Their existing folders are pinned like any protected path's.
        assert_eq!(
            policy.ancestors_to_pin(&root.join(".claude/settings.json")),
            vec![root.join(".claude")]
        );
        policy.validate().unwrap();
    }

    /// macOS finds a folder under any case and either Unicode form of its
    /// name, and below the data volume's own mount point (#248). The policy
    /// has to compare the one path the kernel reports.
    #[cfg(target_os = "macos")]
    #[test]
    fn other_spellings_of_a_folder_are_the_same_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        // On disk with a composed a-umlaut.
        let state = root.join("Zust\u{e4}nde");
        std::fs::create_dir_all(state.join("Projects/General/.git")).unwrap();
        std::fs::create_dir_all(state.join("Attachments/A")).unwrap();
        std::fs::write(state.join("Key"), "").unwrap();
        for other in [
            root.join("zust\u{e4}nde"),
            root.join("ZUST\u{c4}NDE"),
            root.join("Zusta\u{308}nde"),
            root.join("zusta\u{308}nde"),
            Path::new("/System/Volumes/Data").join(state.strip_prefix("/").unwrap()),
        ] {
            assert!(other.exists(), "this volume doesn't know {other:?}");
            // A project's folder is given in its own spelling.
            let project = root.join("zust\u{e4}nde");
            let mut policy = Policy::new();
            policy.deny_read(&other);
            policy.deny_read(&other.join("key"));
            // Missing for now: its folder still counts.
            policy.deny_read(&other.join("later"));
            policy.deny_read(&other.join("no/such/key"));
            policy.write_dir(&project.join("projects/general"));
            policy.write_file(&project.join("projects/cli.json"));
            policy.read_dir(&other.join("attachments/a"));
            policy.protect(
                &project.join("projects/general/.git/hooks"),
                Missing::Folder,
            );
            assert_eq!(
                policy.deny_read,
                vec![
                    state.clone(),
                    state.join("Key"),
                    state.join("later"),
                    state.join("no/such/key")
                ],
                "{other:?}"
            );
            assert!(policy.is_read_denied(&state.join("core.sqlite")));
            // What is carved out of it still is, and only that.
            let general = state.join("Projects/General");
            assert!(!policy.is_read_denied(&general.join("a.md")));
            assert!(!policy.is_read_denied(&state.join("Projects/cli.json")));
            assert!(!policy.is_read_denied(&state.join("Attachments/A/shot.png")));
            assert!(policy.is_read_denied(&state.join("Attachments/B/shot.png")));
            // Protected paths below it are pinned.
            let hooks = general.join(".git/hooks");
            assert!(policy.protect.contains(&hooks), "{:?}", policy.protect);
            assert_eq!(policy.ancestors_to_pin(&hooks), vec![general.join(".git")]);
        }
    }

    /// A path denied before its folders exist is covered once they do,
    /// also when it was given through a link.
    #[test]
    fn a_path_denied_before_it_exists_is_covered_later() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("home")).unwrap();
        std::os::unix::fs::symlink(root.join("home"), root.join("link")).unwrap();
        let mut policy = Policy::new();
        policy.deny_read(&root.join("link/.config/gh/hosts.yml"));
        assert!(policy.is_read_denied(&root.join("home/.config/gh/hosts.yml")));
        assert!(!policy.is_read_denied(&root.join("home/.config/gh/config.yml")));
    }

    /// A denied link whose target appears later (a volume mounted while an
    /// agent runs) is covered under both names.
    #[test]
    fn a_denied_link_to_something_missing_covers_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let link = |to: &str, name: &str| {
            std::os::unix::fs::symlink(to, root.join(name)).unwrap();
        };
        link("second", "first");
        link("vault/passwords", "second");
        link("circle", "circle");
        let mut policy = Policy::new();
        policy.deny_read(&root.join("first/store"));
        policy.deny_read(&root.join("circle"));
        for denied in ["first/store", "second/store", "vault/passwords/store"] {
            assert!(policy.is_read_denied(&root.join(denied).join("key")));
        }
        assert!(!policy.is_read_denied(&root.join("vault/other")));
        // The link itself, with nothing below it, and a link whose text
        // ends in a slash.
        link("second/", "slash");
        for name in ["first", "slash"] {
            let mut policy = Policy::new();
            policy.deny_read(&root.join(name));
            for denied in [name, "second", "vault/passwords"] {
                assert!(policy.deny_read.contains(&root.join(denied)), "{denied}");
                assert!(policy.is_read_denied(&root.join(denied).join("key")));
            }
        }
        assert!(policy.is_read_denied(&root.join("circle")));
    }

    #[test]
    fn relative_paths_are_refused() {
        let mut policy = Policy::new();
        policy.deny_read.push(PathBuf::from("relative"));
        assert!(policy.validate().is_err());
    }
}
