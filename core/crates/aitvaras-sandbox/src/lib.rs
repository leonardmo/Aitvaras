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

#[cfg(feature = "testing")]
pub mod escape;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod placeholder;
mod policy;
#[cfg(feature = "testing")]
pub mod probe;
pub mod proxy;
#[cfg(target_os = "macos")]
pub mod seatbelt;
pub mod spawn;

use std::path::{Path, PathBuf};

pub use policy::{Missing, Network, Placeholder, Policy};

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
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    [dir.join(HELPER), dir.join("..").join(HELPER)]
        .into_iter()
        .find(|path| path.is_file())
        .and_then(|path| path.canonicalize().ok())
        .ok_or_else(|| {
            SandboxError::Unavailable(format!(
                "{HELPER} isn't installed next to {}",
                exe.display()
            ))
        })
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
