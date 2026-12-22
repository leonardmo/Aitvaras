//! The path the kernel reports for a file, which is what sandbox rules and
//! opened attachments are compared with.

use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};

/// The one path the kernel knows `path` by, from an opened descriptor.
/// `canonicalize` isn't enough on macOS: it leaves a path below the data
/// volume's own mount point (`/System/Volumes/Data`) as it is, and
/// a rule with that spelling matches nothing (#248). `None` when `path`
/// doesn't exist.
pub(crate) fn real_path(path: &Path) -> Option<PathBuf> {
    let given = path.canonicalize().ok()?;
    Some(reported(&given))
}

/// [`real_path`] for a canonical path. One that can't be opened (macOS
/// guards some folders, like Mail) gets its folder resolved and keeps its
/// name.
fn reported(given: &Path) -> PathBuf {
    if let Some(real) = from_descriptor(given) {
        return real;
    }
    match (given.parent(), given.file_name()) {
        (Some(parent), Some(name)) => reported(parent).join(name),
        _ => given.to_path_buf(),
    }
}

/// The path of `given` once opened, or `None` when the system names none
/// that leads back to the same file. A file with several names has no one
/// path: the system may answer with another of them, which would leave the
/// given one out of the rule.
fn from_descriptor(given: &Path) -> Option<PathBuf> {
    // Only to ask for its name: no reading, no waiting for a named pipe's
    // other end, no download of a file kept in the cloud.
    #[cfg(target_vendor = "apple")]
    let access = OFlags::from_bits_retain(libc::O_EVTONLY as _);
    #[cfg(not(target_vendor = "apple"))]
    let access = OFlags::PATH;
    let flags = access | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let file = rustix::fs::open(given, flags, Mode::empty()).ok()?;
    let opened = rustix::fs::fstat(&file).ok()?;
    let is_dir = rustix::fs::FileType::from_raw_mode(opened.st_mode).is_dir();
    if !is_dir && opened.st_nlink > 1 {
        return None;
    }
    let real = name_of(&file)?;
    let named = rustix::fs::lstat(&real).ok()?;
    (real.is_absolute() && (named.st_dev, named.st_ino) == (opened.st_dev, opened.st_ino))
        .then_some(real)
}

#[cfg(target_vendor = "apple")]
fn name_of(file: &rustix::fd::OwnedFd) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let path = rustix::fs::getpath(file).ok()?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(path.as_bytes())))
}

#[cfg(not(target_vendor = "apple"))]
fn name_of(file: &rustix::fd::OwnedFd) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
}
