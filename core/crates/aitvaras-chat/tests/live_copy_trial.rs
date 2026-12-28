//! Live check of the test a new copy of a CLI passes before chats use it
//! (D37), with the recording profiles. Nothing is downloaded: the CLI
//! installed here stands in for the copy.
//!
//! `cargo test -p aitvaras-chat --test live_copy_trial -- --ignored --nocapture`

#![allow(clippy::unwrap_used)]
// The steps and their times are the point of this test.
#![allow(clippy::print_stdout)]

use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use aitvaras_agents::launch::{self, Profile};
use aitvaras_chat::copies::{CliTrial, kind_of};
use aitvaras_chat::{CliLauncher, Launcher};
use aitvaras_models::copies::{Cli, Step, Trial, Version};
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL, profile_home};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the installed Claude Code with the recording profile"]
async fn the_installed_claude_code_passes_every_step() {
    passes_every_step(Cli::Claude, CLAUDE_MODEL).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the installed Codex with the recording profile"]
async fn the_installed_codex_passes_every_step() {
    passes_every_step(Cli::Codex, CODEX_MODEL).await;
}

async fn passes_every_step(cli: Cli, model: &str) {
    let kind = kind_of(cli);
    let profile = Profile {
        name: "recording".into(),
        home: Some(profile_home(kind).expect("recording profile")),
        env: Vec::new(),
        mcp: Default::default(),
    };
    let launcher = CliLauncher::from_environment().with_profile(profile, model);
    let executable = |path: &Path| path.is_file();
    let path = std::env::var("PATH").ok();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let program = launch::locate(kind, path.as_deref(), home.as_deref(), &executable)
        .expect("the CLI is installed");
    let said = launcher.cli_version(kind).await.expect("its version");
    let version = Version::parse(&said).unwrap();
    let trial = CliTrial::new(launcher);

    let started = Instant::now();
    let steps = Mutex::new(Vec::new());
    let step = |step: Step| {
        println!("{:>6.1}s {}", started.elapsed().as_secs_f32(), step.doing());
        steps.lock().unwrap().push(step);
    };
    let result = trial.all(cli, &program, &version, &step).await;
    println!("{:>6.1}s {result:?}", started.elapsed().as_secs_f32());
    assert_eq!(result, Ok(()));
    assert_eq!(
        *steps.lock().unwrap(),
        [Step::Starts, Step::SignedIn, Step::Models, Step::Approval]
    );

    // The same program as another version doesn't pass.
    let other = Version::parse("0.0.1").unwrap();
    let failed = trial.all(cli, &program, &other, &|_| {}).await.unwrap_err();
    assert_eq!(failed.step, Step::Starts);
}
