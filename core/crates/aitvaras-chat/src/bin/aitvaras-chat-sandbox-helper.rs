//! Test-only: the Linux sandbox helper (`aitvaras_sandbox::linux`), for
//! the tests that write a fetch into a repository. Never shipped.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    aitvaras_sandbox::linux::helper_main()
}

#[cfg(not(target_os = "linux"))]
fn main() {}
