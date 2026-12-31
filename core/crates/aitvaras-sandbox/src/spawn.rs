//! Starting an agent process with piped stdio in its own process group.
//!
//! On macOS the process is spawned with the TCC "responsibility disclaim"
//! attribute: it and everything it starts are responsible for themselves,
//! so they never act under Aitvaras's own privacy grants (Mail automation,
//! Calendar, Reminders, microphone; D31, CARRY-OVER "OS permissions").
//! An agent that needs those goes through Aitvaras's tools and their
//! approvals instead. The attribute isn't in std, so this module calls
//! `posix_spawn` itself. If the attribute is missing the spawn fails rather
//! than run the agent without it.
//!
//! On Linux there are no such grants.
//!
//! Everywhere else (Android, until its spike decides how agents run there,
//! D31) nothing is ever started: every spawn fails.
//!
//! Every process gets its own process group. When the process exits, or
//! [`Child::kill`] ends it, the rest of its group is killed too, so
//! commands an agent (or a command run outside the sandbox) left running
//! in the background die with it. The group is killed before the process
//! is reaped, while its id can't belong to anyone else.
//!
//! An agent can run its commands in groups of their own (Pi does). On
//! Linux the sandbox ends those (its PID namespace). On macOS
//! [`Child::kill`] and dropping it find most of them: the disclaimed process
//! is responsible for what it started, whatever group, session or parent
//! that has now. One that exits by itself takes only its group along, because
//! macOS forgets the rest at that moment, and a program that isn't Apple's can
//! be responsible for itself. [`Own`] closes both for a command, and on Linux
//! also where the sandbox has no PID namespace (container mode) and outside of
//! it.
//!
//! Every program starts with each signal at its default and none blocked:
//! one this process ignores would otherwise stay ignored in the agent and
//! everything it runs, so `kill` would do nothing there (#378). Programs
//! started elsewhere with std's or Tokio's `Command` (a CLI's login, the
//! tool servers) take the same from [`default_signals`].

use std::io;
use std::path::PathBuf;
use std::process::ExitStatus;

use tokio::io::{AsyncRead, AsyncWrite};

pub type ChildStdin = Box<dyn AsyncWrite + Send + Unpin>;
pub type ChildOutput = Box<dyn AsyncRead + Send + Unpin>;

/// What to start: an absolute program, its arguments, a working folder and
/// the complete environment (nothing is inherited).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub own: Own,
}

/// How to know what the command started, wherever it went. All of it ends with
/// the command, however that ends. On Linux both words do the same: the sandbox
/// helper stays in front of the command as the parent of whatever loses its own
/// (`keep.rs`), and if that is killed, the word in the environment tells what
/// is left (`carried_linux.rs`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Own {
    /// What is in its group; when it is killed, also what macOS holds it
    /// responsible for.
    #[default]
    Group,
    /// Everything in the sandbox with this [`crate::Policy::mark`].
    Sandbox(String),
    /// Everything that inherited this random word, which the command gets in
    /// its environment. For one outside the sandbox.
    Environment(String),
}

impl Own {
    /// A word nobody can guess, for either.
    pub fn word() -> io::Result<String> {
        let mut word = [0; 16];
        getrandom::fill(&mut word).map_err(|e| io::Error::other(e.to_string()))?;
        Ok(word.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}

/// A started process. Dropping it kills it like [`Child::kill`].
pub struct Child {
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildOutput>,
    pub stderr: Option<ChildOutput>,
    inner: platform::Inner,
}

impl std::fmt::Debug for Child {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Child")
            .field("pid", &self.id())
            .finish_non_exhaustive()
    }
}

impl Child {
    pub fn id(&self) -> u32 {
        self.inner.id()
    }

    /// The exit status, once the process has exited.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.inner.try_wait()
    }

    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.inner.wait().await
    }

    /// Kills the process and its whole group, on macOS and with an [`Own`]
    /// word with everything else it started, then waits for it.
    pub async fn kill(&mut self) -> io::Result<ExitStatus> {
        if self.try_wait()?.is_none() {
            self.inner.kill();
        }
        self.wait().await
    }
}

/// Whether `pid` runs in the sandbox with this [`crate::Policy::mark`].
/// Nothing in it can leave it or hide that: not in another group, session or
/// under another parent, and not by taking responsibility for itself, as
/// every program not from Apple does. False for a process that is gone, and
/// on anything but macOS.
pub fn is_marked(mark: &str, pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    return platform::Marked::new(mark).is_some_and(|marked| marked.has(pid));
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (mark, pid);
        false
    }
}

/// Kills everything in the sandbox with this mark, and says whether there was
/// anything: what it started meanwhile, and what is still ending, takes
/// another call.
pub fn kill_marked(mark: &str) -> bool {
    #[cfg(target_os = "macos")]
    return platform::Marked::new(mark).is_some_and(|marked| marked.kill());
    #[cfg(not(target_os = "macos"))]
    {
        let _ = mark;
        false
    }
}

/// Sends SIGKILL to a process group.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
#[allow(unsafe_code)]
fn kill_group(pid: u32) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if pid <= 1 {
        return;
    }
    // SAFETY: `kill` takes plain integers and has no memory effects. The
    // group is the child's own (it was started as a group leader), and
    // every caller knows it hasn't been reaped yet, so the id isn't reused.
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
}

/// Blocks until our child `pid` has exited, without reaping it: until it
/// is reaped, its group id can't belong to anyone else. False when it was
/// reaped elsewhere first.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
#[allow(unsafe_code)]
pub(crate) fn wait_unreaped(pid: u32) -> bool {
    let id: libc::id_t = pid;
    loop {
        // SAFETY: `info` is a valid, zeroed `siginfo_t` for the kernel to
        // fill; `waitid` with `WNOWAIT` leaves the child waitable.
        let (result, code) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let result = libc::waitid(libc::P_PID, id, &mut info, libc::WEXITED | libc::WNOWAIT);
            (result, info.si_code)
        };
        if result == 0 {
            // macOS also answers for a child that is only stopped.
            if matches!(code, libc::CLD_STOPPED | libc::CLD_CONTINUED) {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            return true;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return false;
        }
    }
}

/// One more than the highest signal number.
const SIGNALS: libc::c_int = if cfg!(any(target_os = "linux", target_os = "android")) {
    65
} else {
    32
};

/// Makes the program `command` starts begin with every signal at its
/// default and none blocked (see the module docs). For Tokio's `Command`,
/// pass `as_std_mut()`.
#[allow(unsafe_code)]
pub fn default_signals(command: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::unix::process::CommandExt;
    let reset = || {
        // SAFETY: only `signal`, `sigemptyset` and `sigprocmask`, which
        // are async-signal-safe, on plain integers and a set of its own.
        // The two signals that can't be changed answer with an error,
        // which changes nothing.
        unsafe {
            for signal in 1..SIGNALS {
                libc::signal(signal, libc::SIG_DFL);
            }
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            if libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    };
    // SAFETY: the closure runs in the forked child, where only
    // async-signal-safe calls are allowed; it makes no others and
    // allocates nothing.
    unsafe { command.pre_exec(reset) }
}

/// Makes a write to a pipe or socket whose reader is gone an error
/// (`BrokenPipe`) instead of the end of this process (#542). Rust's own
/// `main` does this at start, but a native app's `main` isn't Rust's, and
/// an agent CLI or MCP server can exit at any moment. Call it before
/// anything is spawned. The programs started from here still get the
/// default: from this module's spawn, from [`default_signals`], and from
/// std's `Command` by itself.
#[allow(unsafe_code)]
pub fn ignore_broken_pipes() {
    // SAFETY: only sets the signal to be ignored; no handler runs.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// For tests of every spawn path: makes this process ignore the signals a
/// child would inherit as ignored ([`IGNORED_SCRIPT`]). SIGPIPE is among
/// them in every host ([`ignore_broken_pipes`]).
#[cfg(any(test, feature = "testing"))]
#[allow(unsafe_code)]
pub fn ignore_signals() {
    for signal in [
        libc::SIGHUP,
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGPIPE,
        libc::SIGTERM,
        libc::SIGUSR1,
    ] {
        // SAFETY: only sets the signal to be ignored; no handler runs.
        unsafe {
            libc::signal(signal, libc::SIG_IGN);
        }
    }
}

/// For tests: gives this process the SIGPIPE of an app whose `main` isn't
/// Rust's, which ends it at the first write to a closed pipe.
#[cfg(any(test, feature = "testing"))]
#[allow(unsafe_code)]
pub fn default_broken_pipes() {
    // SAFETY: only sets the signal to its default; no handler runs.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// For tests of every spawn path (macOS): whether `pid` acts under the same
/// privacy grants as this process.
#[cfg(all(target_os = "macos", any(test, feature = "testing")))]
pub fn shares_our_grants(pid: u32) -> bool {
    let by = |pid: u32| platform::responsible(libc::pid_t::try_from(pid).unwrap_or(-1));
    let ours = by(std::process::id());
    ours.is_none() || by(pid).is_none_or(|by| Some(by) == ours)
}

/// For the same tests: what a stand-in for such a program runs, so that
/// [`waiting_shares_our_grants`] can look at it. Once looked at, the same
/// script doesn't wait again.
#[cfg(all(target_os = "macos", any(test, feature = "testing")))]
pub const WAITING_SCRIPT: &str = r#"left=1000
[ -e "$0.go" ] || echo $$ > "$0.pid"
while ! [ -e "$0.go" ] && [ $((left -= 1)) -gt 0 ]; do /bin/sleep 0.02; done
"#;

/// Waits until the script at `path` runs [`WAITING_SCRIPT`], lets it go on,
/// and says what [`shares_our_grants`] says of it. Blocks.
#[cfg(all(target_os = "macos", any(test, feature = "testing")))]
pub fn waiting_shares_our_grants(path: &std::path::Path) -> bool {
    let file = |end: &str| PathBuf::from(format!("{}.{end}", path.display()));
    for _ in 0..1000 {
        let said = std::fs::read_to_string(file("pid")).unwrap_or_default();
        if let Ok(pid) = said.trim().parse() {
            let shares = shares_our_grants(pid);
            std::fs::write(file("go"), "").expect("the script's folder");
            return shares;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("{} never ran", path.display());
}

/// For the same tests: a shell script that prints the name of each signal
/// of [`ignore_signals`] that is still ignored in it, on one line, and
/// nothing else (dash reports each killed command on stderr).
#[cfg(any(test, feature = "testing"))]
pub const IGNORED_SCRIPT: &str = "{ for s in HUP INT QUIT PIPE TERM USR1; do \
     /bin/sh -c 'kill -s \"$0\" $$; printf \"%s \" \"$0\"' $s; done; } 2>/dev/null; true";

/// Starts `command`. On macOS, disclaimed (see the module docs).
pub fn spawn(command: &Command) -> io::Result<Child> {
    platform::spawn(command)
}

/// Ends what a command left behind ([`Own`]), as far as it can be told. Blocks
/// for a moment while there is any.
#[cfg(target_os = "macos")]
fn end_rest(own: &Own) {
    for _ in 0..50 {
        let found = match own {
            Own::Group => false,
            Own::Sandbox(mark) => kill_marked(mark),
            Own::Environment(word) => platform::kill_all(&crate::carried::started(None, word)),
        };
        if !found {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use tokio::sync::watch;

    /// How long [`crate::keep`] gives what it killed to be gone, in
    /// milliseconds. Only a process that hangs in the kernel needs more, or
    /// thousands that each started the next.
    const ENDING_MS: u32 = 5000;

    /// How long Aitvaras waits for that, a little more.
    const ENDING: Duration = Duration::from_secs(7);

    /// How long a drop waits for that, which holds up its thread.
    const DROPPING: Duration = Duration::from_secs(2);

    #[derive(Debug)]
    pub(super) struct Inner {
        process: Arc<Process>,
        status: watch::Receiver<Option<ExitStatus>>,
    }

    #[derive(Debug)]
    struct Process {
        pid: u32,
        /// Until it is true, the number is still this process's.
        reaped: Mutex<bool>,
        /// Closing it tells [`crate::keep`] to end the command. `None` for a
        /// command without it ([`Own::Group`]).
        stay: Option<Mutex<Option<OwnedFd>>>,
    }

    impl Process {
        #[allow(unsafe_code)]
        fn signal(&self, signal: libc::c_int) {
            let reaped = self.reaped.lock().unwrap_or_else(PoisonError::into_inner);
            if let Ok(pid) = libc::pid_t::try_from(self.pid)
                && !*reaped
            {
                // SAFETY: plain integers; it hasn't been reaped.
                unsafe {
                    libc::kill(pid, signal);
                }
            }
        }
    }

    impl Inner {
        pub(super) fn kill(&self) {
            let Some(stay) = &self.process.stay else {
                let reaped = self.process.reaped.lock();
                if !*reaped.unwrap_or_else(PoisonError::into_inner) {
                    kill_group(self.process.pid);
                }
                return;
            };
            if stay
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .is_none()
            {
                return;
            }
            // The command may have stopped it.
            self.process.signal(libc::SIGCONT);
            let process = Arc::clone(&self.process);
            let late = move || {
                std::thread::sleep(ENDING);
                process.signal(libc::SIGKILL);
            };
            let named = std::thread::Builder::new().name("aitvaras-kill".into());
            if named.spawn(late).is_err() {
                self.process.signal(libc::SIGKILL);
            }
        }

        pub(super) fn id(&self) -> u32 {
            self.process.pid
        }

        pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            Ok(*self.status.borrow())
        }

        pub(super) async fn wait(&mut self) -> io::Result<ExitStatus> {
            let lost = || io::Error::other("lost the process's exit status");
            let status = self.status.wait_for(Option::is_some).await;
            status.map_err(|_| lost())?.ok_or_else(lost)
        }
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            if self.status.borrow().is_some() {
                return;
            }
            self.kill();
            // The caller's next step can be to clear what the sandbox relied
            // on (its placeholders), so what ran there is gone first. That
            // takes milliseconds.
            let start = std::time::Instant::now();
            while self.process.stay.is_some()
                && self.status.borrow().is_none()
                && start.elapsed() < DROPPING
            {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    #[allow(unsafe_code)]
    pub(super) fn spawn(command: &Command) -> io::Result<Child> {
        let word = match &command.own {
            Own::Group => None,
            Own::Sandbox(word) | Own::Environment(word) => Some(word.clone()),
        };
        let mut child = std::process::Command::new(&command.program);
        let mut pipe = None;
        if word.is_some() {
            // It would only say so itself, after the start.
            std::fs::metadata(&command.program)?;
            let mut ends = [0; 2];
            // SAFETY: a valid array of two ints for the call to fill, whose
            // descriptors are owned here.
            pipe = Some(unsafe {
                if libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
                    return Err(io::Error::last_os_error());
                }
                ends.map(|fd| OwnedFd::from_raw_fd(fd))
            });
            child = std::process::Command::new(crate::helper().map_err(io::Error::other)?);
        }
        default_signals(&mut child);
        if let Some([alive, _]) = &pipe {
            let alive = alive.as_raw_fd();
            child
                .args(["--keep", &alive.to_string(), &ENDING_MS.to_string(), "--"])
                .arg(&command.program);
            let stays_open = move || {
                // SAFETY: only `fcntl`, on a descriptor the child inherits.
                match unsafe { libc::fcntl(alive, libc::F_SETFD, 0) } {
                    0 => Ok(()),
                    _ => Err(io::Error::last_os_error()),
                }
            };
            // SAFETY: the closure runs in the forked child, makes one
            // async-signal-safe call and allocates nothing.
            unsafe { child.pre_exec(stays_open) };
        }
        child
            .args(&command.args)
            .current_dir(&command.cwd)
            .env_clear()
            .envs(command.env.iter().map(|(k, v)| (k, v)))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .process_group(0);
        if let Some(word) = &word {
            child.env(crate::carried::WORD_ENV, word);
        }
        let mut child = child.spawn()?;
        let process = Arc::new(Process {
            pid: child.id(),
            reaped: Mutex::new(false),
            stay: pipe.map(|[_, stay]| Mutex::new(Some(stay))),
        });
        let (sender, status) = watch::channel(None);
        // From here on, an error ends it.
        let inner = Inner {
            process: Arc::clone(&process),
            status,
        };
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        std::thread::Builder::new()
            .name(format!("aitvaras-wait-{}", process.pid))
            .spawn(move || {
                let unreaped = wait_unreaped(process.pid);
                let mut reaped = process
                    .reaped
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if unreaped && word.is_none() {
                    kill_group(process.pid);
                }
                // An error means somebody else reaped it.
                let status = child.wait();
                *reaped = true;
                drop(reaped);
                let status = status.unwrap_or_else(|_| ExitStatus::from_raw(libc::SIGKILL));
                if let Some(word) = &word
                    && status.code().is_none()
                {
                    crate::carried::end(word);
                }
                let _ = sender.send(Some(status));
            })?;
        use tokio::process::{ChildStderr, ChildStdin as Stdin, ChildStdout};
        let out = |pipe| Box::new(pipe) as ChildOutput;
        let err = |pipe| Box::new(pipe) as ChildOutput;
        Ok(Child {
            stdin: stdin
                .map(Stdin::from_std)
                .transpose()?
                .map(|s| Box::new(s) as ChildStdin),
            stdout: stdout.map(ChildStdout::from_std).transpose()?.map(out),
            stderr: stderr.map(ChildStderr::from_std).transpose()?.map(err),
            inner,
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::*;

    /// No process is ever started, so there is never one of these.
    #[derive(Debug)]
    pub(super) enum Inner {}

    impl Inner {
        pub(super) fn kill(&self) {
            match *self {}
        }

        pub(super) fn id(&self) -> u32 {
            match *self {}
        }

        pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            match *self {}
        }

        pub(super) async fn wait(&mut self) -> io::Result<ExitStatus> {
            match *self {}
        }
    }

    pub(super) fn spawn(_command: &Command) -> io::Result<Child> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Aitvaras can't start programs on this operating system",
        ))
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub(crate) mod platform {
    use std::ffi::{CString, c_char, c_int};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::ExitStatusExt;

    use tokio::net::unix::pipe;
    use tokio::sync::watch;

    use super::*;

    /// `POSIX_SPAWN_SETSID` of `<spawn.h>`, which `libc` doesn't have.
    const SETSID: c_int = 0x0400;

    type Disclaim = unsafe extern "C" fn(*mut libc::posix_spawnattr_t, c_int) -> c_int;

    #[derive(Debug)]
    pub(super) struct Inner {
        pid: u32,
        own: Own,
        group: Option<Group>,
        status: watch::Receiver<Option<ExitStatus>>,
    }

    impl Inner {
        pub(super) fn kill(&self) {
            kill(self.pid, &self.own, self.group);
        }

        pub(super) fn id(&self) -> u32 {
            self.pid
        }

        pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            Ok(*self.status.borrow())
        }

        pub(super) async fn wait(&mut self) -> io::Result<ExitStatus> {
            let status = self
                .status
                .wait_for(Option::is_some)
                .await
                .map_err(|_| io::Error::other("lost the process's exit status"))?;
            status.ok_or_else(|| io::Error::other("lost the process's exit status"))
        }
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            if self.status.borrow().is_none() {
                self.kill();
            }
        }
    }

    type Responsible = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;

    /// The group a command inside [`KEPT`] leads.
    #[derive(Clone, Copy, Debug)]
    struct Group {
        id: libc::pid_t,
        /// macOS's number for the leader, which it never gives out again.
        leader: Option<u64>,
    }

    impl Group {
        fn of(id: libc::pid_t) -> Self {
            Self {
                id,
                leader: unique(id),
            }
        }

        /// Signals the group, if it is still the command's: the shell that
        /// stays with it reaps the leader, and then its number can be somebody
        /// else's once the group is empty.
        fn signal(self, signal: c_int) {
            let now = unique(self.id);
            if now.is_some() && now != self.leader {
                return;
            }
            // SAFETY: `getpgid` takes a plain integer.
            let member = |pid: &libc::pid_t| unsafe { libc::getpgid(*pid) } == self.id;
            let mut members = all_pids().into_iter().filter(member);
            if self.id > 1 && members.any(crate::carried::descends) {
                // SAFETY: `kill` takes plain integers.
                unsafe {
                    libc::kill(-self.id, signal);
                }
            }
        }
    }

    /// `p_uniqueid` of a running process.
    fn unique(pid: libc::pid_t) -> Option<u64> {
        /// `struct proc_uniqidentifierinfo` of `<sys/proc_info.h>`: the
        /// program's UUID, this process's number, its parent's and three
        /// more.
        type Unique = [u64; 7];
        const PROC_PIDUNIQIDENTIFIERINFO: c_int = 17;
        let mut found: Unique = [0; 7];
        let size = std::mem::size_of::<Unique>() as c_int;
        // SAFETY: `found` is `size` bytes of plain numbers to fill.
        let filled = unsafe {
            libc::proc_pidinfo(
                pid,
                PROC_PIDUNIQIDENTIFIERINFO,
                0,
                found.as_mut_ptr().cast(),
                size,
            )
        };
        (filled == size && found[2] != 0).then_some(found[2])
    }

    /// Kills the running child `pid`, its groups and everything it started
    /// that left them. The child is stopped first, so it starts
    /// nothing new meanwhile, and dies last: until then the others name it
    /// as responsible.
    fn kill(pid: u32, own: &Own, group: Option<Group>) {
        if let Ok(root) = libc::pid_t::try_from(pid)
            && root > 1
        {
            // SAFETY: `kill` takes plain integers. The group is our own
            // child's, which hasn't been reaped.
            unsafe {
                libc::kill(-root, libc::SIGSTOP);
            }
            if let Some(group) = group {
                group.signal(libc::SIGSTOP);
            }
            // Again until nothing is left: one of them may have started
            // another before it died.
            for _ in 0..50 {
                let started = match own {
                    Own::Environment(word) => crate::carried::started(Some(root), word),
                    Own::Group | Own::Sandbox(_) => started_by(root),
                };
                if !kill_all(&started) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        if let Some(group) = group {
            group.signal(libc::SIGKILL);
        }
        kill_group(pid);
        end_rest(own);
    }

    /// Kills processes that were found to be a command's a moment ago, and
    /// says whether there were any.
    pub(super) fn kill_all(found: &[libc::pid_t]) -> bool {
        for pid in found {
            // SAFETY: `kill` takes plain integers and has no memory effects.
            unsafe {
                libc::kill(*pid, libc::SIGKILL);
            }
        }
        !found.is_empty()
    }

    /// The two names that [`crate::Policy::mark`] allows and denies.
    pub(super) struct Marked {
        check: Check,
        yes: CString,
        no: CString,
    }

    type Check = unsafe extern "C" fn(libc::pid_t, *const c_char, c_int, ...) -> c_int;

    impl Marked {
        pub(super) fn new(mark: &str) -> Option<Self> {
            // SAFETY: looking up a symbol by a NUL-terminated name has no
            // effects; a null result is handled.
            let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"sandbox_check".as_ptr()) };
            if symbol.is_null() {
                return None;
            }
            let [yes, no] = crate::seatbelt::mark_names(mark);
            Some(Self {
                // SAFETY: the symbol is libSystem's `int sandbox_check(pid_t,
                // const char *operation, int filter, ...)`.
                check: unsafe { std::mem::transmute::<*mut libc::c_void, Check>(symbol) },
                yes: CString::new(yes).ok()?,
                no: CString::new(no).ok()?,
            })
        }

        /// A process without a sandbox is allowed both names, one in another
        /// sandbox both or neither, and one that is gone neither.
        pub(super) fn has(&self, pid: u32) -> bool {
            // SANDBOX_FILTER_GLOBAL_NAME | SANDBOX_CHECK_NO_REPORT
            const FILTER: c_int = 2 | 0x4000_0000;
            let Some(pid) = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 1) else {
                return false;
            };
            let denied = |name: &CString| {
                // SAFETY: both strings end with a NUL and outlive the call,
                // and this filter takes one string.
                unsafe { (self.check)(pid, c"mach-lookup".as_ptr(), FILTER, name.as_ptr()) }
            };
            denied(&self.yes) == 0 && denied(&self.no) == 1
        }

        pub(super) fn kill(&self) -> bool {
            let mut found = false;
            for pid in all_pids() {
                if u32::try_from(pid).is_ok_and(|pid| self.has(pid)) {
                    found = true;
                    // SAFETY: `kill` takes plain integers and has no memory
                    // effects.
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                }
            }
            found
        }
    }

    pub(crate) fn all_pids() -> Vec<libc::pid_t> {
        let mut pids: Vec<libc::pid_t> = vec![0; 32_768];
        let bytes = c_int::try_from(std::mem::size_of_val(pids.as_slice())).unwrap_or(0);
        // SAFETY: `pids` is a buffer of `bytes` bytes for the call to fill.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(usize::try_from(count).unwrap_or(0));
        pids
    }

    /// The living processes `root` is responsible for, besides itself.
    fn started_by(root: libc::pid_t) -> Vec<libc::pid_t> {
        let mut pids = all_pids();
        pids.retain(|pid| *pid > 1 && *pid != root && responsible(*pid) == Some(root));
        pids
    }

    /// Who macOS holds responsible for `pid`. `None` if it doesn't say.
    pub(crate) fn responsible(pid: libc::pid_t) -> Option<libc::pid_t> {
        // SAFETY: looking up a symbol by a NUL-terminated name has no
        // effects; a null result is handled.
        let symbol = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"responsibility_get_pid_responsible_for_pid".as_ptr(),
            )
        };
        if symbol.is_null() {
            return None;
        }
        // SAFETY: the symbol is libSystem's
        // `pid_t responsibility_get_pid_responsible_for_pid(pid_t)`, which
        // takes and returns a plain integer.
        let by = unsafe { std::mem::transmute::<*mut libc::c_void, Responsible>(symbol)(pid) };
        (by > 0).then_some(by)
    }

    pub(crate) fn cstring(bytes: &[u8]) -> io::Result<CString> {
        CString::new(bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL byte in the command"))
    }

    /// A pipe whose two ends close on exec.
    fn pipe_pair() -> io::Result<(OwnedFd, OwnedFd)> {
        let mut fds = [0 as c_int; 2];
        // SAFETY: `fds` is a valid array of two ints for `pipe` to fill.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `pipe` succeeded, so both are open descriptors this code
        // now owns, each exactly once.
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let above = |fd: &OwnedFd| {
            // Above the numbers the child gets them as, so that putting one in
            // its place never closes another.
            // SAFETY: `fd` is open; this makes a new descriptor.
            let new = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
            if new < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `new` is open, and only this owns it.
            Ok(unsafe { OwnedFd::from_raw_fd(new) })
        };
        Ok((above(&read)?, above(&write)?))
    }

    /// Owns the spawn attribute objects and destroys them.
    pub(crate) struct Attrs {
        pub(crate) attr: libc::posix_spawnattr_t,
        actions: libc::posix_spawn_file_actions_t,
    }

    impl Attrs {
        pub(crate) fn new() -> io::Result<Self> {
            // SAFETY: zeroed is a valid placeholder for these opaque pointer
            // types; they are initialized right after, before any other use.
            unsafe {
                let mut attr: libc::posix_spawnattr_t = std::mem::zeroed();
                let mut actions: libc::posix_spawn_file_actions_t = std::mem::zeroed();
                check(libc::posix_spawnattr_init(&mut attr))?;
                if let Err(error) = check(libc::posix_spawn_file_actions_init(&mut actions)) {
                    libc::posix_spawnattr_destroy(&mut attr);
                    return Err(error);
                }
                Ok(Self { attr, actions })
            }
        }
    }

    impl Drop for Attrs {
        fn drop(&mut self) {
            // SAFETY: both were initialized in `spawn` before an `Attrs`
            // existed, and are destroyed once, here.
            unsafe {
                libc::posix_spawnattr_destroy(&mut self.attr);
                libc::posix_spawn_file_actions_destroy(&mut self.actions);
            }
        }
    }

    pub(crate) fn check(code: c_int) -> io::Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code))
        }
    }

    /// Makes what starts with `attrs` responsible for itself.
    pub(crate) fn set_disclaimed(attrs: &mut Attrs) -> io::Result<()> {
        // SAFETY: looking up a symbol by a NUL-terminated name has no
        // effects; a null result is handled.
        let symbol = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"responsibility_spawnattrs_setdisclaim".as_ptr(),
            )
        };
        if symbol.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "this macOS can't start programs without Aitvaras's privacy permissions",
            ));
        }
        // SAFETY: the symbol is libSystem's
        // `int responsibility_spawnattrs_setdisclaim(posix_spawnattr_t *, int)`.
        let disclaim: Disclaim =
            unsafe { std::mem::transmute::<*mut libc::c_void, Disclaim>(symbol) };
        // SAFETY: the attributes are initialized and owned by `attrs`.
        check(unsafe { disclaim(&mut attrs.attr, 1) })
    }

    /// What the started process has as its input and output.
    pub(crate) enum Stdio<'a> {
        /// These descriptors from 0 on, in a process group of its own.
        Pipes(&'a [&'a OwnedFd]),
        /// This terminal, which the process controls, in a session of its
        /// own.
        Terminal(&'a std::path::Path),
    }

    /// Starts `command`, responsible for itself (see the module docs).
    pub(crate) fn launch(command: &Command, stdio: &Stdio<'_>) -> io::Result<libc::pid_t> {
        let program = cstring(command.program.as_os_str().as_bytes())?;
        let cwd = cstring(command.cwd.as_os_str().as_bytes())?;
        let mut argv_owned = vec![program.clone()];
        for arg in &command.args {
            argv_owned.push(cstring(arg.as_bytes())?);
        }
        let mut envp_owned = Vec::with_capacity(command.env.len());
        for (key, value) in &command.env {
            envp_owned.push(cstring(format!("{key}={value}").as_bytes())?);
        }
        let mut argv: Vec<*const c_char> = argv_owned.iter().map(|s| s.as_ptr()).collect();
        argv.push(std::ptr::null());
        let mut envp: Vec<*const c_char> = envp_owned.iter().map(|s| s.as_ptr()).collect();
        envp.push(std::ptr::null());

        let terminal = match stdio {
            Stdio::Terminal(path) => Some(cstring(path.as_os_str().as_bytes())?),
            Stdio::Pipes(_) => None,
        };

        let mut attrs = Attrs::new()?;
        set_disclaimed(&mut attrs)?;
        let mut pid: libc::pid_t = 0;
        // SAFETY: every pointer passed below is valid for the call: the
        // attribute objects are initialized and owned by `attrs`, the
        // strings and the NULL-terminated `argv`/`envp` arrays outlive the
        // call, and the descriptors are open.
        unsafe {
            let own = match stdio {
                Stdio::Pipes(_) => libc::POSIX_SPAWN_SETPGROUP,
                Stdio::Terminal(_) => SETSID,
            };
            let flags = libc::POSIX_SPAWN_CLOEXEC_DEFAULT
                | own
                | libc::POSIX_SPAWN_SETSIGDEF
                | libc::POSIX_SPAWN_SETSIGMASK;
            check(libc::posix_spawnattr_setflags(
                &mut attrs.attr,
                flags as libc::c_short,
            ))?;
            check(libc::posix_spawnattr_setpgroup(&mut attrs.attr, 0))?;
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            check(libc::posix_spawnattr_setsigmask(&mut attrs.attr, &set))?;
            // Whatever Aitvaras ignores (SIGPIPE, always), the agent gets
            // the default. These two always have it.
            libc::sigfillset(&mut set);
            libc::sigdelset(&mut set, libc::SIGKILL);
            libc::sigdelset(&mut set, libc::SIGSTOP);
            check(libc::posix_spawnattr_setsigdefault(&mut attrs.attr, &set))?;

            let actions = &mut attrs.actions;
            match (stdio, &terminal) {
                (Stdio::Pipes(fds), _) => {
                    for (to, from) in (0..).zip(*fds) {
                        check(libc::posix_spawn_file_actions_adddup2(
                            actions,
                            from.as_raw_fd(),
                            to,
                        ))?;
                    }
                }
                // The first terminal a new session opens is the one it is
                // controlled by.
                (Stdio::Terminal(_), Some(path)) => {
                    check(libc::posix_spawn_file_actions_addopen(
                        actions,
                        0,
                        path.as_ptr(),
                        libc::O_RDWR,
                        0,
                    ))?;
                    for to in [1, 2] {
                        check(libc::posix_spawn_file_actions_adddup2(actions, 0, to))?;
                    }
                }
                (Stdio::Terminal(_), None) => {}
            }
            check(libc::posix_spawn_file_actions_addchdir_np(
                actions,
                cwd.as_ptr(),
            ))?;

            check(libc::posix_spawn(
                &mut pid,
                program.as_ptr(),
                &attrs.actions,
                &attrs.attr,
                argv.as_ptr() as *const *mut c_char,
                envp.as_ptr() as *const *mut c_char,
            ))?;
        }
        Ok(pid)
    }

    /// Runs `"$@"`, says on 3 its number and then how it ended, and then stays until it is killed
    /// or Aitvaras is gone: once it ends itself, macOS no longer says which of
    /// its own programs the command started.
    ///
    /// The command leads a group of its own (`set -m`), so a signal it sends
    /// to its group doesn't end this shell. What this shell has to say about
    /// it isn't the command's output.
    const KEPT: &str = r#"exec 5>&2 2>/dev/null
set -m
"$@" 2>&5 5>&- 3>&- 4<&- &
echo "$!" >&3
wait $!
echo "$?" >&3
read -r _ <&4"#;

    /// `command` inside [`KEPT`], with the word its processes carry.
    fn kept(command: &Command, word: &str) -> Command {
        let mut kept = command.clone();
        kept.program = PathBuf::from("/bin/bash");
        // `-p`: nothing in the environment runs in this shell.
        kept.args = ["-p", "-c", KEPT, "bash"].map(str::to_owned).to_vec();
        kept.args
            .push(command.program.to_string_lossy().into_owned());
        kept.args.extend(command.args.iter().cloned());
        let name = crate::carried::WORD_ENV;
        kept.env.retain(|(key, _)| key != name);
        kept.env.push((name.to_owned(), word.to_owned()));
        kept
    }

    pub(super) fn spawn(command: &Command) -> io::Result<Child> {
        let (stdin_read, stdin_write) = pipe_pair()?;
        let (stdout_read, stdout_write) = pipe_pair()?;
        let (stderr_read, stderr_write) = pipe_pair()?;
        let own = command.own.clone();
        let mut group = None;
        let (pid, kept) = if let Own::Environment(word) = &own {
            let (said, says) = pipe_pair()?;
            let (waits, stay) = pipe_pair()?;
            let pid = launch(
                &self::kept(command, word),
                &Stdio::Pipes(&[&stdin_read, &stdout_write, &stderr_write, &says, &waits]),
            )?;
            drop((says, waits));
            // Its first line comes at once, or none, when it is gone.
            let mut said = std::io::BufReader::new(std::fs::File::from(said));
            let mut line = String::new();
            let _ = std::io::BufRead::read_line(&mut said, &mut line);
            group = line.trim_end().parse().ok().map(Group::of);
            (pid, Some((said, stay)))
        } else {
            let pipes = [&stdin_read, &stdout_write, &stderr_write];
            (launch(command, &Stdio::Pipes(&pipes))?, None)
        };
        drop((stdin_read, stdout_write, stderr_write));
        let pid_u32 = u32::try_from(pid).map_err(|_| io::Error::other("bad pid"))?;

        let (sender, status) = watch::channel(None);
        let ending = own.clone();
        std::thread::Builder::new()
            .name(format!("aitvaras-wait-{pid}"))
            .spawn(move || {
                let mut ended = None;
                if let Some((mut said, _stay)) = kept {
                    // Nothing, when it was killed.
                    let mut line = String::new();
                    let _ = std::io::BufRead::read_line(&mut said, &mut line);
                    ended = line.trim_end().parse::<u8>().ok();
                    if ended.is_some() {
                        kill(pid_u32, &ending, group);
                    }
                }
                // Exited but not yet reaped: the rest of its group goes, and
                // what left that.
                if wait_unreaped(pid_u32) {
                    kill_group(pid_u32);
                    if let Some(group) = group {
                        group.signal(libc::SIGKILL);
                    }
                    end_rest(&ending);
                }
                let mut raw: c_int = 0;
                loop {
                    // SAFETY: `raw` is a valid int to receive the status of
                    // our own child.
                    let reaped = unsafe { libc::waitpid(pid, &mut raw, 0) };
                    if reaped == pid {
                        let raw = ended.map_or(raw, |code| c_int::from(code) << 8);
                        let _ = sender.send(Some(ExitStatus::from_raw(raw)));
                        return;
                    }
                    if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                        // Someone else reaped it; report a kill.
                        let _ = sender.send(Some(ExitStatus::from_raw(libc::SIGKILL)));
                        return;
                    }
                }
            })?;

        Ok(Child {
            stdin: Some(Box::new(pipe::Sender::from_owned_fd(stdin_write)?)),
            stdout: Some(Box::new(pipe::Receiver::from_owned_fd(stdout_read)?)),
            stderr: Some(Box::new(pipe::Receiver::from_owned_fd(stderr_read)?)),
            inner: Inner {
                pid: pid_u32,
                own,
                group,
                status,
            },
        })
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    fn sh(script: &str) -> Command {
        Command {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            env: vec![
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("ONLY".into(), "this".into()),
            ],
            own: Own::Group,
        }
    }

    #[tokio::test]
    async fn pipes_env_and_cwd_reach_the_child() {
        let mut child = spawn(&sh("read line; echo \"$line $ONLY $HOME\"; echo err >&2")).unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"hello\n").await.unwrap();
        drop(stdin);
        let mut out = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .await
            .unwrap();
        let mut err = String::new();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .await
            .unwrap();
        assert_eq!(out, "hello this \n");
        assert_eq!(err, "err\n");
        assert_eq!(child.wait().await.unwrap().code(), Some(0));
    }

    /// An ignored signal stays ignored across fork and exec (#378).
    #[tokio::test]
    async fn signals_this_process_ignores_work_in_the_child() {
        ignore_signals();
        let mut child = spawn(&sh(IGNORED_SCRIPT)).unwrap();
        let mut out = String::new();
        let mut stdout = child.stdout.take().unwrap();
        stdout.read_to_string(&mut out).await.unwrap();
        assert_eq!(out, "", "still ignored");
        assert!(child.wait().await.unwrap().success());
    }

    /// Programs started with std's `Command` alone (git, gh) take no
    /// [`default_signals`]: std itself gives them SIGPIPE's default.
    #[test]
    fn a_plain_command_starts_with_the_default_sigpipe() {
        ignore_signals();
        let status = std::process::Command::new("/bin/sh")
            .args(["-c", "kill -s PIPE $$"])
            .status()
            .unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGPIPE));
    }

    #[tokio::test]
    async fn kill_ends_the_whole_group() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived");
        let script = format!("(sleep 2; touch '{}') & sleep 30", marker.display());
        let mut child = spawn(&sh(&script)).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let status = child.kill().await.unwrap();
        assert_eq!(status.code(), None, "killed by a signal");
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        assert!(!marker.exists(), "the background job outlived the kill");
    }

    /// Pi runs each command in a session of its own, and a command can
    /// leave its shell's group and parent altogether.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn kill_ends_what_left_the_group() {
        for drop_it in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let pids = dir.path().join("pids");
            // Forks twice and leaves the session: its parent is launchd.
            let script = format!(
                "/usr/bin/perl -e 'use POSIX; exit if fork; setsid; exit if fork; \
                 open F, \">{0}.tmp\"; print F $$; close F; rename \"{0}.tmp\", \"{0}\"; \
                 close STDOUT; close STDERR; sleep 20'; sleep 20",
                pids.display()
            );
            let mut child = spawn(&sh(&script)).unwrap();
            let pid: libc::pid_t = loop {
                if let Ok(text) = std::fs::read_to_string(&pids) {
                    break text.parse().unwrap();
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            };
            if drop_it {
                drop(child);
            } else {
                child.kill().await.unwrap();
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            // SAFETY: signal 0 only asks whether the process is there.
            while unsafe { libc::kill(pid, 0) } == 0 {
                assert!(std::time::Instant::now() < deadline, "it outlived the kill");
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
    }

    /// A stopped process hasn't exited: nothing kills it.
    #[tokio::test]
    async fn a_stopped_process_goes_on_later() {
        let mut child = spawn(&sh("kill -s STOP $$; echo on")).unwrap();
        let pid = libc::pid_t::try_from(child.id()).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(child.try_wait().unwrap().is_none());
        // SAFETY: `kill` takes plain integers; the child is still ours.
        unsafe { libc::kill(pid, libc::SIGCONT) };
        assert_eq!(child.wait().await.unwrap().code(), Some(0));
    }

    #[tokio::test]
    async fn the_group_ends_when_its_leader_exits() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived");
        let script = format!("(sleep 2; touch '{}') >/dev/null 2>&1 &", marker.display());
        let mut child = spawn(&sh(&script)).unwrap();
        assert_eq!(child.wait().await.unwrap().code(), Some(0));
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        assert!(!marker.exists(), "the background job outlived its leader");
    }

    #[tokio::test]
    async fn a_missing_program_fails_to_spawn() {
        let mut command = sh("true");
        command.program = PathBuf::from("/nonexistent/aitvaras-test");
        assert!(spawn(&command).is_err());
    }

    #[tokio::test]
    async fn exit_codes_come_through() {
        let mut child = spawn(&sh("exit 7")).unwrap();
        assert_eq!(child.wait().await.unwrap().code(), Some(7));
        assert_eq!(child.try_wait().unwrap().and_then(|s| s.code()), Some(7));
    }
}
