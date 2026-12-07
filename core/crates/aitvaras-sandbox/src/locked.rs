//! Container mode's stand-in for read-only mounts ([`crate::Policy::locked`]):
//! without a mount namespace, a path stays read-only only if this user
//! can't change it by ownership. The server image makes the CLIs' own
//! settings belong to root, in folders with the sticky bit
//! (`deploy/docker/Dockerfile`).

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Refuses unless every path exists and this user can neither write it
/// nor replace, move or delete it: it isn't a symlink, it belongs to
/// another user and isn't writable for this one, and its folder either
/// isn't writable for this user or has the sticky bit and another owner.
pub fn check(paths: &[impl AsRef<Path>]) -> Result<(), String> {
    for path in paths {
        let path = path.as_ref();
        if let Err(why) = check_one(path) {
            return Err(format!(
                "{} {why}; in container mode it must belong to root and sit in a \
                 root-owned folder with the sticky bit, as the server image prepares it \
                 (deploy/README.md)",
                path.display()
            ));
        }
    }
    Ok(())
}

fn check_one(path: &Path) -> Result<(), &'static str> {
    #[allow(unsafe_code)]
    // SAFETY: plain getter without arguments.
    let me = unsafe { libc::geteuid() };
    let meta = std::fs::symlink_metadata(path).map_err(|_| "doesn't exist")?;
    if meta.file_type().is_symlink() {
        return Err("is a symlink");
    }
    if meta.uid() == me || writable(path) {
        return Err("is writable for this user");
    }
    let parent = path.parent().ok_or("has no folder")?;
    let folder = std::fs::symlink_metadata(parent).map_err(|_| "has no folder")?;
    let sticky = folder.mode() & libc::S_ISVTX as u32 != 0;
    if writable(parent) && !(sticky && folder.uid() != me) {
        return Err("can be replaced: its folder is writable for this user");
    }
    Ok(())
}

/// Whether this user (its effective ids) may write `path`.
fn writable(path: &Path) -> bool {
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    #[allow(unsafe_code)]
    // SAFETY: `c` is a valid C string for the duration of the call.
    let result = unsafe {
        libc::faccessat(
            libc::AT_FDCWD,
            c.as_ptr(),
            libc::W_OK,
            libc::AT_EACCESS | libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    result == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_what_this_user_can_change() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        assert!(check(&[&file]).unwrap_err().contains("doesn't exist"));
        std::fs::write(&file, "{}").unwrap();
        assert!(check(&[&file]).unwrap_err().contains("writable"));
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("/etc/hosts", &link).unwrap();
        assert!(check(&[&link]).unwrap_err().contains("symlink"));
    }

    #[test]
    fn accepts_a_root_file_in_a_root_folder() {
        // Root may write anything, so as root nothing is locked.
        #[allow(unsafe_code)]
        // SAFETY: plain getter.
        if unsafe { libc::geteuid() } == 0 {
            assert!(check(&[Path::new("/etc/hosts")]).is_err());
            return;
        }
        assert!(check(&[Path::new("/etc/hosts")]).is_ok());
    }
}
