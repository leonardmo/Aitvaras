//! Where a command runs, and which paths lie outside its project.

use std::path::{Component, Path, PathBuf};

use crate::words::Word;

/// Where a command runs. Compared by path text alone; nothing here reads
/// the disk.
#[derive(Clone, Debug, Default)]
pub struct Place {
    /// The project's folder. Without it, nothing counts as outside.
    pub folder: Option<PathBuf>,
    /// The folder the command starts in, when it isn't the project's.
    pub cwd: Option<PathBuf>,
    /// The shell went somewhere else before this command, so where it
    /// starts isn't known. Only absolute paths can be outside then.
    pub moved: bool,
    /// The user's home folder, for `~` and `$HOME`.
    pub home: Option<PathBuf>,
}

impl Place {
    /// A command in the project folder, with this process's home.
    pub fn new(folder: &Path) -> Self {
        Place {
            folder: Some(folder.to_owned()),
            cwd: None,
            moved: false,
            home: std::env::var_os("HOME").map(PathBuf::from),
        }
    }

    pub(crate) fn start(&self) -> Option<PathBuf> {
        if self.moved {
            return None;
        }
        self.cwd.as_deref().or(self.folder.as_deref()).map(normal)
    }

    /// Whether `path` (absolute) is outside the project. Temporary folders
    /// and the standard devices don't count: agents use them all the time.
    pub(crate) fn is_outside(&self, path: &Path) -> bool {
        const FREE: &[&str] = &["/tmp", "/var/tmp", "/var/folders", "/dev"];
        let Some(folder) = &self.folder else {
            return false;
        };
        let path = normal(path);
        // Disks are devices too (`dd of=/dev/disk2`).
        let disk = path.to_str().is_some_and(|path| {
            ["/dev/disk", "/dev/rdisk", "/dev/sd", "/dev/nvme"]
                .iter()
                .any(|disk| path.starts_with(disk))
        });
        !path.starts_with(normal(folder))
            && (disk || !FREE.iter().any(|free| path.starts_with(free)))
    }

    /// Whether a path argument leads outside the project, for a command
    /// running in `cwd`. Unknown parts (`$DIR`) count as inside.
    pub(crate) fn leaves(&self, word: &Word, cwd: Option<&Path>) -> bool {
        let text = word.text.as_str();
        if text.is_empty() || text.contains("://") || text.contains('\0') {
            return false;
        }
        let mut path = match (text.starts_with('/'), cwd) {
            (true, _) => PathBuf::from("/"),
            (false, Some(cwd)) => cwd.to_owned(),
            (false, None) => return false,
        };
        for part in text.split('/') {
            if !word.literal && part.contains(['$', '`']) {
                // Known up to here: outside only if it can't lead back in.
                let known = normal(&path);
                return self.is_outside(&known)
                    && !self
                        .folder
                        .as_deref()
                        .is_some_and(|folder| normal(folder).starts_with(&known));
            }
            path.push(part);
        }
        self.is_outside(&path)
    }

    /// The folder `cd word` leads to, when that's known.
    pub(crate) fn enter(word: &Word, cwd: Option<&Path>) -> Option<PathBuf> {
        if !word.literal {
            return None;
        }
        if word.text.starts_with('/') {
            return Some(normal(Path::new(&word.text)));
        }
        cwd.map(|cwd| normal(&cwd.join(&word.text)))
    }
}

/// `path` without `.` and `..`, and without macOS's `/private` alias.
pub(crate) fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    match out.strip_prefix("/private") {
        Ok(rest)
            if ["tmp", "var", "etc"]
                .iter()
                .any(|dir| rest.starts_with(dir)) =>
        {
            Path::new("/").join(rest)
        }
        _ => out,
    }
}
