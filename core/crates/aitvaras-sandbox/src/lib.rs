//! Aitvaras's own OS sandbox (D31, #150).
//!
//! Every agent process Aitvaras starts (Claude Code, Codex, later opencode,
//! the built-in agent's commands, any other CLI) runs inside it, the same
//! way for every provider. A [`Policy`] says what the process and
//! everything it starts may touch:
//!
//! - **Files:** write only in the listed folders and files; read
//!   everywhere except the denied paths.
//! - **Network:** only the launch's [`proxy::Proxy`], which tunnels to the
//!   hosts on its list (the provider plus what the mode allows).
//! - **Nothing outside:** no Apple Events, no LaunchServices, no launchd
//!   jobs, no signals to processes outside it, no nested sandbox to swap
//!   in, and on macOS none of Aitvaras's privacy grants ([`spawn`]).
//!
//! [`wrap`] turns a program and its arguments into ones that run it inside
//! the sandbox: `sandbox-exec` with a Seatbelt profile on macOS, the
//! `aitvaras-sandbox` helper (Landlock and seccomp) on Linux.

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[cfg_attr(target_os = "linux", path = "carried_linux.rs")]
mod carried;
pub mod disclaim;
#[cfg(feature = "testing")]
pub mod escape;
#[cfg(target_os = "linux")]
mod keep;
#[cfg(target_os = "linux")]
pub mod linux;
// Only the server's setup check uses it; Android's libc lacks part of it.
#[cfg(all(unix, not(target_os = "android")))]
pub mod locked;
pub mod placeholder;
mod policy;
pub mod ports;
#[cfg(feature = "testing")]
pub mod probe;
pub mod proxy;
pub mod public;
mod real;
#[cfg(target_os = "macos")]
pub mod seatbelt;
pub mod spawn;
pub mod terminal;

use std::path::{Path, PathBuf};

/// The release this build belongs to: the release workflow sets
/// `AITVARASD_VERSION` for the whole build, so the helper reports the same
/// version as the server it ships with. Without it, the same `+dev` version
/// as the server's (`aitvarasd::VERSION`).
pub const VERSION: &str = match option_env!("AITVARASD_VERSION") {
    Some(v) => v,
    None => concat!(env!("CARGO_PKG_VERSION"), "+dev"),
};

pub use real::{real_or_later, real_path};

pub use policy::{
    LocalPort, Missing, Network, Placeholder, Policy, container_mode, container_mode_in,
};

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("the sandbox policy can't be applied: {0}")]
    Policy(String),
    #[error("the sandbox isn't available on this device: {0}")]
    Unavailable(String),
    #[error("the sandbox's proxy didn't start: {0}")]
    Proxy(#[from] std::io::Error),
}

/// The Linux helper's name; it is installed next to the Aitvaras binary.
pub const HELPER: &str = "aitvaras-sandbox";

/// The program and arguments that run `program args…` inside the sandbox.
pub fn wrap(
    policy: &Policy,
    program: &Path,
    args: &[String],
) -> Result<(PathBuf, Vec<String>), SandboxError> {
    if (!policy.ports.is_empty() || policy.mark.is_some()) && !ports::SUPPORTED {
        return Err(SandboxError::Policy(
            "this system can't open single ports for a command".into(),
        ));
    }
    platform_wrap(policy, program, args)
}

#[cfg(target_os = "macos")]
fn platform_wrap(
    policy: &Policy,
    program: &Path,
    args: &[String],
) -> Result<(PathBuf, Vec<String>), SandboxError> {
    seatbelt::wrap(policy, program, args)
}

#[cfg(target_os = "linux")]
fn platform_wrap(
    policy: &Policy,
    program: &Path,
    args: &[String],
) -> Result<(PathBuf, Vec<String>), SandboxError> {
    policy.validate()?;
    let helper = helper()?;
    let json = serde_json::to_string(policy).map_err(|e| SandboxError::Policy(e.to_string()))?;
    let mut wrapped = vec!["--policy".to_owned(), json, "--".to_owned()];
    wrapped.push(program.to_string_lossy().into_owned());
    wrapped.extend(args.iter().cloned());
    Ok((helper, wrapped))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn platform_wrap(
    _policy: &Policy,
    _program: &Path,
    _args: &[String],
) -> Result<(PathBuf, Vec<String>), SandboxError> {
    Err(SandboxError::Unavailable(
        "no sandbox for this operating system yet".into(),
    ))
}

/// The Linux helper: the one a test set ([`set_test_helper`]), else next
/// to the running binary, or one folder up (where Cargo puts binaries
/// when tests run from `deps/`).
#[cfg(target_os = "linux")]
pub fn helper() -> Result<PathBuf, SandboxError> {
    #[cfg(feature = "testing")]
    if let Some(path) = TEST_HELPER.get() {
        return Ok(path.clone());
    }
    let exe = std::env::current_exe()
        .map_err(|e| SandboxError::Unavailable(format!("can't find Aitvaras's own binary: {e}")))?;
    #[cfg(feature = "testing")]
    if let Some(path) = crates_test_helper(&exe) {
        return Ok(path);
    }
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    // Next to the binary. Development builds also look one folder up,
    // where Cargo puts it for test executables in `deps`; a release looks
    // only where it installs the helper, so a stray copy one folder up is
    // never picked instead.
    let candidates: &[PathBuf] = if cfg!(debug_assertions) {
        &[dir.join(HELPER), dir.join("..").join(HELPER)]
    } else {
        &[dir.join(HELPER)]
    };
    candidates
        .iter()
        .find(|path| path.is_file())
        .and_then(|path| path.canonicalize().ok())
        .ok_or_else(|| {
            SandboxError::Unavailable(format!(
                "{HELPER} isn't installed next to {}",
                exe.display()
            ))
        })
}

/// The helper of the crate whose own tests `exe` is (`aitvaras_chat-<hash>`):
/// those can't name it, but Cargo built it (`aitvaras-chat-sandbox-helper`)
/// somewhere above.
#[cfg(all(feature = "testing", target_os = "linux"))]
fn crates_test_helper(exe: &Path) -> Option<PathBuf> {
    let (name, _) = exe.file_name()?.to_str()?.rsplit_once('-')?;
    let helper = format!("{}-sandbox-helper", name.replace('_', "-"));
    let mut above = exe.ancestors().map(|dir| dir.join(&helper));
    above.find(|path| path.is_file())
}

#[cfg(feature = "testing")]
static TEST_HELPER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Tests: the Linux helper to use (a test binary's `CARGO_BIN_EXE_…`),
/// because Cargo doesn't put test executables next to it. The first call
/// wins. Test builds only (feature `testing`); a no-op elsewhere.
#[cfg(feature = "testing")]
pub fn set_test_helper(path: &Path) {
    let _ = TEST_HELPER.set(path.to_path_buf());
}

/// Checks that this machine can run agents in the sandbox, for setup
/// checks (`aitvarasd probe`): starts a shell in it the way an agent
/// starts, in a writable folder, and expects that folder to stay writable
/// while a file beside it can't be written. Outside container mode also
/// a protected file and a missing protected path inside the folder must
/// stay unwritable. The error says what's wrong, such as a missing helper
/// or the AppArmor profile on Ubuntu.
pub fn self_test() -> Result<(), String> {
    self_test_as(container_mode())
}

/// [`self_test`] with container mode given (tests).
pub fn self_test_as(container: bool) -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
    let base = dir
        .path()
        .canonicalize()
        .map_err(|e| format!("no temporary folder: {e}"))?;
    let root = base.join("work");
    std::fs::create_dir(&root).map_err(|e| e.to_string())?;
    std::fs::write(root.join("protected"), "").map_err(|e| e.to_string())?;
    let mut policy = Policy::new();
    policy.container = container;
    policy.write_dir(&root);
    policy.protect(&root.join("protected"), Missing::File(""));
    policy.protect(&root.join("missing"), Missing::File(""));
    let _placeholders = if cfg!(target_os = "linux") {
        Some(placeholder::Placeholders::create(&mut policy).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let protected = if container {
        ""
    } else {
        "echo x > protected 2>/dev/null && exit 2; \
         echo x > missing 2>/dev/null && exit 3; "
    };
    let script = format!(
        "{protected}echo x > ../outside 2>/dev/null && exit 5; \
         echo x > writable || exit 4; exit 0"
    );
    let (program, args) =
        wrap(&policy, Path::new("/bin/sh"), &["-c".into(), script]).map_err(|e| e.to_string())?;
    let out = std::process::Command::new(program)
        .args(args)
        .current_dir(&root)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("can't start the sandbox: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(2 | 3) => Err("the sandbox let a protected file be written".to_owned()),
        Some(5) => Err("the sandbox let a file outside its folder be written".to_owned()),
        Some(4) => Err("the sandbox refused its own writable folder".to_owned()),
        _ => {
            let err = String::from_utf8_lossy(&out.stderr);
            let err = err.trim();
            Err(if err.is_empty() {
                format!("the sandbox failed ({})", out.status)
            } else {
                err.strip_prefix("aitvaras-sandbox: ")
                    .unwrap_or(err)
                    .to_owned()
            })
        }
    }
}
