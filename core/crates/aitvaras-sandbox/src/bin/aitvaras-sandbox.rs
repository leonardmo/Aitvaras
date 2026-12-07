//! `aitvaras-sandbox --policy <json> -- <program> [args…]`
//!
//! Linux: restricts itself to the policy (Landlock and seccomp), then runs
//! the program inside it (`aitvaras_sandbox::linux::helper_main`). On macOS
//! the system's `sandbox-exec` does this job.
//!
//! `aitvaras-sandbox --version` prints the release it belongs to, which
//! the server's self-update checks before installing it.

#[allow(clippy::print_stdout)]
fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--version") && args.next().is_none() {
        println!("{}", aitvaras_sandbox::VERSION);
        return std::process::ExitCode::SUCCESS;
    }
    run()
}

#[cfg(target_os = "linux")]
fn run() -> std::process::ExitCode {
    aitvaras_sandbox::linux::helper_main()
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::print_stderr)]
fn run() -> std::process::ExitCode {
    eprintln!("aitvaras-sandbox: only needed on Linux; macOS uses sandbox-exec");
    std::process::ExitCode::from(126)
}
