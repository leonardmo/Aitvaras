//! Writing a skill the user approved into a project (D16). The skills
//! folders are read-only in the sandbox (D31), since a later launch loads
//! what is in them: only this, after the user's yes on a card that shows the
//! whole text, puts something there for an agent.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use crate::AgentKind;

/// The one file of a skill that this writes.
pub const SKILL_FILE: &str = "SKILL.md";
/// The largest skill that can be replaced: its text is on the card.
pub const MAX_BYTES: u64 = 32 * 1024;

impl AgentKind {
    /// Where the agent looks for a project's skills, in the project.
    pub fn project_skills(self) -> &'static str {
        match self {
            AgentKind::Claude => ".claude/skills",
            AgentKind::Codex | AgentKind::Pi => ".agents/skills",
        }
    }

    /// The skill's file, relative to the project.
    pub fn skill_file(self, name: &str) -> PathBuf {
        Path::new(self.project_skills()).join(name).join(SKILL_FILE)
    }
}

/// Whether `name` can be a skill's: what the CLIs accept, and one plain
/// folder name.
pub fn is_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    (1..=64).contains(&name.len())
        && name.chars().all(plain)
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// The text of the skill `name` in `project`; `None` when there is none.
pub fn read(project: &Path, agent: AgentKind, name: &str) -> io::Result<Option<String>> {
    match folder(project, agent, name, false) {
        Ok(dir) => text(&dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes the skill, in one step. `before` is the text the user saw that
/// this replaces; when something else is there by now, nothing is written.
/// Never through a link, so it ends where the card says.
pub fn write(
    project: &Path,
    agent: AgentKind,
    name: &str,
    content: &str,
    before: Option<&str>,
) -> io::Result<()> {
    let dir = folder(project, agent, name, true)?;
    let staged = format!(".{SKILL_FILE}.{}", uuid::Uuid::new_v4());
    let result = (|| {
        let mut file = File::from(rustix::fs::openat(
            &dir,
            staged.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o644),
        )?);
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        if text(&dir)?.as_deref() != before {
            return Err(io::Error::other("it changed meanwhile"));
        }
        match before {
            Some(_) => rustix::fs::renameat(&dir, staged.as_str(), &dir, SKILL_FILE)?,
            // Fails when a file appeared just now.
            None => {
                let empty = AtFlags::empty();
                rustix::fs::linkat(&dir, staged.as_str(), &dir, SKILL_FILE, empty)?;
            }
        }
        Ok(())
    })();
    // Renamed away, or not wanted.
    let _ = rustix::fs::unlinkat(&dir, staged.as_str(), AtFlags::empty());
    result
}

/// Opens the skill's folder step by step, none of them through a link.
fn folder(project: &Path, agent: AgentKind, name: &str, create: bool) -> io::Result<OwnedFd> {
    if !is_name(name) {
        return Err(io::Error::other("that isn't a skill's name"));
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    // The user's own choice, which may be a link.
    let mut dir = rustix::fs::open(project, flags, Mode::empty())?;
    for part in agent.project_skills().split('/').chain([name]) {
        if create {
            match rustix::fs::mkdirat(&dir, part, Mode::from_raw_mode(0o755)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
        }
        dir = match rustix::fs::openat(&dir, part, flags | OFlags::NOFOLLOW, Mode::empty()) {
            Ok(dir) => dir,
            Err(Errno::LOOP | Errno::NOTDIR) => {
                return Err(io::Error::other(format!("{part} is a link or no folder")));
            }
            Err(error) => return Err(error.into()),
        };
    }
    Ok(dir)
}

fn text(dir: impl AsFd) -> io::Result<Option<String>> {
    let fd = match rustix::fs::openat(
        dir,
        SKILL_FILE,
        // A pipe in its place must not block.
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::LOOP) => return Err(io::Error::other(format!("{SKILL_FILE} is a link"))),
        Err(error) => return Err(error.into()),
    };
    let stat = rustix::fs::fstat(&fd)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(io::Error::other(format!("{SKILL_FILE} isn't a file")));
    }
    let mut bytes = Vec::new();
    File::from(fd).take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("the skill there is too large to show"));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| io::Error::other("the skill there isn't text"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn writes_a_new_skill_and_replaces_only_what_was_shown() {
        let project = tempfile::tempdir().unwrap();
        let at = project.path();
        for agent in AgentKind::ALL.iter().copied() {
            assert_eq!(read(at, agent, "tidy").unwrap(), None);
            // Reading made nothing.
            assert!(!at.join(agent.project_skills()).join("tidy").exists());
        }
        let claude = AgentKind::Claude;
        write(at, claude, "tidy", "one", None).unwrap();
        assert_eq!(read(at, claude, "tidy").unwrap().as_deref(), Some("one"));
        // Nothing was there when the user looked, or something else.
        assert!(write(at, claude, "tidy", "two", None).is_err());
        assert!(write(at, claude, "tidy", "two", Some("zero")).is_err());
        write(at, claude, "tidy", "two", Some("one")).unwrap();
        let folder = at.join(".claude/skills/tidy");
        assert_eq!(std::fs::read(folder.join(SKILL_FILE)).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1, "no rest");
    }

    /// Attack: a link the repository or an agent put in the way.
    #[test]
    fn never_writes_through_a_link() {
        for linked in [".claude", ".claude/skills", ".claude/skills/tidy"] {
            let (project, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let link = project.path().join(linked);
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(elsewhere.path(), &link).unwrap();
            assert!(write(project.path(), AgentKind::Claude, "tidy", "x", None).is_err());
            assert!(read(project.path(), AgentKind::Claude, "tidy").is_err());
            let left = std::fs::read_dir(elsewhere.path()).unwrap().count();
            assert_eq!(left, 0, "{linked}");
        }
        let project = tempfile::tempdir().unwrap();
        let folder = project.path().join(".claude/skills/tidy");
        std::fs::create_dir_all(&folder).unwrap();
        let target = project.path().join("target");
        std::fs::write(&target, "keep").unwrap();
        symlink(&target, folder.join(SKILL_FILE)).unwrap();
        for before in [None, Some("keep")] {
            assert!(write(project.path(), AgentKind::Claude, "tidy", "x", before).is_err());
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    }

    #[test]
    fn a_name_is_one_plain_folder() {
        for name in [
            "",
            "..",
            "a/b",
            ".system",
            "A",
            "a b",
            "-a",
            "a-",
            "ä",
            &"a".repeat(65),
        ] {
            assert!(!is_name(name), "{name}");
            assert!(read(Path::new("/"), AgentKind::Claude, name).is_err());
        }
        assert!(is_name("release-notes-2"));
    }
}
