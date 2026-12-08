//! Container mode's stand-in for read-only mounts ([`crate::Policy::locked`]):
//! without a mount namespace, a path stays read-only only if this user
//! can't change it by ownership. The server image makes the CLIs' own
//! settings belong to root, in folders with the sticky bit
//! (`deploy/docker/Dockerfile`).

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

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

/// Refuses a writable folder that holds a locked path's folder: in it,
/// an agent could move that whole folder aside and put its own in place
/// (a project that is the home folder holding `~/.claude`). Without a
/// mount namespace nothing pins the folders on the way.
pub fn check_folders(write_dirs: &[PathBuf], locked: &[PathBuf]) -> Result<(), String> {
    for path in locked {
        let Some(folder) = path.parent() else {
            continue;
        };
        if let Some(dir) = write_dirs
            .iter()
            .find(|dir| folder != dir.as_path() && folder.starts_with(dir))
        {
            return Err(format!(
                "{} holds {}, which in container mode can't be kept in place; \
                 use a project folder that doesn't hold the CLI's home",
                dir.display(),
                folder.display()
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
    // The sticky bit (`S_ISVTX`, whose type differs between platforms).
    let sticky = folder.mode() & 0o1000 != 0;
    if writable(parent) && !(sticky && folder.uid() != me) {
        return Err("can be replaced: its folder is writable for this user");
    }
    if meta.is_dir() {
        check_inside(path, me)?;
    }
    Ok(())
}

/// At most this many entries are looked at below one locked folder.
const MAX_INSIDE: usize = 10_000;

/// Everything below a locked folder must be locked too: a subfolder this
/// user owns (one a CLI created before the folder was made root's) would
/// take what it loads. No symlinks, nothing this user owns or may write,
/// and no more than [`MAX_INSIDE`] entries.
fn check_inside(dir: &Path, me: libc::uid_t) -> Result<(), &'static str> {
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0;
    while let Some(folder) = stack.pop() {
        let entries = std::fs::read_dir(&folder).map_err(|_| "can't be read")?;
        for entry in entries {
            let path = entry.map_err(|_| "can't be read")?.path();
            seen += 1;
            if seen > MAX_INSIDE {
                return Err("holds too many entries to check");
            }
            let meta = std::fs::symlink_metadata(&path).map_err(|_| "can't be read")?;
            if meta.file_type().is_symlink() {
                return Err("holds a symlink");
            }
            if meta.uid() == me || writable(&path) {
                return Err("holds something writable for this user; change it with chown -R");
            }
            if meta.is_dir() {
                stack.push(path);
            }
        }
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
    // Only a clear "no" counts as not writable; any other error (a
    // filter refusing the call) counts as writable, so the check fails
    // closed.
    result == 0
        || !matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EACCES | libc::EROFS)
        )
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
    fn refuses_what_this_user_owns_inside_a_locked_folder() {
        // Only as another user than root could a folder here be locked;
        // what matters is that its contents are looked at.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("skills/.system")).unwrap();
        #[allow(unsafe_code)]
        // SAFETY: plain getter.
        let me = unsafe { libc::geteuid() };
        let err = check_inside(&dir.path().join("skills"), me).unwrap_err();
        assert!(err.contains("writable"), "{err}");
        let link = dir.path().join("linked");
        std::fs::create_dir(&link).unwrap();
        std::os::unix::fs::symlink("/etc", link.join("out")).unwrap();
        assert!(check_inside(&link, me).unwrap_err().contains("symlink"));
        // An empty folder holds nothing to refuse.
        assert!(check_inside(&dir.path().join("skills/.system"), me).is_ok());
    }

    #[test]
    fn refuses_a_writable_folder_above_a_cli_home() {
        let home = PathBuf::from("/home/user");
        let locked = [home.join(".claude/settings.json")];
        assert!(check_folders(std::slice::from_ref(&home), &locked).is_err());
        assert!(check_folders(&[PathBuf::from("/home")], &locked).is_err());
        // The CLI home itself (its own files are checked one by one) and
        // a project elsewhere are fine.
        assert!(check_folders(&[home.join(".claude")], &locked).is_ok());
        assert!(check_folders(&[home.join("project")], &locked).is_ok());
    }

    #[test]
    fn accepts_a_root_file_in_a_root_folder() {
        // Locked paths always have their folder resolved (`/etc` is a
        // symlink on macOS).
        let hosts = Path::new("/etc").canonicalize().unwrap().join("hosts");
        // Root may write anything, so as root nothing is locked.
        #[allow(unsafe_code)]
        // SAFETY: plain getter.
        if unsafe { libc::geteuid() } == 0 {
            assert!(check(&[&hosts]).is_err());
            return;
        }
        assert!(check(&[&hosts]).is_ok());
    }
}
