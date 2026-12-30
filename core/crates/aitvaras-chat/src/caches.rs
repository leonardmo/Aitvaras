//! The package caches agents use inside the sandbox (D31): one folder per
//! project in Aitvaras's state folder, never the user's own.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use aitvaras_model::ProjectId;

/// A project's caches go when none of its agents started for this long.
const UNUSED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What a folder is renamed to before it is deleted, so an agent starting
/// meanwhile gets a new one instead of half of the old one.
const DROPPED: &str = "dropped";

/// The project's caches, created when missing and marked as used now. A
/// link in their place goes: a launch may write where it leads.
pub(crate) fn for_project(root: &Path, project: ProjectId) -> std::io::Result<PathBuf> {
    let dir = root.join(project.to_string());
    if std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_symlink()) {
        std::fs::remove_file(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    // The folder's own time is the last use; what's inside doesn't change it.
    let _ = std::fs::File::open(&dir).and_then(|file| file.set_modified(SystemTime::now()));
    Ok(dir)
}

/// How much room the project's caches take on the disk, in bytes. Links
/// aren't followed, and a file with several names counts once.
pub fn size(root: &Path, project: ProjectId) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let mut open = vec![root.join(project.to_string())];
    let mut seen = std::collections::HashSet::new();
    let mut bytes = 0;
    while let Some(path) = open.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            let entries = std::fs::read_dir(&path).into_iter().flatten().flatten();
            open.extend(entries.map(|entry| entry.path()));
        } else if meta.nlink() < 2 || seen.insert((meta.dev(), meta.ino())) {
            bytes += meta.blocks() * 512;
        }
    }
    bytes
}

/// Deletes the project's caches. A link in their place goes, and what it
/// leads to stays. No agent of the project may run meanwhile
/// ([`crate::ChatService::release_caches`]).
pub fn clear(root: &Path, project: ProjectId) -> std::io::Result<()> {
    let dir = root.join(project.to_string());
    let Ok(meta) = std::fs::symlink_metadata(&dir) else {
        return Ok(());
    };
    if !meta.is_dir() {
        return std::fs::remove_file(&dir);
    }
    let dropped = dir.with_extension(DROPPED);
    if std::fs::symlink_metadata(&dropped).is_ok() {
        remove(&dropped);
    }
    std::fs::rename(&dir, &dropped)?;
    remove(&dropped);
    Ok(())
}

/// Deletes the caches of projects that haven't been used for a while,
/// deleted projects among them. Everything in them can be downloaded again.
pub fn drop_unused(root: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // The entry itself, never where a link leads.
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        if path.extension().is_some_and(|ext| ext == DROPPED) {
            remove(&path);
            continue;
        }
        let unused = meta
            .modified()
            .ok()
            .and_then(|used| now.duration_since(used).ok())
            .is_some_and(|age| age > UNUSED);
        let dropped = path.with_extension(DROPPED);
        if unused && std::fs::rename(&path, &dropped).is_ok() {
            remove(&dropped);
        }
    }
}

/// Go keeps its module cache read-only, so its folders are made writable
/// first. Links are removed, never followed.
fn remove(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut open = vec![dir.to_path_buf()];
    while let Some(dir) = open.pop() {
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        if let Ok(entries) = std::fs::read_dir(&dir) {
            open.extend(
                entries
                    .flatten()
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .map(|entry| entry.path()),
            );
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn unused_caches_go_and_used_ones_stay() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("caches");
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "").unwrap();
        // Nothing there yet: nothing to do.
        drop_unused(&root, SystemTime::now());

        let used = for_project(&root, ProjectId::GENERAL).unwrap();
        let old = root.join("0123");
        let module = old.join("go-mod/module");
        std::fs::create_dir_all(&module).unwrap();
        std::fs::write(module.join("a.go"), "").unwrap();
        std::os::unix::fs::symlink(&outside, old.join("link")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        std::fs::set_permissions(&module, std::fs::Permissions::from_mode(0o500)).unwrap();
        let long_ago = SystemTime::now() - UNUSED - Duration::from_secs(60);
        for path in [&old, &used] {
            std::fs::File::open(path)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        }
        // A launch marks the project's caches as used again.
        for_project(&root, ProjectId::GENERAL).unwrap();

        drop_unused(&root, SystemTime::now());
        assert!(used.is_dir());
        assert!(!old.exists() && !old.with_extension(DROPPED).exists());
        assert!(outside.join("keep").exists(), "links are never followed");
    }

    #[test]
    fn a_link_in_place_of_the_caches_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("caches");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "").unwrap();
        let caches = for_project(&root, ProjectId::GENERAL).unwrap();
        std::fs::remove_dir(&caches).unwrap();
        std::os::unix::fs::symlink(&outside, &caches).unwrap();

        assert_eq!(for_project(&root, ProjectId::GENERAL).unwrap(), caches);
        assert!(std::fs::symlink_metadata(&caches).unwrap().is_dir());
        assert!(outside.join("keep").exists());
    }

    #[test]
    fn size_and_clear_never_leave_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("caches");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), vec![1; 1 << 20]).unwrap();
        let other = ProjectId(uuid::Uuid::from_u128(7));
        let other = for_project(&root, other).unwrap();
        std::fs::write(other.join("theirs"), "x").unwrap();
        let caches = for_project(&root, ProjectId::GENERAL).unwrap();
        std::fs::write(caches.join("package"), vec![1; 100_000]).unwrap();
        std::fs::hard_link(caches.join("package"), caches.join("again")).unwrap();
        std::os::unix::fs::symlink(&outside, caches.join("gradle")).unwrap();
        std::os::unix::fs::symlink(caches.join("loop"), caches.join("loop")).unwrap();

        let taken = size(&root, ProjectId::GENERAL);
        assert!((100_000..200_000).contains(&taken), "{taken}");
        clear(&root, ProjectId::GENERAL).unwrap();
        assert!(!caches.exists() && !caches.with_extension(DROPPED).exists());
        assert_eq!(size(&root, ProjectId::GENERAL), 0);
        assert!(outside.join("keep").exists() && other.join("theirs").exists());
        clear(&root, ProjectId::GENERAL).unwrap();

        // The whole folder is a link: only the link goes.
        std::os::unix::fs::symlink(&outside, &caches).unwrap();
        assert!(size(&root, ProjectId::GENERAL) < 1 << 20);
        clear(&root, ProjectId::GENERAL).unwrap();
        assert!(std::fs::symlink_metadata(&caches).is_err());
        assert!(outside.join("keep").exists());
    }
}
