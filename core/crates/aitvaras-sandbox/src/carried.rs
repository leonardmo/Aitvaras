//! macOS: finds what a command outside the sandbox started, wherever it went.
//!
//! In the sandbox a command's processes carry its mark
//! ([`crate::Policy::mark`]). Outside there is none, so [`crate::spawn`]
//! gives the command a random word in its environment, which everything it
//! starts inherits, in any group or session and under any parent. macOS shows
//! the environment of every program but Apple's own; those it holds the
//! command responsible for, as long as that lives.
//!
//! These processes are left alone:
//!
//! - An app the command opened (`open`): macOS starts it, but with the
//!   command's environment. It is the user's from then on, with everything it
//!   starts. It is in a coalition of its own, which no program can leave.
//! - A program that took the word out of its environment and left the group.
//!   Nothing says whose it is.
//! - One of Apple's that left the group, started by a program that isn't
//!   Apple's and that is gone. The word is there, but macOS doesn't show it.

use std::collections::{HashMap, HashSet};
use std::ffi::c_int;

use libc::pid_t;

/// The variable with the word.
pub(crate) const WORD_ENV: &str = "AITVARAS_COMMAND";

/// The processes that carry `word`, those one of them or `root` is
/// responsible for, and nothing else. Never `root` itself.
pub(crate) fn started(root: Option<pid_t>, word: &str) -> Vec<pid_t> {
    let wanted = format!("{WORD_ENV}={word}");
    let mut buffer = vec![0; argument_space()];
    let ours = our_coalition();
    // Only what descends from Aitvaras: anything else, or anything macOS says
    // nothing about, isn't provably the command's.
    let responsible: HashMap<pid_t, pid_t> = (crate::spawn::platform::all_pids().into_iter())
        .filter(|pid| *pid > 1 && ours.is_some() && coalition(*pid) == ours)
        .filter_map(|pid| Some((pid, crate::spawn::platform::responsible(pid)?)))
        .collect();
    let mut found: HashSet<pid_t> = (responsible.keys().copied())
        .filter(|pid| Some(*pid) != root && carries(*pid, &wanted, &mut buffer))
        .collect();
    let direct = |by: &pid_t, found: &HashSet<pid_t>| Some(*by) == root || found.contains(by);
    // Apple's own programs, at any depth.
    loop {
        let more: Vec<pid_t> = (responsible.iter())
            .filter(|(pid, by)| Some(**pid) != root && !found.contains(pid) && direct(by, &found))
            .map(|(pid, _)| *pid)
            .collect();
        if more.is_empty() {
            break;
        }
        found.extend(more);
    }
    found.into_iter().collect()
}

/// Whether `pid` descends from Aitvaras, and isn't an app it opened.
pub(crate) fn descends(pid: pid_t) -> bool {
    let ours = our_coalition();
    ours.is_some() && coalition(pid) == ours
}

fn our_coalition() -> Option<u64> {
    coalition(pid_t::try_from(std::process::id()).unwrap_or(0))
}

/// The coalition `pid` is in. macOS puts every app and service it starts in
/// one of its own, and what a program starts stays in that program's.
#[allow(unsafe_code)]
fn coalition(pid: pid_t) -> Option<u64> {
    /// `struct proc_pidcoalitioninfo` of `<sys/proc_info.h>`: the resource
    /// coalition, the jetsam one and three unused numbers.
    type Coalitions = [u64; 5];
    const PROC_PIDCOALITIONINFO: c_int = 20;
    let mut found: Coalitions = [0; 5];
    let size = std::mem::size_of::<Coalitions>() as c_int;
    // SAFETY: `found` is `size` bytes of plain numbers to fill.
    let filled = unsafe {
        libc::proc_pidinfo(
            pid,
            PROC_PIDCOALITIONINFO,
            0,
            found.as_mut_ptr().cast(),
            size,
        )
    };
    (filled == size && found[0] != 0).then_some(found[0])
}

#[allow(unsafe_code)]
fn argument_space() -> usize {
    let mut most: c_int = 0;
    let mut size = std::mem::size_of::<c_int>();
    // SAFETY: the name is a NUL-terminated string, `most` an int of `size`
    // bytes to fill.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.argmax".as_ptr(),
            (&raw mut most).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    match usize::try_from(most) {
        Ok(most) if result == 0 && most > 0 => most,
        _ => 1024 * 1024,
    }
}

/// Whether `wanted` is one of the variables `pid` started with. Not one of its
/// arguments: anybody can name the word there.
#[allow(unsafe_code)]
fn carries(pid: pid_t, wanted: &str, buffer: &mut [u8]) -> bool {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size = buffer.len();
    // SAFETY: `name` has the three numbers it says, and `buffer` `size` bytes
    // for the call to fill.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    result == 0 && variables(&buffer[..size.min(buffer.len())]).any(|v| v == wanted.as_bytes())
}

/// The variables in what macOS says about a process: the number of
/// arguments, the program's path, some NULs, the arguments and the variables.
fn variables(said: &[u8]) -> impl Iterator<Item = &[u8]> {
    let (count, rest) = said.split_first_chunk().unwrap_or((&[0; 4], &[]));
    let count = usize::try_from(i32::from_ne_bytes(*count)).unwrap_or(0);
    let path = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
    let rest = &rest[path..];
    let first = rest.iter().position(|b| *b != 0).unwrap_or(rest.len());
    rest[first..].split(|b| *b == 0).skip(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_argument_is_no_variable() {
        let said = [
            &2_i32.to_ne_bytes()[..],
            b"/bin/echo\0\0\0echo\0AITVARAS_COMMAND=a\0PATH=/bin\0AITVARAS_COMMAND=b\0\0",
        ]
        .concat();
        let found: Vec<&[u8]> = variables(&said).filter(|v| !v.is_empty()).collect();
        assert_eq!(found, [&b"PATH=/bin"[..], b"AITVARAS_COMMAND=b"]);
        for cut in 0..said.len() {
            let _ = variables(&said[..cut]).count();
        }
    }
}
