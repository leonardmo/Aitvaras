//! Linux: the helper's second job, `aitvaras-sandbox --keep <fd> <ms> --
//! <program> [args…]`. It stays in front of a command that [`crate::spawn`] starts and
//! ends with everything the command started.
//!
//! It asks the kernel to be the parent of every process below it that loses
//! its own (`PR_SET_CHILD_SUBREAPER`). So whatever a program does (another
//! group or session, a double fork, another environment), it stays below this
//! process, and nothing else ever is. It only ends its own children, whose
//! numbers can't belong to anyone else before it has reaped them, until it has
//! none left.
//!
//! It ends them when the command has ended, and when the pipe `<fd>` closes:
//! Aitvaras holds the other end, and lets go of it to stop the command or by
//! being gone itself. If this process is killed, or kills itself because it
//! couldn't end everything within `<ms>`, the word in the environment says what to
//! end ([`crate::carried`]).
//!
//! The command can take away what this process may use (`prlimit`). So
//! everything it needs to end its children is open before the command starts,
//! and it doesn't use `poll`, which fails under such a limit.

use std::ffi::OsString;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

/// What Aitvaras or the system may send this process: it goes to the command.
const FORWARDED: [libc::c_int; 6] = [
    libc::SIGTERM,
    libc::SIGINT,
    libc::SIGHUP,
    libc::SIGQUIT,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// Runs the command and says how it ended, as a shell would (128 and the
/// signal for one that was killed).
#[allow(unsafe_code)]
pub(crate) fn keep(
    alive: RawFd,
    ending: Duration,
    program: &OsString,
    args: &[OsString],
) -> Result<ExitCode, String> {
    let last = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
    // SAFETY: plain syscalls on integers and on structs that outlive them.
    let signals = unsafe {
        if libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) != 0 {
            return Err(last("can't stay with the command"));
        }
        // Not for the command.
        if libc::fcntl(alive, libc::F_SETFD, libc::FD_CLOEXEC) != 0 {
            return Err(last("no pipe to Aitvaras"));
        }
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in FORWARDED.into_iter().chain([libc::SIGCHLD]) {
            libc::sigaddset(&mut set, signal);
        }
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK)
    };
    if signals < 0 {
        return Err(last("can't wait for the command"));
    }
    let processes = Processes::open().map_err(|error| format!("no /proc: {error}"))?;
    let events = wait_for([alive, signals]).map_err(|_| last("can't wait for the command"))?;
    let child = start(program, args)?;
    let mut status = None;
    'runs: loop {
        let mut event = libc::epoll_event { events: 0, u64: 0 };
        // SAFETY: a valid struct for the call to fill.
        let ready = unsafe { libc::epoll_wait(events, &mut event, 1, -1) };
        let ended = match ready {
            1 => event.u64 == 0,
            _ => std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted,
        };
        // Aitvaras let go, or there is no way to tell any more.
        if ended {
            break;
        }
        while let Some(signal) = next(signals) {
            if signal != libc::SIGCHLD {
                // SAFETY: plain integers; the child hasn't been reaped.
                unsafe {
                    libc::kill(child, signal);
                }
            }
        }
        while let Children::Ended(pid, ended) = reap() {
            if pid == child {
                status = Some(ended);
                break 'runs;
            }
        }
    }
    let start = Instant::now();
    loop {
        let children = reap();
        if matches!(children, Children::None) {
            break;
        }
        if start.elapsed() > ending {
            // Aitvaras has to know that something may be left.
            // SAFETY: plain integers; this process ends here.
            unsafe {
                libc::kill(libc::getpid(), libc::SIGKILL);
            }
        }
        if let Children::Ended(pid, ended) = children {
            if pid == child {
                status = Some(ended);
            }
            continue;
        }
        if !processes.end_children() {
            break;
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    let code = status.map_or(1, |status| match libc::WIFEXITED(status) {
        true => libc::WEXITSTATUS(status),
        false => 128 + libc::WTERMSIG(status),
    });
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

/// A descriptor to wait for `fds` with, each known by its place.
#[allow(unsafe_code)]
fn wait_for(fds: [RawFd; 2]) -> std::io::Result<RawFd> {
    // SAFETY: plain syscalls; `event` outlives the one that reads it.
    unsafe {
        let events = libc::epoll_create1(libc::EPOLL_CLOEXEC);
        for (place, fd) in (0..).zip(fds) {
            let mut event = libc::epoll_event {
                events: libc::EPOLLIN as u32,
                u64: place,
            };
            if libc::epoll_ctl(events, libc::EPOLL_CTL_ADD, fd, &mut event) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(events)
    }
}

/// Starts the command in a group of its own, so that a signal it sends to its
/// group doesn't end this process, and lets go of its input and output.
#[allow(unsafe_code)]
fn start(program: &OsString, args: &[OsString]) -> Result<libc::pid_t, String> {
    let me = std::process::id();
    let leave = leaves_profile(program);
    let mut command = Command::new(program);
    command.args(args).process_group(0);
    crate::spawn::default_signals(&mut command);
    let ready = move || {
        // SAFETY: only async-signal-safe calls, on plain integers and
        // constant strings.
        unsafe {
            // The command itself ends with this process, however that ends.
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            if u32::try_from(libc::getppid()) != Ok(me) {
                libc::_exit(126);
            }
            if leave {
                const TO: &[u8] = b"exec unconfined";
                let file = libc::open(
                    c"/proc/self/attr/apparmor/exec".as_ptr(),
                    libc::O_WRONLY | libc::O_CLOEXEC,
                );
                let written = libc::write(file, TO.as_ptr().cast(), TO.len());
                if usize::try_from(written) != Ok(TO.len()) {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(file);
            }
        }
        Ok(())
    };
    // SAFETY: the closure runs in the forked child and allocates nothing.
    let child = unsafe { command.pre_exec(ready) }
        .spawn()
        .map_err(|error| format!("can't run {}: {error}", program.display()))?;
    // SAFETY: plain syscalls; the descriptors 0 to 2 are this process's own.
    unsafe {
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
        for fd in 0..3 {
            if null < 0 || libc::dup2(null, fd) < 0 {
                libc::close(fd);
            }
        }
    }
    libc::pid_t::try_from(child.id()).map_err(|error| error.to_string())
}

/// Whether the command has to be taken out of this helper's AppArmor profile
/// (`deploy/apparmor/aitvaras-sandbox`), which allows user namespaces and which
/// it would inherit. The helper itself, for a command in the sandbox, needs it.
fn leaves_profile(program: &OsString) -> bool {
    let same = |me: std::path::PathBuf| Some(me) == std::fs::canonicalize(program).ok();
    !std::env::current_exe().is_ok_and(same)
        && std::fs::read_to_string("/proc/self/attr/apparmor/current")
            .is_ok_and(|profile| profile.starts_with(crate::HELPER))
}

#[allow(unsafe_code)]
fn next(signals: RawFd) -> Option<libc::c_int> {
    let size = std::mem::size_of::<libc::signalfd_siginfo>();
    // SAFETY: `info` is `size` bytes of plain numbers for the call to fill.
    let info = unsafe {
        let mut info: libc::signalfd_siginfo = std::mem::zeroed();
        let read = libc::read(signals, (&raw mut info).cast(), size);
        (usize::try_from(read) == Ok(size)).then_some(info)
    };
    libc::c_int::try_from(info?.ssi_signo).ok()
}

enum Children {
    /// This one has ended, and how.
    Ended(libc::pid_t, libc::c_int),
    Run,
    None,
}

#[allow(unsafe_code)]
fn reap() -> Children {
    let mut status = 0;
    // SAFETY: `status` is a valid int for the call to fill.
    match unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG | libc::__WALL) } {
        0 => Children::Run,
        pid if pid > 0 => Children::Ended(pid, status),
        _ => Children::None,
    }
}

/// The open `/proc`. Listing it again takes no other descriptor.
struct Processes(std::ptr::NonNull<libc::DIR>);

impl Processes {
    #[allow(unsafe_code)]
    fn open() -> std::io::Result<Self> {
        // SAFETY: a constant string. It is closed for the command.
        let dir = unsafe { libc::opendir(c"/proc".as_ptr()) };
        std::ptr::NonNull::new(dir)
            .map(Self)
            .ok_or_else(std::io::Error::last_os_error)
    }

    /// Kills this process's children, each as soon as it is found; what those
    /// had started are its children next. False when there are only ones that
    /// can't be killed: another user's (`sudo`).
    #[allow(unsafe_code)]
    fn end_children(&self) -> bool {
        let (mut killed, mut refused) = (false, false);
        // SAFETY: the folder is open, and only this thread reads it. An entry
        // is used before the next one is read.
        unsafe {
            libc::rewinddir(self.0.as_ptr());
            while let Some(entry) = libc::readdir(self.0.as_ptr()).as_ref() {
                let name = std::ffi::CStr::from_ptr(entry.d_name.as_ptr());
                let pid = name.to_str().ok().and_then(|name| name.parse().ok());
                if let Some(pid) = pid.filter(|pid| is_child(*pid)) {
                    // It hasn't been reaped, which only this thread does, so
                    // the number is still its own.
                    match libc::kill(pid, libc::SIGKILL) {
                        0 => killed = true,
                        _ => refused = true,
                    }
                }
            }
        }
        killed || !refused
    }
}

/// Whether `pid` is a child of this process: the kernel waits for no other.
#[allow(unsafe_code)]
fn is_child(pid: libc::pid_t) -> bool {
    let Ok(id) = libc::id_t::try_from(pid) else {
        return false;
    };
    let how = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT | libc::__WALL;
    // SAFETY: `info` is plain numbers for the call to fill; nothing is reaped.
    id > 0
        && unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(libc::P_PID, id, &mut info, how) == 0
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_children_count() {
        let mut child = Command::new("sleep").arg("5").spawn().unwrap();
        let pid = libc::pid_t::try_from(child.id()).unwrap();
        assert!(is_child(pid));
        child.kill().unwrap();
        child.wait().unwrap();
        let me = libc::pid_t::try_from(std::process::id()).unwrap();
        for other in [pid, me, 1, 0, -1] {
            assert!(!is_child(other), "{other}");
        }
    }
}
