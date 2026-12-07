//! Linux: Landlock for files and TCP, seccomp for the rest of the network.
//!
//! The `aitvaras-sandbox` helper applies [`apply`] to itself and then runs
//! the agent's program, which inherits the restrictions with everything it
//! starts. Nothing can lift them: Landlock and seccomp only ever add
//! restrictions, and `no_new_privs` keeps setuid programs from gaining
//! rights.
//!
//! - **Files:** Landlock (ABI 4 or later, else the launch is refused).
//!   Landlock only allows, so "read everywhere except" becomes rules for
//!   every sibling along the way to a denied path. Listing a folder on that
//!   way stays allowed (names only); reading or running anything inside a
//!   denied path doesn't. A writable folder with a denied path inside gets
//!   the same treatment: the folders on the way to it can be read but not
//!   written directly (a new file right in the home folder when the
//!   project is the home folder), everything beside them can.
//! - **TCP:** Landlock allows connecting only to the proxy's port and
//!   binding nothing. It filters by port, not address, so a server
//!   elsewhere listening on that same port is reachable too (D31 notes the
//!   gap).
//! - **Unix sockets:** Landlock ABI 9 (`ResolveUnix`) allows connecting
//!   only to the policy's sockets. On older kernels seccomp refuses Unix
//!   sockets altogether (unnamed pairs still work), so tools that need
//!   the MCP gateway's socket don't work there (D31 notes it).
//! - **Everything else on the network:** seccomp refuses sockets other than
//!   Unix and TCP ones (UDP, raw, netlink, MPTCP, SCTP, …), so no DNS or
//!   other datagram leaves, and `io_uring`, which could open sockets past
//!   the filter.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use landlock::{
    ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, NetPort, PathBeneath, PathFd,
    Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope,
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

    let args: Vec<String> = std::env::args().skip(1).collect();
    let (policy, command) = match args.as_slice() {
        [flag, json, dashes, program, rest @ ..] if flag == "--policy" && dashes == "--" => {
            (json, (program, rest))
        }
        _ => return helper_fail("usage: aitvaras-sandbox --policy <json> -- <program> [args...]"),
    };
    let policy: Policy = match serde_json::from_str(policy) {
        Ok(policy) => policy,
        Err(error) => return helper_fail(&format!("bad policy: {error}")),
    };
    if let Err(error) = apply(&policy) {
        return helper_fail(&error.to_string());
    }
    let (program, rest) = command;
    let error = std::process::Command::new(program).args(rest).exec();
    helper_fail(&format!("can't run {program}: {error}"))
}

#[allow(clippy::print_stderr)]
fn helper_fail(message: &str) -> std::process::ExitCode {
    eprintln!("aitvaras-sandbox: {message}");
    std::process::ExitCode::from(126)
}

/// Restricts this process (and everything it starts) to `policy`. Refuses
/// rather than running with less than the policy says.
pub fn apply(policy: &Policy) -> Result<(), SandboxError> {
    policy.validate()?;
    let unix = resolves_unix();
    landlock(policy, unix)?;
    seccomp(unix)?;
    Ok(())
}

/// Whether this kernel's Landlock can restrict connecting to Unix sockets
/// by path (ABI 9). Without it the sandbox allows no Unix socket at all
/// (except unnamed pairs): one on the D-Bus session bus would be a way out.
pub fn resolves_unix() -> bool {
    Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::ResolveUnix)
        .and_then(|ruleset| ruleset.create())
        .is_ok()
}

fn landlock(policy: &Policy, unix: bool) -> Result<(), SandboxError> {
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
    if unix {
        ruleset = ruleset
            .handle_access(AccessFs::ResolveUnix)
            .map_err(|e| fail(&e))?;
    }
    let ruleset = ruleset
        // Signals and abstract sockets outside the sandbox: ABI 6, where
        // the kernel has it.
        .set_compatibility(CompatLevel::BestEffort)
        .scope(Scope::from_all(ABI::V6))
        .map_err(|e| fail(&e))?
        .set_compatibility(CompatLevel::HardRequirement);
    let mut created = ruleset.create().map_err(|e| fail(&e))?;

    // Every rule as (path, access). Rules only ever add access, and each
    // covers everything below its path.
    let mut rules: Vec<(PathBuf, landlock::BitFlags<AccessFs>)> = Vec::new();
    let (readable, listable) = read_rules(Path::new("/"), &policy.deny_read);
    for path in readable {
        let access = if path.is_dir() { read } else { read & file };
        rules.push((path, access));
    }
    for path in listable {
        rules.push((path, AccessFs::ReadDir.into()));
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
            let access = if path.is_dir() { all } else { all & file };
            rules.push((path, access));
        }
        for path in listable {
            rules.push((path, read));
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
    if unix {
        for socket in &policy.sockets {
            rules.push((socket.clone(), AccessFs::ResolveUnix.into()));
        }
    }
    for (path, access) in rules {
        let Ok(fd) = PathFd::new(&path) else { continue };
        created = created
            .add_rule(PathBeneath::new(fd, access))
            .map_err(|e| fail(&e))?;
    }
    if let Network::Proxy { port } = policy.network {
        created = created
            .add_rule(NetPort::new(port, AccessNet::ConnectTcp))
            .map_err(|e| fail(&e))?;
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

/// The read rules for "everything under `root` except `deny`": paths that
/// get read access with everything below them, and the folders on the way
/// to a denied path, which may only be listed.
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
    if !deny.iter().any(|d| d.starts_with(dir)) {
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

fn seccomp(unix: bool) -> Result<(), SandboxError> {
    let fail =
        |error: &dyn std::fmt::Display| SandboxError::Unavailable(format!("seccomp: {error}"));
    let arch = TargetArch::try_from(std::env::consts::ARCH).map_err(|e| fail(&e))?;
    let cond = |arg: u8, op: SeccompCmpOp, value: u64| {
        SeccompCondition::new(arg, SeccompCmpArgLen::Dword, op, value)
    };
    let mut socket_rules = vec![
        // Any family but Unix and IP.
        SeccompRule::new(vec![
            cond(0, SeccompCmpOp::Ne, libc::AF_UNIX as u64).map_err(|e| fail(&e))?,
            cond(0, SeccompCmpOp::Ne, libc::AF_INET as u64).map_err(|e| fail(&e))?,
            cond(0, SeccompCmpOp::Ne, libc::AF_INET6 as u64).map_err(|e| fail(&e))?,
        ])
        .map_err(|e| fail(&e))?,
    ];
    // Without Landlock's Unix-socket rules, no Unix socket: one on the
    // D-Bus session bus would be a way out. Unnamed pairs
    // (`socketpair`) are a different call and stay allowed.
    if !unix {
        socket_rules.push(
            SeccompRule::new(vec![
                cond(0, SeccompCmpOp::Eq, libc::AF_UNIX as u64).map_err(|e| fail(&e))?,
            ])
            .map_err(|e| fail(&e))?,
        );
    }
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
    for always in [
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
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
        std::os::unix::fs::symlink(root.join("home/.ssh"), root.join("home/link")).unwrap();
        let deny = vec![root.join("home/.ssh"), root.join("home/.config/gcloud")];
        let (mut readable, mut listable) = read_rules(&root, &deny);
        readable.sort();
        listable.sort();
        assert_eq!(
            readable,
            vec![
                root.join("etc"),
                root.join("home/.config/other"),
                root.join("home/notes.txt"),
                root.join("home/project"),
            ]
        );
        assert_eq!(
            listable,
            vec![root.clone(), root.join("home"), root.join("home/.config")]
        );
    }
}
