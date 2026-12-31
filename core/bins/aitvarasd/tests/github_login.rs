//! `aitvarasd login gh` on a Mac: the GitHub CLI, or an extension of it, acts
//! under none of the privacy grants of what started `aitvarasd` (D31).
#![cfg(target_os = "macos")]

use std::os::unix::fs::PermissionsExt;

use aitvaras_sandbox::spawn::{WAITING_SCRIPT, waiting_shares_our_grants};

#[test]
fn the_github_login_answers_for_itself() {
    let dir = tempfile::tempdir().expect("folder");
    let gh = dir.path().join("gh");
    std::fs::write(&gh, format!("#!/bin/sh\n{WAITING_SCRIPT}")).expect("stand-in");
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("executable");
    let look = std::thread::spawn(move || waiting_shares_our_grants(&gh));
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_aitvarasd"))
        .args(["login", "gh"])
        .env("PATH", dir.path())
        .env("HOME", dir.path())
        .status()
        .expect("aitvarasd runs");
    assert!(status.success());
    assert!(!look.join().expect("the stand-in ran"));
}
