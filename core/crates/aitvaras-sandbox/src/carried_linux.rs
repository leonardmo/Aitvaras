//! Linux: ends what a command started when the process that would do that
//! ([`crate::keep`]) was killed.
//!
//! [`crate::spawn`] gives the command a random word in its environment, which
//! everything it starts inherits, in any session and under any parent. The
//! system shows it for every program of the same user, also to Aitvaras when
//! the program is in a sandbox.
//!
//! These processes are left alone:
//!
//! - One in another control group than Aitvaras. What a program starts stays in
//!   its group; only the service manager puts something elsewhere, such as an
//!   app the user opened, which can have the word from a request the command
//!   made.
//! - One that took the word out of its environment, or that hides it (a program
//!   with extra rights, `ssh-agent`). Nothing says whose it is.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::time::Duration;

/// The variable with the word.
pub(crate) const WORD_ENV: &str = "AITVARAS_COMMAND";

/// Kills everything that carries `word`, until there is nothing left. Blocks
/// for a moment while there is any.
pub(crate) fn end(word: &str) {
    let wanted = format!("{WORD_ENV}={word}");
    for _ in 0..200 {
        if !end_once(wanted.as_bytes()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[allow(unsafe_code)]
fn end_once(wanted: &[u8]) -> bool {
    let ours = std::fs::read("/proc/self/cgroup").unwrap_or_default();
    let mut found = false;
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|pid| pid.parse::<libc::pid_t>().ok())
        else {
            continue;
        };
        // Opened before it is looked at: if the number is another process's by
        // now, the signal goes nowhere.
        // SAFETY: a plain syscall that makes a descriptor.
        let process = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        let Some(process) = libc::c_int::try_from(process).ok().filter(|fd| *fd >= 0) else {
            continue;
        };
        // SAFETY: the descriptor is open, and only this owns it.
        let process = unsafe { OwnedFd::from_raw_fd(process) };
        if !carries(&entry.path(), wanted, &ours) {
            continue;
        }
        // SAFETY: the descriptor is open; no signal information is passed.
        found |= unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                process.as_raw_fd(),
                libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        } == 0;
    }
    found
}

/// Whether `wanted` is one of the variables the process started with, not one
/// of its arguments: anybody can name the word there.
fn carries(process: &Path, wanted: &[u8], ours: &[u8]) -> bool {
    let variables = std::fs::read(process.join("environ")).unwrap_or_default();
    !ours.is_empty()
        && variables.split(|byte| *byte == 0).any(|one| one == wanted)
        && std::fs::read(process.join("cgroup")).is_ok_and(|group| group == ours)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_variable_in_our_control_group_counts() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, said: &str| std::fs::write(dir.path().join(file), said).unwrap();
        let carries = |ours: &str| carries(dir.path(), b"AITVARAS_COMMAND=a", ours.as_bytes());
        write("cmdline", "sh\0AITVARAS_COMMAND=a\0");
        write("cgroup", "0::/x\n");
        assert!(!carries("0::/x\n"), "no environment");
        write(
            "environ",
            "PATH=/bin\0AITVARAS_COMMAND=ab\0A=AITVARAS_COMMAND=a\0",
        );
        assert!(!carries("0::/x\n"), "another word");
        write("environ", "PATH=/bin\0AITVARAS_COMMAND=a\0");
        assert!(carries("0::/x\n"));
        assert!(!carries("0::/y\n"), "another group");
        assert!(!carries(""), "our own group isn't known");
    }
}
