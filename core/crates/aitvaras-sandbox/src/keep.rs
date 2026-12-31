//! Linux: the helper's second job, `aitvaras-sandbox --keep <fd> -- <program>
//! [args…]`. It stays in front of a command that [`crate::spawn`] starts and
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
//! being gone itself. If this process is killed, the word in the environment
//! says what to end ([`crate::carried`]).

use std::ffi::OsString;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

/// How long what was killed may take to be gone. Only a process that hangs in
/// the kernel needs more.
const ENDING: Duration = Duration::from_secs(5);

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
    let child = start(program, args)?;
    let mut status = None;
    'runs: loop {
        let wait = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut fds = [wait(alive), wait(signals)];
        // SAFETY: two valid structs for the call to fill.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if ready < 0 {
            continue;
        }
        if fds[0].revents != 0 {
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
        while let Some((pid, ended)) = reap() {
            if pid == child {
                status = Some(ended);
                break 'runs;
            }
        }
    }
    let start = Instant::now();
    while end_children() && start.elapsed() < ENDING {
        while let Some((pid, ended)) = reap() {
            if pid == child {
                status = Some(ended);
            }
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    let code = status.map_or(1, |status| match libc::WIFEXITED(status) {
        true => libc::WEXITSTATUS(status),
        false => 128 + libc::WTERMSIG(status),
    });
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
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

/// A child that has ended, and how.
#[allow(unsafe_code)]
fn reap() -> Option<(libc::pid_t, libc::c_int)> {
    let mut status = 0;
    // SAFETY: `status` is a valid int for the call to fill.
    let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
    (pid > 0).then_some((pid, status))
}

/// Kills this process's children, each as soon as it is found, and says
/// whether there was any that could be. What those had started are its
/// children next.
#[allow(unsafe_code)]
fn end_children() -> bool {
    let me = std::process::id();
    let mut any = false;
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|pid| pid.parse().ok()) else {
            continue;
        };
        let stat = std::fs::read(entry.path().join("stat")).unwrap_or_default();
        if parent(&stat) == Some(me) {
            // SAFETY: plain integers. The child hasn't been reaped, which only
            // this thread does, so the number is still its own. One of
            // another user's (`sudo`) can't be ended.
            any |= unsafe { libc::kill(pid, libc::SIGKILL) } == 0;
        }
    }
    any
}

/// The parent in `/proc/<pid>/stat`. The name before it can hold anything.
fn parent(stat: &[u8]) -> Option<u32> {
    let end = stat.iter().rposition(|byte| *byte == b')')?;
    let rest = std::str::from_utf8(&stat[end + 1..]).ok()?;
    rest.split_ascii_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_programs_name_doesnt_hide_its_parent() {
        assert_eq!(parent(b"12 (a) S 1 (b) S 7 12 12 0"), Some(7));
        for bad in [&b""[..], b"12", b"12 (a)", b"12 (a) S", b"12 (a) S x"] {
            assert_eq!(parent(bad), None);
        }
    }
}
