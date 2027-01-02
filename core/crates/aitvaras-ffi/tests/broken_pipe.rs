//! An app's `main` isn't Rust's, so nothing makes the process ignore
//! SIGPIPE before the core opens: a write to a program that has exited
//! then ends the whole app, without a crash report (#542).
#![allow(clippy::unwrap_used)]

use std::io::ErrorKind;
use std::process::Command;
use std::sync::Arc;

use aitvaras_ffi::{AitvarasCore, CoreOptions, NotificationRequest, NotificationSink};
use aitvaras_sandbox::spawn;
use tokio::io::AsyncWriteExt;

const APP_ENV: &str = "AITVARAS_BROKEN_PIPE_APP";

struct Silent;
impl NotificationSink for Silent {
    fn take_down(&self, _: String) {}
    fn post(&self, _: NotificationRequest) {}
}

/// The app: runs in a process of its own, because a missing guard ends it.
#[test]
fn app_process() {
    let Some(dir) = std::env::var_os(APP_ENV) else {
        return;
    };
    spawn::default_broken_pipes();
    let _core = AitvarasCore::open(
        CoreOptions {
            db_path: std::path::Path::new(&dir)
                .join("core.sqlite")
                .display()
                .to_string(),
            frame_ms: Some(1),
            agents_enabled: false,
            speech_engine: None,
        },
        Arc::new(Silent),
    )
    .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        // Started the way agent CLIs are, and gone before the write.
        let mut child = spawn::spawn(&spawn::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "exit 0".into()],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            own: Default::default(),
        })
        .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        child.wait().await.unwrap();
        let error = stdin.write_all(b"{}\n").await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BrokenPipe);
    });
}

#[test]
fn a_write_to_an_exited_program_is_an_error_in_an_app() {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "app_process", "--nocapture"])
        .env(APP_ENV, dir.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}
