//! The protected paths' watch from outside the sandbox (D31).
//!
//! Seatbelt and the Linux helper's read-only mounts cover the protected
//! paths that exist when a launch starts. What they can't cover is a path
//! that appears later: on Linux a mount needs an existing path; on both a
//! folder built elsewhere and renamed into place brings its contents along,
//! and a new symlink on the way points the path somewhere writable. So for
//! the launch's lifetime a [`Guard`] looks at exactly those paths: protected
//! paths missing at launch, protected symlinks, and missing folders on the
//! way to a protected path. Whatever appears there (or a symlink that
//! changes) is renamed to `<name>.aitvaras-blocked` at once and remembered.
//!
//! It never follows a symlink on the way: it opens each folder from the
//! writable root with `O_NOFOLLOW` and renames inside that folder, so an
//! agent can't point the rename anywhere else.

use std::ffi::{CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::policy::Policy;

/// How often the watched paths are checked.
const INTERVAL: Duration = Duration::from_millis(100);
/// The suffix a blocked path gets.
pub const BLOCKED_SUFFIX: &str = ".aitvaras-blocked";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Watch {
    /// A protected path that didn't exist at launch.
    Missing { root: PathBuf, path: PathBuf },
    /// A protected path that was a symlink to `target` at launch.
    Symlink {
        root: PathBuf,
        path: PathBuf,
        target: PathBuf,
    },
    /// A folder on the way to a protected path that didn't exist at launch:
    /// it may appear as a folder, never as a symlink.
    Folder { root: PathBuf, path: PathBuf },
}

/// What a guard blocked, in order.
type Blocked = Arc<(Mutex<Vec<PathBuf>>, Condvar)>;

/// A running watch. It stops when dropped, after one last check.
#[derive(Debug)]
pub struct Guard {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    blocked: Blocked,
}

impl Guard {
    /// Starts watching `policy`'s protected paths that the sandbox can't
    /// cover itself, or returns `None` when there are none.
    pub fn start(policy: &Policy) -> Option<Self> {
        let watches = watches(policy);
        if watches.is_empty() {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let blocked: Blocked = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let thread = {
            let stop = stop.clone();
            let blocked = blocked.clone();
            std::thread::Builder::new()
                .name("aitvaras-sandbox-guard".into())
                .spawn(move || {
                    let mut watches = watches;
                    while !stop.load(Ordering::Relaxed) {
                        check(&mut watches, &blocked);
                        std::thread::park_timeout(INTERVAL);
                    }
                    // Once more after the launch ended: nothing it did
                    // just before stays.
                    check(&mut watches, &blocked);
                })
                .ok()?
        };
        Some(Self {
            stop,
            thread: Some(thread),
            blocked,
        })
    }

    /// The paths blocked so far (their names before the rename).
    pub fn blocked(&self) -> Vec<PathBuf> {
        lock(&self.blocked.0).clone()
    }

    /// Waits until `path` was blocked, at most `timeout`. Tests.
    pub fn wait_blocked(&self, path: &Path, timeout: Duration) -> bool {
        let (list, changed) = &*self.blocked;
        let guard = lock(list);
        let (guard, _) = changed
            .wait_timeout_while(guard, timeout, |list| !list.iter().any(|p| p == path))
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.iter().any(|p| p == path)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn watches(policy: &Policy) -> Vec<Watch> {
    let mut out: Vec<Watch> = Vec::new();
    let mut push = |watch: Watch| {
        if !out.contains(&watch) {
            out.push(watch);
        }
    };
    for path in &policy.protect {
        let Some(root) = policy.writable_root(path).map(Path::to_path_buf) else {
            continue;
        };
        if path == &root {
            continue;
        }
        for folder in policy.ancestors_to_pin(path) {
            if std::fs::symlink_metadata(&folder).is_err() {
                push(Watch::Folder {
                    root: root.clone(),
                    path: folder,
                });
            }
        }
        match std::fs::symlink_metadata(path) {
            Err(_) => push(Watch::Missing {
                root,
                path: path.clone(),
            }),
            Ok(meta) if meta.file_type().is_symlink() => {
                if let Ok(target) = std::fs::read_link(path) {
                    push(Watch::Symlink {
                        root,
                        path: path.clone(),
                        target,
                    });
                }
            }
            Ok(_) => {}
        }
    }
    // Folders first: a new symlink on the way is removed before anything
    // is looked up through it.
    out.sort_by_key(|watch| !matches!(watch, Watch::Folder { .. }));
    out
}

fn check(watches: &mut [Watch], blocked: &Blocked) {
    for watch in watches.iter_mut() {
        let (root, path, bad) = match watch {
            Watch::Folder { root, path } => {
                let bad =
                    std::fs::symlink_metadata(&*path).is_ok_and(|meta| !meta.file_type().is_dir());
                (root.clone(), path.clone(), bad)
            }
            Watch::Missing { root, path } => {
                let bad = std::fs::symlink_metadata(&*path).is_ok();
                (root.clone(), path.clone(), bad)
            }
            Watch::Symlink { root, path, target } => {
                let bad = match std::fs::symlink_metadata(&*path) {
                    Err(_) => false,
                    Ok(meta) => {
                        !meta.file_type().is_symlink()
                            || std::fs::read_link(&*path).ok().as_ref() != Some(target)
                    }
                };
                (root.clone(), path.clone(), bad)
            }
        };
        if bad && quarantine(&root, &path) {
            let (list, changed) = &**blocked;
            lock(list).push(path.clone());
            changed.notify_all();
            // Gone now: anything that appears there later is blocked too.
            if let Watch::Symlink { .. } = watch {
                *watch = Watch::Missing { root, path };
            }
        }
    }
}

/// Renames `path` to `<name>.aitvaras-blocked` (or `…-2` and so on) inside
/// its own folder, opened from `root` without following any symlink. False
/// when the folder can't be reached that way (a symlink on the way, which
/// its own watch handles) or the rename fails.
#[allow(unsafe_code)]
fn quarantine(root: &Path, path: &Path) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    let Ok(below) = parent.strip_prefix(root) else {
        return false;
    };
    let Some(dir) = open_dir(root, below) else {
        return false;
    };
    let Ok(from) = CString::new(name.as_bytes()) else {
        return false;
    };
    for attempt in 1..100 {
        let mut new_name = name.to_os_string();
        new_name.push(BLOCKED_SUFFIX);
        if attempt > 1 {
            new_name.push(format!("-{attempt}"));
        }
        let Ok(to) = CString::new(new_name.as_bytes()) else {
            return false;
        };
        // SAFETY: `dir` is an open folder descriptor; both names are
        // NUL-terminated single path components that outlive the call.
        let exists = unsafe {
            let mut stat: libc::stat = std::mem::zeroed();
            libc::fstatat(dir.0, to.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) == 0
        };
        if exists {
            continue;
        }
        // SAFETY: as above.
        return unsafe { libc::renameat(dir.0, from.as_ptr(), dir.0, to.as_ptr()) } == 0;
    }
    false
}

/// An open folder descriptor, closed when dropped.
struct Dir(libc::c_int);

impl Drop for Dir {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the descriptor is ours and closed once.
        unsafe {
            libc::close(self.0);
        }
    }
}

/// Opens `root/below` one component at a time, refusing symlinks.
#[allow(unsafe_code)]
fn open_dir(root: &Path, below: &Path) -> Option<Dir> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let c_root = CString::new(root.as_os_str().as_bytes()).ok()?;
    // SAFETY: a NUL-terminated path that outlives the call.
    let fd = unsafe { libc::open(c_root.as_ptr(), flags) };
    if fd < 0 {
        return None;
    }
    let mut dir = Dir(fd);
    for component in below.components() {
        let name: &OsStr = component.as_os_str();
        if name == "." || name == ".." {
            return None;
        }
        let c = CString::new(name.as_bytes()).ok()?;
        // SAFETY: `dir` is an open folder; `c` is one NUL-terminated
        // component that outlives the call.
        let fd = unsafe { libc::openat(dir.0, c.as_ptr(), flags) };
        if fd < 0 {
            return None;
        }
        dir = Dir(fd);
    }
    Some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        policy: Policy,
    }

    fn fixture(protect: &[&str]) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let mut policy = Policy::new();
        policy.write_dir(&root);
        for path in protect {
            policy.protect(&root.join(path));
        }
        Fixture {
            _dir: dir,
            root,
            policy,
        }
    }

    #[test]
    fn nothing_to_watch_starts_nothing() {
        let f = fixture(&[]);
        assert!(Guard::start(&f.policy).is_none());
        // An existing protected file is the sandbox's own job.
        std::fs::write(f.root.join(".git/config"), "").unwrap();
        let mut policy = f.policy.clone();
        policy.protect(&f.root.join(".git/config"));
        assert!(Guard::start(&policy).is_none());
    }

    #[test]
    fn a_protected_file_that_appears_is_renamed_away() {
        let f = fixture(&[".git/commondir"]);
        let guard = Guard::start(&f.policy).unwrap();
        std::fs::write(f.root.join(".git/commondir"), "evil").unwrap();
        assert!(guard.wait_blocked(&f.root.join(".git/commondir"), WAIT));
        assert!(!f.root.join(".git/commondir").exists());
        assert_eq!(
            std::fs::read_to_string(f.root.join(".git/commondir.aitvaras-blocked")).unwrap(),
            "evil"
        );
        // And again: the second one gets its own name.
        std::fs::write(f.root.join(".git/commondir"), "again").unwrap();
        let deadline = std::time::Instant::now() + WAIT;
        while guard.blocked().len() < 2 && std::time::Instant::now() < deadline {
            std::thread::park_timeout(INTERVAL);
        }
        assert!(f.root.join(".git/commondir.aitvaras-blocked-2").exists());
    }

    #[test]
    fn a_folder_renamed_into_place_is_caught_by_its_contents() {
        let f = fixture(&[".claude/settings.json"]);
        let guard = Guard::start(&f.policy).unwrap();
        std::fs::create_dir(f.root.join("built")).unwrap();
        std::fs::write(f.root.join("built/settings.json"), "{}").unwrap();
        std::fs::rename(f.root.join("built"), f.root.join(".claude")).unwrap();
        assert!(guard.wait_blocked(&f.root.join(".claude/settings.json"), WAIT));
        assert!(!f.root.join(".claude/settings.json").exists());
    }

    #[test]
    fn a_new_symlink_on_the_way_is_renamed_away() {
        let f = fixture(&[".codex/config.toml"]);
        let guard = Guard::start(&f.policy).unwrap();
        std::fs::create_dir(f.root.join("elsewhere")).unwrap();
        std::fs::write(f.root.join("elsewhere/config.toml"), "notify = []").unwrap();
        std::os::unix::fs::symlink("elsewhere", f.root.join(".codex")).unwrap();
        assert!(guard.wait_blocked(&f.root.join(".codex"), WAIT));
        assert!(!f.root.join(".codex/config.toml").exists());
        // The file it pointed at is left alone.
        assert!(f.root.join("elsewhere/config.toml").exists());
    }

    #[test]
    fn a_swapped_symlink_is_renamed_away() {
        let f = fixture(&[]);
        std::fs::create_dir(f.root.join(".githooks")).unwrap();
        std::os::unix::fs::symlink("../.githooks", f.root.join(".git/hooks")).unwrap();
        let mut policy = f.policy.clone();
        policy.protect(&f.root.join(".git/hooks"));
        let guard = Guard::start(&policy).unwrap();
        std::fs::remove_file(f.root.join(".git/hooks")).unwrap();
        std::fs::create_dir(f.root.join(".git/hooks")).unwrap();
        assert!(guard.wait_blocked(&f.root.join(".git/hooks"), WAIT));
        assert!(f.root.join(".git/hooks.aitvaras-blocked").is_dir());
    }

    #[test]
    fn the_rename_never_follows_a_symlink_out() {
        let f = fixture(&[".claude/settings.json"]);
        let outside = f.root.parent().unwrap().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("settings.json"), "mine").unwrap();
        // `.claude` is a symlink out of the project: the folder watch
        // renames the link; the file it points at stays where it is.
        std::os::unix::fs::symlink(&outside, f.root.join(".claude")).unwrap();
        assert!(!quarantine(&f.root, &f.root.join(".claude/settings.json")));
        assert_eq!(
            std::fs::read_to_string(outside.join("settings.json")).unwrap(),
            "mine"
        );
    }
}
