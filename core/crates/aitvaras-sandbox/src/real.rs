//! The path the kernel reports for a file, which is what sandbox rules and
//! opened attachments are compared with.

use std::path::{Path, PathBuf};

/// The one path the kernel knows `path` by, or `None` when it doesn't
/// exist.
pub(crate) fn real_path(path: &Path) -> Option<PathBuf> {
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

    /// The path the kernel reports for a canonical one. One that can't be
    /// opened gets its folder resolved and keeps its name.
    pub(super) fn reported(given: &Path) -> PathBuf {
        if !given.starts_with(VOLUMES) {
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
