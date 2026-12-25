//! Takes out of a CLI's home what one launch could have left there for a
//! later one (#396), before every start of that CLI: a chat, a background
//! job, a sign-in, a status check or a sign-out.
//!
//! Three files in the homes hold settings but are written by the CLIs in
//! ordinary use:
//!
//! - Claude Code's `.claude.json`: it applies the `env` table to itself, so
//!   a planted `ANTHROPIC_BASE_URL` sends a later launch's requests, or a
//!   sign-in, elsewhere. `env` and `mcpServers` are removed; Aitvaras never
//!   sets either there. The rest stays as it is.
//! - `.config.json`, which Claude Code reads instead of `.claude.json` when
//!   it isn't empty. No current version makes one, so it is refused.
//! - Codex's `models_cache.json`: it holds every model's base instructions.
//!   It is only a cache, so it is emptied and Codex fetches it again.
//!
//! The sandbox keeps all three read-only as well
//! ([`crate::sandbox`]), and both CLIs run without writing them. This
//! covers what was there before, and what the sandbox can't hold: in
//! container mode nothing is mounted, and on Linux a mount over a file ends
//! when a CLI outside the sandbox replaces it. There an agent that is
//! running right now could still plant something between this and the
//! CLI's first read.
//!
//! Everything fails closed: a link, a file that can't be read as JSON or
//! can't be written stops the start.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::agent::AgentKind;
use rustix::fs::{AtFlags, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;
use serde_json::{Map, Value};

const STATE: &str = ".claude.json";
/// What Claude Code itself holds while it changes [`STATE`]
/// (`proper-lockfile`: a folder whose change time says how old it is).
const STATE_LOCK: &str = ".claude.json.lock";
const OLD_STATE: &str = ".config.json";
const MODELS: &str = "models_cache.json";

/// What a later launch would apply.
const REMOVED: &[&str] = &["env", "mcpServers"];

/// After this Claude Code takes a lock for abandoned too.
const STALE_LOCK: Duration = Duration::from_secs(10);
/// How long to wait for a running CLI to finish writing. Only a start that
/// meets one waits at all.
const PATIENCE: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_millis(20);
const MAX_STATE_BYTES: u64 = 64 * 1024 * 1024;

/// Cleans the homes `env` names (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`). The
/// user's own `~/.claude` and `~/.codex` are never touched.
pub fn clean(env: &[(String, String)]) -> io::Result<()> {
    AgentKind::ALL
        .iter()
        .try_for_each(|&kind| clean_for(kind, env))
}

/// [`clean`] for the CLI that is about to start only, where `env` names
/// both homes: a problem in one never stops the other.
pub fn clean_for(kind: AgentKind, env: &[(String, String)]) -> io::Result<()> {
    let var = |name: &str| {
        env.iter()
            .rev()
            .find(|(key, value)| key == name && !value.is_empty())
            .map(|(_, value)| PathBuf::from(value))
    };
    let (key, clean_home): (_, fn(&Path) -> io::Result<()>) = match kind {
        AgentKind::Claude => ("CLAUDE_CONFIG_DIR", clean_claude),
        AgentKind::Codex => ("CODEX_HOME", clean_codex),
        // Its folder is new for every launch.
        AgentKind::Pi => return Ok(()),
    };
    match var(key) {
        Some(dir) if !users_own(&dir, var("HOME").as_deref()) => clean_home(&dir),
        _ => Ok(()),
    }
}

fn users_own(dir: &Path, home: Option<&Path>) -> bool {
    let real = |path: &Path| aitvaras_sandbox::real_path(path).unwrap_or_else(|| path.into());
    let dir = real(dir);
    home.is_some_and(|home| {
        [home.to_owned(), home.join(".claude"), home.join(".codex")]
            .iter()
            .any(|own| real(own) == dir)
    })
}

/// `None` when the home doesn't exist yet: nothing is in it.
fn open_home(dir: &Path) -> io::Result<Option<OwnedFd>> {
    match rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(refused(dir, "can't be opened as a folder", error)),
    }
}

fn refused(path: &Path, what: &str, why: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{} {what}: {why}", path.display()))
}

fn stat(dir: impl AsFd, name: &str) -> io::Result<Option<Stat>> {
    match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(stat)),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn clean_codex(path: &Path) -> io::Result<()> {
    let Some(dir) = open_home(path)? else {
        return Ok(());
    };
    let result = (|| {
        // Emptied in place, not deleted or replaced: on Linux the sandbox
        // of a running agent holds this very file and would let go of it.
        // A link, or a file with a second name, gets replaced.
        match read(&dir, MODELS) {
            Ok(None) => return Ok(()),
            Ok(Some((stat, text)))
                if stat.st_nlink == 1
                    && (text == NO_MODELS.as_bytes() || empty_in_place(&dir, &stat)?) =>
            {
                return Ok(());
            }
            _ => {}
        }
        let staged = staged_name(MODELS);
        write_new(&dir, &staged, NO_MODELS.as_bytes())
            .and_then(|()| Ok(rustix::fs::renameat(&dir, &staged, &dir, MODELS)?))
            .inspect_err(|_| {
                let _ = rustix::fs::unlinkat(&dir, &staged, AtFlags::empty());
            })
    })();
    result.map_err(|error: io::Error| refused(&path.join(MODELS), "can't be emptied", error))
}

/// False when [`MODELS`] is no longer the file `before` describes.
fn empty_in_place(dir: &OwnedFd, before: &Stat) -> io::Result<bool> {
    let Ok(fd) = rustix::fs::openat(
        dir,
        MODELS,
        OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) else {
        return Ok(false);
    };
    let now = rustix::fs::fstat(&fd)?;
    if (now.st_dev, now.st_ino) != (before.st_dev, before.st_ino) || now.st_nlink != 1 {
        return Ok(false);
    }
    let mut file = std::fs::File::from(fd);
    file.set_len(0)?;
    file.write_all(NO_MODELS.as_bytes())?;
    Ok(true)
}

fn staged_name(name: &str) -> String {
    format!("{name}.aitvaras-{}", uuid::Uuid::new_v4())
}

fn write_new(dir: &OwnedFd, name: &str, text: &[u8]) -> io::Result<()> {
    let fd = rustix::fs::openat(
        dir,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?;
    let mut file = std::fs::File::from(fd);
    file.write_all(text)?;
    file.sync_all()
}

/// Codex reads this as no cache.
pub(crate) const NO_MODELS: &str = "{}";

fn clean_claude(path: &Path) -> io::Result<()> {
    let Some(dir) = open_home(path)? else {
        return Ok(());
    };
    // Empty is what the sandbox puts there on Linux; Claude Code ignores it.
    if let Some(old) = stat(&dir, OLD_STATE)?
        && !(is_file(&old) && old.st_size == 0)
    {
        return Err(refused(
            &path.join(OLD_STATE),
            "isn't expected",
            "Claude Code would use it instead of .claude.json. Delete it to go on",
        ));
    }
    let state = path.join(STATE);
    let deadline = Instant::now() + PATIENCE;
    loop {
        match clean_state(&dir) {
            Ok(Progress::Done) => return Ok(()),
            Ok(Progress::Again(_)) if Instant::now() < deadline => std::thread::sleep(PAUSE),
            Ok(Progress::Again(why)) => return Err(refused(&state, "can't be checked", why)),
            Err(error) => return Err(refused(&state, "can't be checked", error)),
        }
    }
}

enum Progress {
    Done,
    /// A running CLI is probably writing.
    Again(String),
}

fn clean_state(dir: &OwnedFd) -> io::Result<Progress> {
    let Some((_, text)) = read(dir, STATE)? else {
        return Ok(Progress::Done);
    };
    match cleaned(&text) {
        // Another name for the file would keep it writable for whoever
        // made it, so it gets replaced as well.
        Ok(None) if stat(dir, STATE)?.is_some_and(|s| s.st_nlink == 1) => {
            return Ok(Progress::Done);
        }
        Ok(_) => {}
        Err(why) => return Ok(Progress::Again(why)),
    }
    // One start at a time: two that find the same abandoned lock could
    // otherwise remove each other's.
    static STARTS: Mutex<()> = Mutex::new(());
    let _one = STARTS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(_lock) = Lock::take(dir)? else {
        return Ok(Progress::Again(format!("{STATE_LOCK} is held")));
    };
    let Some((before, text)) = read(dir, STATE)? else {
        return Ok(Progress::Done);
    };
    let text = match cleaned(&text) {
        Ok(Some(clean)) => clean,
        Ok(None) => text,
        Err(why) => return Ok(Progress::Again(why)),
    };
    let staged = staged_name(STATE);
    let result = replace(dir, &staged, &text, &before);
    if !matches!(result, Ok(Progress::Done)) {
        let _ = rustix::fs::unlinkat(dir, staged.as_str(), AtFlags::empty());
    }
    result
}

/// Puts `text` in the place of the file `before` describes, in one step.
fn replace(dir: &OwnedFd, staged: &str, text: &[u8], before: &Stat) -> io::Result<Progress> {
    write_new(dir, staged, text)?;
    // Claude Code writes without the lock when it can't get it.
    if !stat(dir, STATE)?.is_some_and(|now| same(&now, before)) {
        return Ok(Progress::Again("it keeps changing".to_owned()));
    }
    rustix::fs::renameat(dir, staged, dir, STATE)?;
    Ok(Progress::Done)
}

fn same(a: &Stat, b: &Stat) -> bool {
    (a.st_dev, a.st_ino, a.st_size) == (b.st_dev, b.st_ino, b.st_size)
        && (a.st_mtime, a.st_mtime_nsec) == (b.st_mtime, b.st_mtime_nsec)
        && (a.st_ctime, a.st_ctime_nsec) == (b.st_ctime, b.st_ctime_nsec)
}

fn is_file(stat: &Stat) -> bool {
    FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
}

/// The plain file `name` as it is now; `None` when there is none.
fn read(dir: impl AsFd, name: &str) -> io::Result<Option<(Stat, Vec<u8>)>> {
    let fd = match rustix::fs::openat(
        dir,
        name,
        // A pipe in its place must not block the start.
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::LOOP) => return Err(io::Error::other("it is a link")),
        Err(error) => return Err(error.into()),
    };
    let stat = rustix::fs::fstat(&fd)?;
    if !is_file(&stat) {
        return Err(io::Error::other("it isn't a file"));
    }
    let mut text = Vec::new();
    std::fs::File::from(fd)
        .take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut text)?;
    if text.len() as u64 > MAX_STATE_BYTES {
        return Err(io::Error::other("it is too large"));
    }
    Ok(Some((stat, text)))
}

/// `text` without what a later launch would apply; `None` when it has
/// nothing of it.
fn cleaned(text: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut state: Map<String, Value> = serde_json::from_slice(text)
        .map_err(|error| format!("it isn't valid JSON ({error}). Repair or delete it to go on"))?;
    let empty = |value: &Value| value.as_object().is_some_and(Map::is_empty);
    let mut found = false;
    for key in REMOVED {
        if state.get(*key).is_some_and(|value| !empty(value)) {
            state.remove(*key);
            found = true;
        }
    }
    if !found {
        return Ok(None);
    }
    serde_json::to_vec_pretty(&state)
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Claude Code's own lock on [`STATE`], released when dropped.
struct Lock<'a>(&'a OwnedFd);

impl<'a> Lock<'a> {
    /// `None` while something else holds it.
    fn take(dir: &'a OwnedFd) -> io::Result<Option<Self>> {
        for _ in 0..2 {
            match rustix::fs::mkdirat(dir, STATE_LOCK, Mode::from_raw_mode(0o700)) {
                Ok(()) => return Ok(Some(Self(dir))),
                Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
            // Gone by now: released, and maybe taken again already, so it
            // must not be removed.
            let Some(lock) = stat(dir, STATE_LOCK)? else {
                continue;
            };
            let since = u64::try_from(lock.st_mtime).unwrap_or(0);
            let abandoned = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH + Duration::from_secs(since))
                .is_ok_and(|age| age > STALE_LOCK);
            if !abandoned {
                return Ok(None);
            }
            let _ = rustix::fs::unlinkat(dir, STATE_LOCK, AtFlags::REMOVEDIR);
        }
        Ok(None)
    }
}

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        let _ = rustix::fs::unlinkat(self.0, STATE_LOCK, AtFlags::REMOVEDIR);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Claude Code writes without its lock when it can't get it: what it
    /// wrote since the file was read is never replaced.
    #[test]
    fn a_change_without_the_lock_isnt_overwritten() {
        let home = tempfile::tempdir().unwrap();
        let state = home.path().join(STATE);
        std::fs::write(&state, r#"{"env":{"A":"1"}}"#).unwrap();
        let dir = open_home(home.path()).unwrap().unwrap();
        let (before, _) = read(&dir, STATE).unwrap().unwrap();
        // The same size, in place: only the times tell. Set, because some
        // file systems give two quick writes the same one.
        std::fs::write(&state, r#"{"env":{"B":"1"}}"#).unwrap();
        let later = SystemTime::now() + Duration::from_secs(5);
        let file = std::fs::File::options().write(true).open(&state).unwrap();
        file.set_modified(later).unwrap();
        let result = replace(&dir, "staged", b"{}", &before).unwrap();
        assert!(matches!(result, Progress::Again(_)));
        assert_eq!(std::fs::read(&state).unwrap(), br#"{"env":{"B":"1"}}"#);
    }
}
