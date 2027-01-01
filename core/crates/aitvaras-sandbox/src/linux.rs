//! Linux: Landlock for files and TCP, seccomp for the rest of the network.
//!
//! The `aitvaras-sandbox` helper applies the policy to itself and then runs
//! the agent's program, which inherits the restrictions with everything it
//! starts. Nothing can lift them: Landlock and seccomp only ever add
//! restrictions, and `no_new_privs` keeps setuid programs from gaining
//! rights.
//!
//! - **Protected paths** (git hooks and config, a CLI's settings): Landlock
//!   can only grant, never take a path back below a writable folder, so the
//!   helper first enters its own user, mount and PID namespace and mounts
//!   each protected path over itself read-only. A symlink is mounted over
//!   itself as it is (it still leads where it did) and its target is
//!   protected too. The folders on the way to one are mounted over
//!   themselves, which keeps them from being moved or deleted (a mount
//!   point can't be). A protected path that doesn't exist yet has a
//!   placeholder the launcher created for this launch
//!   ([`crate::placeholder`]), so it is covered the same way. Where user
//!   namespaces are restricted (Ubuntu's AppArmor without
//!   `deploy/apparmor/aitvaras-sandbox`) the launch is refused. Landlock
//!   and seccomp then forbid any further mount, so nothing below can undo
//!   it.
//! - **Denied paths** are mounted read-only the same way, because Landlock
//!   doesn't cover changes to a file's permissions.
//! - **Container mode** (`Policy::container`, the server image): the
//!   namespaces are skipped, because Docker's default confinement refuses
//!   them; everything else below applies unchanged. What a launch leaves
//!   behind ends there through [`crate::keep`].
//! - **Nothing outlives the launch:** in the PID namespace the helper
//!   stays as its init, runs the program as its child and ends with it.
//!   The kernel then ends everything else in it, a job that left the
//!   process group (`setsid`, `set -m`) included, so nothing can create a
//!   protected path once the placeholders are gone.
//! - **Other programs stay private:** the init mounts a `/proc` of its own,
//!   which shows only what runs in the namespace. Container mode has none, so
//!   there the arguments of every program in the container can be read; its
//!   environment, folder and files can't (Landlock).
//! - **Files:** Landlock (ABI 4 or later, else the launch is refused).
//!   Landlock only allows, so "read everywhere except" becomes rules for
//!   every sibling along the way to a denied path. Listing a folder on that
//!   way stays allowed (names only); reading or running anything inside a
//!   denied path doesn't. A writable folder with a denied path inside gets
//!   the same treatment: the folders on the way to it can be listed but not
//!   written directly (a new file right in the home folder when the
//!   project is the home folder), everything beside them can. A file where
//!   such a folder would be is like the files beside it.
//! - **TCP:** Landlock allows connecting only to the proxy's port and
//!   binding nothing; a server ([`Network::Serve`]) may bind its one port
//!   and connect nowhere. It filters by port, not address, so a server
//!   elsewhere listening on that same port is reachable too (D31 notes the
//!   gap).
//! - **Unix sockets:** seccomp refuses them (unnamed pairs still work): one
//!   on the D-Bus session bus would be a way out. The MCP gateway is
//!   reached through the proxy instead, so this works on every kernel.
//! - **Other processes' limits:** seccomp refuses to change them, which
//!   Landlock doesn't cover; without files to open, neither Aitvaras nor
//!   [`crate::keep`] could work.
//! - **Everything else on the network:** seccomp refuses sockets other than
//!   Unix and TCP ones (UDP, raw, netlink, MPTCP, SCTP, …), so no DNS or
//!   other datagram leaves, and `io_uring`, which could open sockets past
//!   the filter.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use landlock::{
    ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, NetPort, PathBeneath, Ruleset,
    RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope,
};
use seccompiler::{
    SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter, SeccompRule,
    TargetArch,
};

use crate::SandboxError;
use crate::policy::{Network, Policy};

/// The oldest Landlock ABI that can restrict TCP (kernel 6.7).
const MIN_ABI: ABI = ABI::V4;

/// Devices every program expects to write.
const DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/tty", "/dev/full"];

/// The helper's `main`: `<helper> --policy <json> -- <program> [args…]`.
/// Restricts itself to the policy, then replaces itself with the program,
/// which inherits the restrictions. If the sandbox can't be applied in
/// full it exits with status 126 and a message, and the program never
/// runs.
pub fn helper_main() -> std::process::ExitCode {
    use std::os::unix::process::CommandExt;

    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let [flag, fd, ending, dashes, program, rest @ ..] = args.as_slice()
        && flag == "--keep"
        && dashes == "--"
        && let Some(fd) = fd.to_str().and_then(|fd| fd.parse().ok())
        && let Some(ending) = ending.to_str().and_then(|ms| ms.parse().ok())
    {
        let ending = std::time::Duration::from_millis(ending);
        return crate::keep::keep(fd, ending, program, rest)
            .unwrap_or_else(|error| helper_fail(&error));
    }
    let (policy, command) = match args.as_slice() {
        [flag, json, dashes, program, rest @ ..] if flag == "--policy" && dashes == "--" => {
            (json, (program, rest))
        }
        _ => return helper_fail("usage: aitvaras-sandbox --policy <json> -- <program> [args...]"),
    };
    let policy: Policy = match serde_json::from_slice(policy.as_encoded_bytes()) {
        Ok(policy) => policy,
        Err(error) => return helper_fail(&format!("bad policy: {error}")),
    };
    let (program, rest) = command;
    let mut command = std::process::Command::new(program);
    command.args(rest);
    let program = program.display().to_string();
    if let Err(error) = policy.validate() {
        return helper_fail(&error.to_string());
    }
    if !policy.container {
        return match protect(&policy) {
            Ok(()) => run_as_init(command, &program, &policy),
            Err(error) => helper_fail(&error.to_string()),
        };
    }
    if let Err(error) = locked(&policy).and_then(|()| restrict(&policy)) {
        return helper_fail(&error.to_string());
    }
    let error = command.exec();
    helper_fail(&format!("can't run {program}: {error}"))
}

/// The program's process, for [`forward`].
static CHILD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[allow(unsafe_code)]
extern "C" fn forward(signal: libc::c_int) {
    let pid = CHILD.load(std::sync::atomic::Ordering::Relaxed);
    if pid > 0 {
        // SAFETY: `kill` is async-signal-safe and takes plain integers.
        unsafe {
            libc::kill(pid, signal);
        }
    }
}

/// After [`protect`] entered a PID namespace: forks the namespace's init,
/// which gives it a `/proc` of its own, restricts itself to the policy, runs
/// the program as its child, reaps whatever else ends, and
/// exits with the program's status. Its exit ends every process left in
/// the namespace. This process waits for the init and exits the same way;
/// if it is killed, the init is too.
#[allow(unsafe_code)]
fn run_as_init(
    mut command: std::process::Command,
    program: &str,
    policy: &Policy,
) -> std::process::ExitCode {
    const SIGNALS: [libc::c_int; 6] = [
        libc::SIGTERM,
        libc::SIGINT,
        libc::SIGHUP,
        libc::SIGQUIT,
        libc::SIGUSR1,
        libc::SIGUSR2,
    ];
    let status_code = |status: libc::c_int| -> u8 {
        if libc::WIFEXITED(status) {
            u8::try_from(libc::WEXITSTATUS(status)).unwrap_or(1)
        } else {
            u8::try_from(128 + libc::WTERMSIG(status)).unwrap_or(1)
        }
    };
    // SAFETY: this helper is single-threaded, so `fork` is safe; the rest
    // are plain syscalls on integers and a handler that only calls `kill`.
    unsafe {
        // Open while the helper lives: the init checks it after asking to
        // die with the helper, in case the helper died first.
        let mut alive = [0; 2];
        if libc::pipe2(alive.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return helper_fail(&format!(
                "can't start the sandbox's init: {}",
                std::io::Error::last_os_error()
            ));
        }
        let init = libc::fork();
        if init < 0 {
            return helper_fail(&format!(
                "can't start the sandbox's init: {}",
                std::io::Error::last_os_error()
            ));
        }
        if init > 0 {
            libc::close(alive[0]);
            CHILD.store(init, std::sync::atomic::Ordering::Relaxed);
            for signal in SIGNALS {
                libc::signal(signal, forward as *const () as libc::sighandler_t);
            }
            let mut status = 0;
            while libc::waitpid(init, &mut status, 0) < 0 {
                if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    return helper_fail("lost the sandbox's init");
                }
            }
            return std::process::ExitCode::from(status_code(status));
        }

        // The init (PID 1 here). It dies with the helper; if the helper is
        // already gone, it stops before running anything.
        libc::close(alive[1]);
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
        let mut check = libc::pollfd {
            fd: alive[0],
            events: libc::POLLIN,
            revents: 0,
        };
        if libc::poll(&mut check, 1, 0) != 0 {
            libc::_exit(126);
        }
        libc::close(alive[0]);
        // Mounts come first: the restrictions forbid any further one.
        let ready = own_processes()
            .map_err(|error| {
                SandboxError::Unavailable(format!(
                    "can't keep other programs private (a /proc of its own: {error}); \
                     see deploy/README.md"
                ))
            })
            .and_then(|()| restrict(policy));
        if let Err(error) = ready {
            let _ = helper_fail(&error.to_string());
            libc::_exit(126);
        }
        // Signal handlers come after the spawn, so the program starts with
        // the default ones.
        let child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = helper_fail(&format!("can't run {program}: {error}"));
                libc::_exit(126);
            }
        };
        let child = i32::try_from(child.id()).unwrap_or(-1);
        CHILD.store(child, std::sync::atomic::Ordering::Relaxed);
        for signal in SIGNALS {
            libc::signal(signal, forward as *const () as libc::sighandler_t);
        }
        loop {
            let mut status = 0;
            let pid = libc::waitpid(-1, &mut status, 0);
            if pid == child {
                libc::_exit(i32::from(status_code(status)));
            }
            if pid < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
            {
                libc::_exit(1);
            }
        }
    }
}

#[allow(clippy::print_stderr)]
fn helper_fail(message: &str) -> std::process::ExitCode {
    eprintln!("aitvaras-sandbox: {message}");
    std::process::ExitCode::from(126)
}

/// Restricts this process (and everything it starts) to `policy`. Refuses
/// rather than running with less than the policy says.
fn restrict(policy: &Policy) -> Result<(), SandboxError> {
    landlock(policy)?;
    seccomp()
}

/// A container's own confinement doesn't allow the namespaces; its walls take
/// their place (`Policy::container`). What every later launch loads must stay
/// read-only all the same.
fn locked(policy: &Policy) -> Result<(), SandboxError> {
    crate::locked::check(&policy.locked).map_err(SandboxError::Unavailable)?;
    crate::locked::check_folders(&policy.write_dirs, &policy.locked)
        .map_err(SandboxError::Unavailable)
}

/// Gives the sandbox a `/proc` of its own, in its PID namespace's first
/// process: it shows only what runs in there. The system's shows the
/// arguments of all the user's programs, and Landlock has no rule against
/// reading those. Any other place that shows the system's gets it too. Where
/// the kernel refuses it (`/proc` is covered in part, as in some containers),
/// nothing runs.
fn own_processes() -> std::io::Result<()> {
    let mounts = std::fs::read("/proc/self/mountinfo")?;
    mount_processes(Path::new("/proc"))?;
    for path in process_mounts(&mounts) {
        // Gone, out of reach, or under another mount: nothing to see there.
        let shows = rustix::fs::statfs(&path).is_ok_and(|at| at.f_type == libc::PROC_SUPER_MAGIC);
        if shows && path.is_dir() {
            mount_processes(&path)?;
        }
    }
    Ok(())
}

#[allow(unsafe_code)]
fn mount_processes(at: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let at = std::ffi::CString::new(at.as_os_str().as_bytes())?;
    // SAFETY: a plain syscall; every pointer is a NUL-terminated string that
    // outlives it.
    let mounted = unsafe {
        libc::mount(
            c"proc".as_ptr(),
            at.as_ptr(),
            c"proc".as_ptr(),
            libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
            std::ptr::null(),
        )
    };
    if mounted == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Where `/proc/self/mountinfo` has a `proc` outside `/proc`.
fn process_mounts(mounts: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    // A space, tab, newline or backslash in a path is `\` and three octal
    // digits.
    let path = |field: &[u8]| {
        let (mut path, mut rest) = (Vec::new(), field);
        while let [first, after @ ..] = rest {
            let code = after
                .get(..3)
                .and_then(|code| std::str::from_utf8(code).ok());
            match code.and_then(|code| u8::from_str_radix(code, 8).ok()) {
                Some(byte) if *first == b'\\' => {
                    path.push(byte);
                    rest = &after[3..];
                }
                _ => {
                    path.push(*first);
                    rest = after;
                }
            }
        }
        PathBuf::from(OsString::from_vec(path))
    };
    (mounts.split(|byte| *byte == b'\n'))
        .filter_map(|line| {
            let fields: Vec<&[u8]> = line.split(|byte| *byte == b' ').collect();
            let dash = fields.iter().position(|field| *field == b"-")?;
            let is_proc = fields.get(dash + 1) == Some(&&b"proc"[..]);
            is_proc.then(|| path(fields.get(4).copied().unwrap_or_default()))
        })
        .filter(|path| !path.starts_with("/proc"))
        .collect()
}

/// Enters a private user, mount and PID namespace, and makes the policy's
/// existing protected paths read-only there and pins the folders on their way
/// and nested writable folders. The program must then run below
/// [`run_as_init`], not replace this process.
#[allow(unsafe_code)]
fn protect(policy: &Policy) -> Result<(), SandboxError> {
    // Landlock keeps a writable folder in place unless the one around it is
    // writable too.
    let mut pins: Vec<PathBuf> = policy
        .folders_to_keep()
        .into_iter()
        .filter(|dir| policy.writable_root(dir).is_some_and(|root| root != dir))
        .collect();
    let mut leaves: Vec<PathBuf> = Vec::new();
    let mut links: Vec<PathBuf> = Vec::new();
    // Of what is on the way to a denied path, only the links: nothing new
    // can be created around it.
    let ways = policy.ways_to_keep().filter(|path| path.is_symlink());
    for path in policy.protect.iter().chain(ways) {
        // Missing ones have a placeholder in their first missing part,
        // which is protected too.
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            continue;
        };
        for dir in policy.ancestors_to_pin(path) {
            if dir.is_dir() && !pins.contains(&dir) && !in_read_only(policy, &dir) {
                pins.push(dir);
            }
        }
        if meta.file_type().is_symlink() {
            if !links.contains(path) {
                links.push(path.clone());
            }
        } else {
            leaves.push(path.clone());
        }
    }
    let closed = closed_parts(policy);
    let restricted = |what: &str, error: std::io::Error| {
        SandboxError::Unavailable(format!(
            "can't keep git hooks and settings read-only and other programs \
             private ({what}: {error}); \
             if this system restricts user namespaces (Ubuntu), install \
             the helper's AppArmor profile (the server's .deb does; see \
             deploy/README.md for the others)"
        ))
    };
    // SAFETY: plain syscalls on this single-threaded helper before it runs
    // anything else; every pointer is a NUL-terminated string that outlives
    // the call.
    unsafe {
        let uid = libc::getuid();
        let gid = libc::getgid();
        if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWPID) != 0 {
            return Err(restricted("unshare", std::io::Error::last_os_error()));
        }
        for (file, text) in [
            ("/proc/self/setgroups", "deny".to_owned()),
            ("/proc/self/uid_map", format!("{uid} {uid} 1")),
            ("/proc/self/gid_map", format!("{gid} {gid} 1")),
        ] {
            std::fs::write(file, text).map_err(|e| restricted(file, e))?;
        }
        let root = c"/";
        if libc::mount(
            std::ptr::null(),
            root.as_ptr(),
            std::ptr::null(),
            libc::MS_REC | libc::MS_PRIVATE,
            std::ptr::null(),
        ) != 0
        {
            return Err(restricted(
                "private mounts",
                std::io::Error::last_os_error(),
            ));
        }
        // Outer folders first, so a later mount below one isn't hidden.
        pins.sort_by_key(|dir| dir.components().count());
        for dir in &pins {
            mount_over_itself(dir, None).map_err(|error| restricted("folder mount", error))?;
        }
        // A folder inside may have a mount of its own that stays writable.
        for path in &leaves {
            mount_over_itself(path, Some(Below::AsItIs))
                .map_err(|error| restricted("read-only mount", error))?;
        }
        // A symlink has nothing to write; mounted over itself it can no
        // longer be removed or replaced.
        for link in &links {
            mount_over_itself(link, None).map_err(|error| restricted("symlink mount", error))?;
        }
        // Last, so each takes the mounts below it along.
        for path in &closed {
            close(path).map_err(|error| {
                SandboxError::Unavailable(format!("can't close {}: {error}", path.display()))
            })?;
        }
        // A working folder that now lies below a mount is still the one
        // under it, and so would every relative path be.
        if let Ok(cwd) = std::env::current_dir() {
            std::env::set_current_dir(cwd)
                .map_err(|error| restricted("the working folder", error))?;
        }
    }
    Ok(())
}

/// What a read-only mount does to the mounts below it.
#[derive(Clone, Copy, PartialEq)]
enum Below {
    ReadOnly,
    AsItIs,
}

/// The kernel's `struct mount_attr`.
#[repr(C)]
struct MountAttr {
    set: u64,
    clear: u64,
    propagation: u64,
    userns_fd: u64,
}

/// Mounts `path` over itself, a symlink as itself: the copy gets its
/// options before it is in place, so there is no moment without them, and
/// whatever was swapped in at the path isn't followed.
#[allow(unsafe_code)]
fn mount_over_itself(path: &Path, read_only: Option<Below>) -> std::io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    const MOUNT_ATTR_RDONLY: u64 = 1;
    let last = std::io::Error::last_os_error;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: plain syscalls; every pointer is a NUL-terminated string or
    // a struct that outlives its call, and the descriptor is owned here.
    unsafe {
        let tree = libc::syscall(
            libc::SYS_open_tree,
            libc::AT_FDCWD,
            c.as_ptr(),
            libc::OPEN_TREE_CLONE
                | libc::OPEN_TREE_CLOEXEC
                | (libc::AT_SYMLINK_NOFOLLOW | libc::AT_RECURSIVE) as libc::c_uint,
        );
        let tree = match libc::c_int::try_from(tree) {
            Ok(tree) if tree >= 0 => OwnedFd::from_raw_fd(tree),
            _ => return Err(last()),
        };
        if let Some(below) = read_only {
            let attr = MountAttr {
                set: MOUNT_ATTR_RDONLY,
                clear: 0,
                propagation: 0,
                userns_fd: 0,
            };
            let recursive = if below == Below::ReadOnly {
                libc::AT_RECURSIVE
            } else {
                0
            };
            if libc::syscall(
                libc::SYS_mount_setattr,
                tree.as_raw_fd(),
                c"".as_ptr(),
                (libc::AT_EMPTY_PATH | recursive) as libc::c_uint,
                &attr,
                std::mem::size_of::<MountAttr>(),
            ) != 0
            {
                return Err(last());
            }
        }
        if libc::syscall(
            libc::SYS_move_mount,
            tree.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_FDCWD,
            c.as_ptr(),
            libc::MOVE_MOUNT_F_EMPTY_PATH,
        ) != 0
        {
            return Err(last());
        }
    }
    Ok(())
}

/// Mounts a denied path read-only with everything below it. The user's own
/// programs may replace or delete it at that moment: then it's tried again,
/// and one that is gone needs no mount.
fn close(path: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        let error = match mount_over_itself(path, Some(Below::ReadOnly)) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        match std::fs::symlink_metadata(path) {
            // Gone, or in a folder this user can't open: its permissions
            // can't be changed from here either.
            Err(_) => return Ok(()),
            Ok(_) if tries == 20 => return Err(error),
            // Longer each time, 21 ms at most in all.
            Ok(_) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_micros(100) * tries);
            }
        }
    }
}

/// The denied paths to mount read-only: Landlock has no rule for changing a
/// file's permissions, which would open it to the machine's other users. A
/// denied folder with writable ones inside is taken apart around them: with
/// a mount of their own, nothing could be hard-linked between them and
/// another folder (a package cache and the project).
fn closed_parts(policy: &Policy) -> Vec<PathBuf> {
    fn add(path: &Path, writable: &[&PathBuf], parts: &mut Vec<PathBuf>) {
        if writable.iter().any(|own| own.as_path() == path) {
            return;
        }
        if !writable.iter().any(|own| own.starts_with(path)) {
            if !parts.iter().any(|part| part == path) {
                parts.push(path.to_path_buf());
            }
            return;
        }
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            // A link's own permissions mean nothing.
            if entry.file_type().is_ok_and(|kind| !kind.is_symlink()) {
                add(&entry.path(), writable, parts);
            }
        }
    }
    let mut parts = Vec::new();
    for denied in &policy.deny_read {
        if std::fs::symlink_metadata(denied).is_ok_and(|meta| !meta.is_symlink()) {
            let writable: Vec<&PathBuf> = policy.carved_out(denied).collect();
            add(denied, &writable, &mut parts);
        }
    }
    parts
}

/// Whether `dir` lies inside a protected folder, with no writable one in
/// between. It can't be moved there, and a mount of its own would stay
/// writable when the folder around it is mounted read-only.
fn in_read_only(policy: &Policy, dir: &Path) -> bool {
    policy.protect.iter().any(|protected| {
        dir != protected
            && dir.starts_with(protected)
            && !protected.is_symlink()
            && !policy
                .write_dirs
                .iter()
                .any(|own| own != protected && own.starts_with(protected) && dir.starts_with(own))
    })
}

/// The scopes to ask for on a kernel with Landlock ABI `abi`: only what
/// it has, so the ruleset can report itself fully enforced.
fn scopes_for(abi: i64) -> Option<landlock::BitFlags<Scope>> {
    (abi >= 6).then(|| Scope::from_all(ABI::V6))
}

/// The Landlock ABI version the running kernel offers, 0 without Landlock.
#[allow(unsafe_code)]
fn kernel_abi() -> i64 {
    const LANDLOCK_CREATE_RULESET_VERSION: libc::c_uint = 1;
    // SAFETY: with a null attribute pointer, size 0 and the VERSION flag,
    // the call only returns a number; it creates nothing.
    let version = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    version.max(0)
}

fn landlock(policy: &Policy) -> Result<(), SandboxError> {
    let fail =
        |error: &dyn std::fmt::Display| SandboxError::Unavailable(format!("Landlock: {error}"));
    let read = AccessFs::from_read(MIN_ABI);
    let all = AccessFs::from_all(MIN_ABI);
    let file = AccessFs::from_file(MIN_ABI);

    let mut ruleset = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(all)
        .map_err(|e| fail(&e))?
        .handle_access(AccessNet::from_all(MIN_ABI))
        .map_err(|e| fail(&e))?;
    // Signals and abstract sockets outside the sandbox: ABI 6, only where
    // the kernel has it. Asked for as "best effort" on an older kernel,
    // Landlock reports the whole ruleset as partly enforced, which the
    // check below must refuse, so every launch failed on Linux 6.7–6.11.
    if let Some(scope) = scopes_for(kernel_abi()) {
        ruleset = ruleset.scope(scope).map_err(|e| fail(&e))?;
    }
    let mut created = ruleset.create().map_err(|e| fail(&e))?;

    // Every rule as (path, access). Rules only ever add access, and each
    // covers everything below its path.
    let mut rules: Vec<(PathBuf, landlock::BitFlags<AccessFs>)> = Vec::new();
    let (readable, listable) = read_rules(Path::new("/"), &policy.deny_read);
    for path in readable {
        let access = full_access(&path, &policy.deny_read, read);
        rules.push((path, access));
    }
    for path in listable {
        rules.push((path, AccessFs::ReadDir.into()));
    }
    // Read-only folders carved out of a denied one: a rule only adds
    // access, and covers everything below it.
    for dir in &policy.read_dirs {
        rules.push((dir.clone(), read));
    }
    for dir in &policy.write_dirs {
        // A writable folder inside a denied one is carved out of it (its
        // own rule); a denied path inside a writable folder stays denied,
        // so the folder's rules go around it.
        let inside: Vec<PathBuf> = policy
            .deny_read
            .iter()
            .filter(|denied| denied.starts_with(dir))
            .cloned()
            .collect();
        let (writable, listable) = read_rules(dir, &inside);
        for path in writable {
            let access = full_access(&path, &policy.deny_read, all);
            rules.push((path, access));
        }
        // Listed only: a rule covers everything below, the denied too.
        for path in listable {
            rules.push((path, AccessFs::ReadDir.into()));
        }
    }
    let files = policy
        .write_files
        .iter()
        .filter(|path| path.exists())
        .cloned()
        .chain(DEVICES.iter().map(PathBuf::from));
    for path in files {
        rules.push((path, file));
    }
    for (path, access) in rules {
        let Some(fd) = open_in_place(&path, access.contains(AccessFs::ReadDir)) else {
            continue;
        };
        created = created
            .add_rule(PathBeneath::new(fd, access))
            .map_err(|e| fail(&e))?;
    }
    let port = match policy.network {
        Network::Off => None,
        Network::Proxy { port } => Some(NetPort::new(port, AccessNet::ConnectTcp)),
        Network::Serve { port } => Some(NetPort::new(port, AccessNet::BindTcp)),
    };
    if let Some(port) = port {
        created = created.add_rule(port).map_err(|e| fail(&e))?;
    }
    let status = created.restrict_self().map_err(|e| fail(&e))?;
    if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
        return Err(SandboxError::Unavailable(
            "Landlock isn't fully enforced on this kernel (needs Linux 6.7 or later with Landlock on)"
                .into(),
        ));
    }
    Ok(())
}

/// What a path from [`read_rules`] that isn't only listed gets of `access`.
/// One with a denied path below it was a file when that was decided:
/// whatever it is by now, it gets only a file's part.
fn full_access(
    path: &Path,
    deny: &[PathBuf],
    access: landlock::BitFlags<AccessFs>,
) -> landlock::BitFlags<AccessFs> {
    if path.is_dir() && !deny.iter().any(|d| d.starts_with(path)) {
        access
    } else {
        access & AccessFs::from_file(MIN_ABI)
    }
}

/// Opens `path` for a rule, but only if no link is on its way. The policy's
/// paths were real when it was made, so one that goes through a link now was
/// swapped since, and a rule on where it leads would open that. The same
/// goes for a folder that took a file's place, whose rule would open all
/// that is in it, and for a file in a folder's. Without its rule the path
/// stays closed.
fn open_in_place(path: &Path, folder: bool) -> Option<std::os::fd::OwnedFd> {
    use rustix::fs::{CWD, FileType, Mode, OFlags, ResolveFlags, fstat, openat2};
    let fd = openat2(
        CWD,
        path,
        OFlags::PATH | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )
    .ok()?;
    let is_folder = FileType::from_raw_mode(fstat(&fd).ok()?.st_mode).is_dir();
    (is_folder == folder).then_some(fd)
}

/// The read rules for "everything under `root` except `deny`": paths that
/// get read access with everything below them, and the folders on the way
/// to a denied path, which may only be listed. A file where such a folder
/// would be has nothing denied below it, so it is readable.
pub fn read_rules(root: &Path, deny: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut readable = Vec::new();
    let mut listable = Vec::new();
    split(root, deny, &mut readable, &mut listable);
    (readable, listable)
}

fn split(dir: &Path, deny: &[PathBuf], readable: &mut Vec<PathBuf>, listable: &mut Vec<PathBuf>) {
    if deny.iter().any(|d| dir.starts_with(d)) {
        return;
    }
    if !deny.iter().any(|d| d.starts_with(dir)) || !dir.is_dir() {
        readable.push(dir.to_path_buf());
        return;
    }
    listable.push(dir.to_path_buf());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        // A symlink needs no rule: the kernel checks where it leads. A
        // rule on it would apply to its target, which may be denied.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        split(&entry.path(), deny, readable, listable);
    }
}

/// `open_tree_attr` (Linux 6.15), which `libc` doesn't name yet: the same
/// number on every architecture.
const SYS_OPEN_TREE_ATTR: libc::c_long = 467;

fn seccomp() -> Result<(), SandboxError> {
    let fail =
        |error: &dyn std::fmt::Display| SandboxError::Unavailable(format!("seccomp: {error}"));
    let arch = TargetArch::try_from(std::env::consts::ARCH).map_err(|e| fail(&e))?;
    let cond = |arg: u8, op: SeccompCmpOp, value: u64| {
        SeccompCondition::new(arg, SeccompCmpArgLen::Dword, op, value)
    };
    // Any family but IP, Unix included: one on the D-Bus session bus would
    // be a way out. Unnamed pairs (`socketpair`) are a different call and
    // stay allowed.
    let mut socket_rules = vec![
        SeccompRule::new(vec![
            cond(0, SeccompCmpOp::Ne, libc::AF_INET as u64).map_err(|e| fail(&e))?,
            cond(0, SeccompCmpOp::Ne, libc::AF_INET6 as u64).map_err(|e| fail(&e))?,
        ])
        .map_err(|e| fail(&e))?,
    ];
    // IP streams with another protocol than TCP (MPTCP, SCTP): Landlock's
    // TCP rules don't cover them, and MPTCP falls back to plain TCP with
    // any server.
    for family in [libc::AF_INET, libc::AF_INET6] {
        socket_rules.push(
            SeccompRule::new(vec![
                cond(0, SeccompCmpOp::Eq, family as u64).map_err(|e| fail(&e))?,
                cond(2, SeccompCmpOp::Ne, 0).map_err(|e| fail(&e))?,
                cond(2, SeccompCmpOp::Ne, libc::IPPROTO_TCP as u64).map_err(|e| fail(&e))?,
            ])
            .map_err(|e| fail(&e))?,
        );
    }
    // IP sockets other than TCP streams. The type carries flags
    // (`SOCK_NONBLOCK`, `SOCK_CLOEXEC`) above the low four bits.
    for family in [libc::AF_INET, libc::AF_INET6] {
        for kind in [
            libc::SOCK_DGRAM,
            libc::SOCK_RAW,
            libc::SOCK_RDM,
            libc::SOCK_SEQPACKET,
            libc::SOCK_DCCP,
        ] {
            socket_rules.push(
                SeccompRule::new(vec![
                    cond(0, SeccompCmpOp::Eq, family as u64).map_err(|e| fail(&e))?,
                    cond(1, SeccompCmpOp::MaskedEq(0xf), kind as u64).map_err(|e| fail(&e))?,
                ])
                .map_err(|e| fail(&e))?,
            );
        }
    }
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    rules.insert(libc::SYS_socket, socket_rules);
    // Another process's limits: Landlock doesn't cover them, and a program
    // could take from Aitvaras, or from what ends it (`keep.rs`), what they
    // need. Its own (0) and reading stay allowed.
    rules.insert(
        libc::SYS_prlimit64,
        vec![
            SeccompRule::new(vec![
                cond(0, SeccompCmpOp::Ne, 0).map_err(|e| fail(&e))?,
                SeccompCondition::new(2, SeccompCmpArgLen::Qword, SeccompCmpOp::Ne, 0)
                    .map_err(|e| fail(&e))?,
            ])
            .map_err(|e| fail(&e))?,
        ],
    );
    // `io_uring` could open sockets past the filter. The mount calls could
    // undo the protected paths' read-only mounts from a nested user
    // namespace (Landlock refuses most of them, not all of the new API).
    for always in [
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_move_mount,
        libc::SYS_open_tree,
        libc::SYS_fsopen,
        libc::SYS_fsconfig,
        libc::SYS_fsmount,
        libc::SYS_fspick,
        libc::SYS_mount_setattr,
        SYS_OPEN_TREE_ATTR,
    ] {
        rules.insert(always, Vec::new());
    }
    let filter = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        arch,
    )
    .map_err(|e| fail(&e))?;
    let program: seccompiler::BpfProgram = filter
        .try_into()
        .map_err(|e: seccompiler::BackendError| fail(&e))?;
    seccompiler::apply_filter(&program).map_err(|e| fail(&e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_denied_folder_is_closed_around_what_is_writable_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for sub in [
            "state/caches/own",
            "state/caches/other",
            "state/chats",
            "key",
        ] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        std::fs::write(root.join("state/db"), "").unwrap();
        std::os::unix::fs::symlink(root.join("key"), root.join("state/link")).unwrap();
        let mut policy = Policy::new();
        policy
            .write_dir(&root.join("state/caches/own"))
            .deny_read(&root.join("state"))
            .deny_read(&root.join("key"))
            .deny_read(&root.join("missing"));
        let mut parts = closed_parts(&policy);
        parts.sort();
        let mut wanted =
            ["key", "state/caches/other", "state/chats", "state/db"].map(|part| root.join(part));
        wanted.sort();
        assert_eq!(parts, wanted);
    }

    #[test]
    fn every_other_proc_is_found() {
        let mounts = b"22 1 0:21 / /proc rw,nosuid - proc proc rw\n\
            30 22 0:30 / /proc/sys/fs/binfmt_misc rw - autofs systemd-1 rw\n\
            41 1 0:21 / /srv/a\\040b\\134/proc rw shared:3 master:1 - proc proc rw\n\
            42 1 0:21 /sys /srv/sys ro - proc none rw\n\
            43 1 0:40 / /srv/proc rw - tmpfs proc rw\n\
            broken\n\n";
        let wanted = ["/srv/a b\\/proc", "/srv/sys"].map(PathBuf::from);
        assert_eq!(process_mounts(mounts), wanted);
    }

    #[test]
    fn only_a_writable_folder_inside_a_protected_one_needs_its_mounts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("kept/own/below")).unwrap();
        let mut policy = Policy::new();
        policy
            .write_dir(&root)
            .write_dir(&root.join("kept"))
            .protect(&root.join("kept"), crate::Missing::Folder);
        assert!(!in_read_only(&policy, &root.join("kept")));
        assert!(in_read_only(&policy, &root.join("kept/own")));
        policy.write_dir(&root.join("kept/own"));
        assert!(!in_read_only(&policy, &root.join("kept/own/below")));
    }

    /// Linux 6.7 to 6.11 (ABI 4 and 5) have no scopes: asking for them
    /// left the ruleset "partly enforced", and every launch failed there.
    #[test]
    fn scopes_are_asked_for_only_where_the_kernel_has_them() {
        for abi in [0, 4, 5] {
            assert_eq!(scopes_for(abi), None, "ABI {abi}");
        }
        assert_eq!(scopes_for(6), Some(Scope::from_all(ABI::V6)));
        assert_eq!(scopes_for(7), Some(Scope::from_all(ABI::V6)));
    }

    /// The running kernel answers with the ABI it has; CI's has Landlock.
    #[test]
    fn the_kernel_reports_its_landlock_abi() {
        assert!(
            kernel_abi() >= i64::from(4),
            "Landlock ABI {}",
            kernel_abi()
        );
    }

    #[test]
    fn read_rules_leave_out_exactly_the_denied_tree() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for sub in [
            "home/.ssh",
            "home/project",
            "home/.config/gcloud",
            "home/.config/other",
            "etc",
        ] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        std::fs::write(root.join("home/notes.txt"), "x").unwrap();
        std::fs::write(root.join("home/.docker"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("home/.ssh"), root.join("home/link")).unwrap();
        let deny = [".ssh", ".config/gcloud", ".docker/config.json"]
            .map(|path| root.join("home").join(path));
        let (mut readable, mut listable) = read_rules(&root, &deny);
        readable.sort();
        listable.sort();
        assert_eq!(
            readable,
            vec![
                root.join("etc"),
                root.join("home/.config/other"),
                root.join("home/.docker"),
                root.join("home/notes.txt"),
                root.join("home/project"),
            ]
        );
        assert_eq!(
            listable,
            vec![root.clone(), root.join("home"), root.join("home/.config")]
        );
    }

    /// `.docker` was a file when the rules were split up, and is a folder
    /// with something denied in it by now. Every other file gets a file's
    /// too: with a folder's, its rule would be left out.
    #[test]
    fn only_a_folder_with_nothing_denied_gets_a_folders_access() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (docker, other) = (root.join(".docker"), root.join("other"));
        std::fs::create_dir(&docker).unwrap();
        std::fs::create_dir(&other).unwrap();
        let file = root.join("file");
        std::fs::write(&file, "x").unwrap();
        let deny = [docker.join("config.json")];
        for access in [AccessFs::from_read(MIN_ABI), AccessFs::from_all(MIN_ABI)] {
            assert_eq!(full_access(&other, &deny, access), access);
            for path in [&docker, &file] {
                let given = full_access(path, &deny, access);
                assert!(!given.contains(AccessFs::ReadDir), "{path:?}: {given:?}");
                assert!(given.contains(AccessFs::ReadFile), "{path:?}: {given:?}");
            }
        }
    }

    /// A rule was decided for a file or a folder: what took its place since
    /// gets none.
    #[test]
    fn a_rule_isnt_applied_to_what_took_its_paths_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (folder, file, link) = (root.join("folder"), root.join("file"), root.join("link"));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&file, "x").unwrap();
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        assert!(open_in_place(&folder, true).is_some());
        assert!(open_in_place(&file, false).is_some());
        assert!(open_in_place(&folder, false).is_none());
        assert!(open_in_place(&file, true).is_none());
        assert!(open_in_place(&link, true).is_none());
        assert!(open_in_place(&root.join("missing"), false).is_none());
    }
}
