//! The path the kernel reports for a file, which is what sandbox rules and
//! opened attachments are compared with.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// The one path the kernel knows `path` by, or `None` when it doesn't
/// exist. Every path of a [`crate::Policy`] goes through it, so what is
/// compared with one must too.
pub fn real_path(path: &Path) -> Option<PathBuf> {
    let given = path.canonicalize().ok()?;
    #[cfg(target_os = "macos")]
    let given = macos::reported(&given);
    Some(given)
}

/// [`real_path`] for a path that may not exist yet: its nearest existing
/// folder resolved, plus the rest as given.
pub(crate) fn real_or_later(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|folder| {
            let real = real_path(folder)?;
            let rest = path.strip_prefix(folder).ok()?;
            Some(if rest.as_os_str().is_empty() {
                real
            } else {
                real.join(rest)
            })
        })
        .unwrap_or_else(|| path.to_path_buf())
}

/// Where `path` leads through a link to something that doesn't exist (yet),
/// if there is one on its way.
pub(crate) fn behind_dangling_link(path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|link| {
        let to = std::fs::read_link(link).ok()?;
        if link.exists() {
            return None;
        }
        let rest = path.strip_prefix(link).ok()?;
        // Collected again to drop a slash at the end, which an empty rest
        // or the link's own text leaves: with it, `read_link` would take
        // the next link for a folder and the chain would end there.
        Some(link.parent()?.join(to).join(rest).components().collect())
    })
}

/// The links `path` goes through, and the folders on its way that don't
/// exist, each below its real folder. `path` itself isn't one when it is
/// missing.
pub(crate) fn on_the_way(path: &Path) -> Vec<PathBuf> {
    // As many links as the systems follow themselves.
    const MAX_LINKS: usize = 40;
    let mut found = Vec::new();
    let mut at = PathBuf::from("/");
    let mut rest: VecDeque<OsString> = names(path).collect();
    while let Some(name) = rest.pop_front() {
        if name == ".." {
            at.pop();
            continue;
        }
        let next = at.join(&name);
        match std::fs::symlink_metadata(&next) {
            Ok(meta) if meta.is_symlink() => {
                let Ok(to) = std::fs::read_link(&next) else {
                    break;
                };
                found.push(real_path(&at).unwrap_or_else(|| at.clone()).join(name));
                if found.len() == MAX_LINKS {
                    break;
                }
                if to.is_absolute() {
                    at = PathBuf::from("/");
                }
                for name in names(&to).collect::<Vec<_>>().into_iter().rev() {
                    rest.push_front(name);
                }
            }
            Ok(_) => at = next,
            Err(_) => {
                let mut missing = real_path(&at).unwrap_or(at).join(name);
                for name in rest {
                    let next = missing.join(name);
                    found.push(std::mem::replace(&mut missing, next));
                }
                break;
            }
        }
    }
    found
}

/// The parts of `path` to walk through, without its root.
fn names(path: &Path) -> impl Iterator<Item = OsString> {
    path.components().filter_map(|part| match part {
        Component::Normal(name) => Some(name.to_owned()),
        Component::ParentDir => Some("..".into()),
        _ => None,
    })
}

/// `canonicalize` returns the case and Unicode form on disk, but leaves a
/// path below the data volume's own mount point (`/System/Volumes/Data`)
/// as it is, and a rule with that spelling matches nothing (#248). Only an
/// opened descriptor knows the other one. Nothing else is opened: macOS
/// may ask the user before an app opens a folder like Mail.
#[cfg(target_os = "macos")]
mod macos {
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use rustix::fs::{FileType, Mode, OFlags};

    const VOLUMES: &str = "/System/Volumes";

    pub(super) fn needs_opening(given: &Path) -> bool {
        given.starts_with(VOLUMES)
    }

    /// The path the kernel reports for a canonical one. One that can't be
    /// opened gets its folder resolved and keeps its name.
    pub(super) fn reported(given: &Path) -> PathBuf {
        if !needs_opening(given) {
            return given.to_path_buf();
        }
        if let Some(real) = from_descriptor(given) {
            return real;
        }
        match (given.parent(), given.file_name()) {
            (Some(parent), Some(name)) => reported(parent).join(name),
            _ => given.to_path_buf(),
        }
    }

    /// The path of `given` once opened. `None` for a file with several
    /// names: the system may answer with another of them, which would
    /// leave the given one out of the rule.
    pub(super) fn from_descriptor(given: &Path) -> Option<PathBuf> {
        // Only to ask for its name: no reading, no waiting for a named
        // pipe's other end, no download of a file kept in the cloud.
        let flags = OFlags::from_bits_retain(libc::O_EVTONLY as _)
            | OFlags::NONBLOCK
            | OFlags::NOCTTY
            | OFlags::CLOEXEC;
        let file = rustix::fs::open(given, flags, Mode::empty()).ok()?;
        let opened = rustix::fs::fstat(&file).ok()?;
        let is_dir = FileType::from_raw_mode(opened.st_mode).is_dir();
        if !is_dir && opened.st_nlink > 1 {
            return None;
        }
        let path = rustix::fs::getpath(&file).ok()?;
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(path.as_bytes())))
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// `path` as macOS also finds it, below the data volume.
    fn on_data(path: &Path) -> PathBuf {
        Path::new("/System/Volumes/Data").join(path.strip_prefix("/").expect("absolute"))
    }

    /// macOS may ask the user before an app opens one of these.
    #[test]
    fn private_folders_are_not_opened() {
        for path in ["/home/user/Library/Mail", "/home/user/.ssh", "/System"] {
            assert!(!macos::needs_opening(Path::new(path)), "{path}");
        }
        assert!(macos::needs_opening(&on_data(Path::new("/home/user"))));
    }

    /// A file with a second name keeps the one it was given under.
    #[test]
    fn a_file_with_two_names_keeps_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [first, second] = ["first", "second"].map(|name| root.join(name));
        std::fs::write(&first, "").unwrap();
        assert_eq!(
            macos::from_descriptor(&on_data(&first)),
            Some(first.clone())
        );
        std::fs::hard_link(&first, &second).unwrap();
        for file in [&first, &second] {
            assert_eq!(macos::from_descriptor(&on_data(file)), None);
            assert_eq!(real_path(&on_data(file)).as_ref(), Some(file));
        }
    }

    /// A folder this user can't open is resolved all the same.
    #[test]
    fn a_folder_that_cant_be_opened_is_resolved() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let closed = dir.path().canonicalize().unwrap().join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let opened = macos::from_descriptor(&on_data(&closed));
        let real = real_path(&on_data(&closed));
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(opened, None);
        assert_eq!(real, Some(closed));
    }

    /// Asking for a named pipe's path never waits for its other end.
    #[test]
    fn a_pipe_never_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().canonicalize().unwrap().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        assert_eq!(real_path(&on_data(&pipe)), Some(pipe));
    }
}
