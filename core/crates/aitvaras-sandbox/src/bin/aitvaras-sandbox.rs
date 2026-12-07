//! `aitvaras-sandbox --policy <json> -- <program> [args…]`
//!
//! Linux: restricts itself to the policy (Landlock and seccomp), then runs
//! the program inside it (`aitvaras_sandbox::linux::helper_main`). On macOS
//! the system's `sandbox-exec` does this job.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    aitvaras_sandbox::linux::helper_main()
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::print_stderr)]
fn main() -> std::process::ExitCode {
    eprintln!("aitvaras-sandbox: only needed on Linux; macOS uses sandbox-exec");
    std::process::ExitCode::from(126)
}
