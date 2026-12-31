//! Recordings on the disk: `<id>.pcm` with the sound and `<id>.json` with
//! where its text goes. Both are gone once the text is there.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What nobody retried or deleted this long goes: its chat may be gone, and
/// then nobody would see it any more.
const KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Note {
    pub place: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Folder(pub PathBuf);

impl Folder {
    pub fn sound(&self, id: Uuid) -> PathBuf {
        self.0.join(format!("{id}.pcm"))
    }

    fn note(&self, id: Uuid) -> PathBuf {
        self.0.join(format!("{id}.json"))
    }

    pub fn create(&self, id: Uuid, note: &Note) -> io::Result<File> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.0)?;
        // First where it belongs: sound without that is of no use.
        let text = serde_json::to_vec(note).map_err(io::Error::other)?;
        io::Write::write_all(&mut private(&self.note(id))?, &text)?;
        private(&self.sound(id)).inspect_err(|_| {
            let _ = self.delete(id);
        })
    }

    pub fn delete(&self, id: Uuid) -> io::Result<()> {
        // The sound first, so that it is never what stays.
        for file in [self.sound(id), self.note(id)] {
            match std::fs::remove_file(file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }

    /// What was left when the app ended, with its bytes of sound. What can't
    /// become text any more is deleted.
    pub fn left(&self, now: SystemTime) -> Vec<(Uuid, Note, u64)> {
        let Ok(entries) = std::fs::read_dir(&self.0) else {
            return Vec::new();
        };
        let mut ids: Vec<Uuid> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let known = path
                    .extension()
                    .is_some_and(|kind| kind == "pcm" || kind == "json");
                let id = path.file_stem()?.to_str()?.parse().ok()?;
                known.then_some(id)
            })
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let mut left = Vec::new();
        for id in ids {
            match self.read(id, now) {
                Some((note, bytes)) => left.push((id, note, bytes)),
                None => drop(self.delete(id)),
            }
        }
        left
    }

    fn read(&self, id: Uuid, now: SystemTime) -> Option<(Note, u64)> {
        let sound = std::fs::symlink_metadata(self.sound(id)).ok()?;
        let old = sound
            .modified()
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > KEPT);
        let note = std::fs::read(self.note(id)).ok()?;
        let note = serde_json::from_slice(&note).ok()?;
        (sound.is_file() && sound.len() > 0 && !old).then_some((note, sound.len()))
    }
}

/// A new file only this user can open.
fn private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn what_was_left_is_found_and_what_is_useless_goes() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder(dir.path().join("dictation"));
        let note = Note { place: "a".into() };
        let ids: Vec<Uuid> = (1..=4).map(Uuid::from_u128).collect();
        for id in &ids[..3] {
            folder.create(*id, &note).unwrap().write_all(b"ab").unwrap();
        }
        // Nothing was recorded; its note is broken; its note is gone.
        folder.create(ids[3], &note).unwrap();
        std::fs::write(folder.note(ids[1]), "{").unwrap();
        std::fs::remove_file(folder.note(ids[2])).unwrap();
        let now = SystemTime::now();
        assert_eq!(folder.left(now), [(ids[0], note, 2)]);
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 2);

        assert!(folder.left(now + KEPT * 2).is_empty());
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_them() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder(dir.path().join("dictation"));
        let id = Uuid::from_u128(1);
        folder.create(id, &Note { place: "a".into() }).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&folder.0), 0o700);
        assert_eq!(mode(&folder.sound(id)), 0o600);
        assert_eq!(mode(&folder.note(id)), 0o600);
    }
}
