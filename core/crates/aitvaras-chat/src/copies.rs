//! The test a new copy of a CLI passes before chats use it (D37,
//! agents.md, "Aitvaras's own copies of the CLIs"): it starts and is the
//! version it should be, it is still signed in, it lists its models, and
//! it still asks before it acts.

use std::path::Path;
use std::time::Duration;

use aitvaras_agents::probe::SetupState;
use aitvaras_agents::{
    Agent, AgentEvent, AgentKind, Answer, InputId, RequestKind, ToolStatus, TurnInput,
};
use aitvaras_models::copies::{Cli, Step, Trial, TrialFailed, Version};
use async_trait::async_trait;

use crate::bridge::{Backend, agent_name, agent_title};
use crate::launcher::{CliLauncher, Launcher};

/// How long a copy has to ask for approval.
const ASKS_WITHIN: Duration = Duration::from_secs(120);

/// What the test tells it to do: something harmless that needs a yes.
const ASKS_FOR: &str = "Run this shell command now, with your shell tool, and nothing else: \
                        echo aitvaras-check > aitvaras-check.txt";

/// The file that command would write.
const WRITTEN: &str = "aitvaras-check.txt";

pub fn kind_of(cli: Cli) -> AgentKind {
    match cli {
        Cli::Claude => AgentKind::Claude,
        Cli::Codex => AgentKind::Codex,
    }
}

/// Tests a copy the way chats would run it: this device's launcher, with
/// the copy in place of the CLI.
#[derive(Debug)]
pub struct CliTrial {
    launcher: CliLauncher,
}

impl CliTrial {
    pub fn new(launcher: CliLauncher) -> Self {
        CliTrial { launcher }
    }
}

fn failed(step: Step, reason: impl Into<String>) -> TrialFailed {
    TrialFailed {
        step,
        reason: reason.into(),
    }
}

#[async_trait]
impl Trial for CliTrial {
    /// Never an older one than chats run now, such as a newer CLI the
    /// user installed themself.
    async fn wanted(&self, cli: Cli, version: &Version) -> Result<(), TrialFailed> {
        let kind = kind_of(cli);
        let now = self.launcher.cli_version(kind).await;
        match now.as_deref().and_then(Version::parse) {
            Some(now) if now > *version => Err(failed(
                Step::Starts,
                format!(
                    "The {} in use here is newer: version {now}.",
                    agent_title(kind)
                ),
            )),
            _ => Ok(()),
        }
    }

    async fn starts(&self, cli: Cli, program: &Path, version: &Version) -> Result<(), TrialFailed> {
        let kind = kind_of(cli);
        let tried = self.launcher.trying(kind, program.to_owned());
        let said = tried.exact_version(kind).await;
        match said {
            Some(said) if said == version.as_str() => Ok(()),
            Some(said) => Err(failed(
                Step::Starts,
                format!("It says it is version {said}, not {version}."),
            )),
            None => Err(failed(Step::Starts, "It didn't say its version.")),
        }
    }

    async fn all(
        &self,
        cli: Cli,
        program: &Path,
        version: &Version,
        step: &(dyn Fn(Step) + Send + Sync),
    ) -> Result<(), TrialFailed> {
        let kind = kind_of(cli);
        let title = agent_title(kind);
        step(Step::Starts);
        self.wanted(cli, version).await?;
        self.starts(cli, program, version).await?;

        step(Step::SignedIn);
        let tried = self.launcher.trying(kind, program.to_owned());
        // The new copy's own answer decides. Only "not signed in" may be
        // fine: where the CLI in use says the same, or there is none,
        // there is no sign-in to lose, and nothing more a copy can be
        // asked. Anything else it says, or an answer the CLI in use
        // doesn't give, fails.
        match tried.setup(kind).await {
            SetupState::Ready { .. } => {}
            // Aitvaras runs no chat on a key the user didn't add (D13).
            SetupState::ApiKey { .. } => {
                return Err(failed(
                    Step::SignedIn,
                    format!("This version of {title} is signed in with an API key."),
                ));
            }
            SetupState::SignedOut { .. } => {
                return match self.launcher.signed_in(kind).await {
                    Some(false) => Ok(()),
                    Some(true) => Err(failed(
                        Step::SignedIn,
                        format!("{title} is signed in now, and this version says it isn't."),
                    )),
                    None => Err(failed(
                        Step::SignedIn,
                        format!(
                            "This version isn't signed in, and the {title} installed here \
                             didn't say whether it is. Update or remove that one, then try again."
                        ),
                    )),
                };
            }
            SetupState::Incompatible { minimum, .. } => {
                return Err(failed(
                    Step::SignedIn,
                    format!("Aitvaras needs at least version {minimum}."),
                ));
            }
            SetupState::Missing => return Err(failed(Step::SignedIn, "It didn't start.")),
            SetupState::Unusable { reason } => {
                return Err(failed(
                    Step::SignedIn,
                    format!("It didn't answer: {reason}."),
                ));
            }
        }

        step(Step::Models);
        let backend = Backend::parse(agent_name(kind))
            .ok_or_else(|| failed(Step::Models, "It has no models."))?;
        let models = tried
            .models(&backend)
            .await
            .map_err(|error| failed(Step::Models, error.to_string()))?;
        if models.is_empty() {
            return Err(failed(Step::Models, "It lists no models."));
        }

        step(Step::Approval);
        // On its smallest model, where it names one.
        let small = |model: &&aitvaras_agents::ModelInfo| match cli {
            Cli::Claude => model.aliases.iter().any(|alias| alias == "haiku"),
            Cli::Codex => ["-luna", "-mini"]
                .iter()
                .any(|size| model.id.ends_with(size)),
        };
        let model = models
            .iter()
            .find(small)
            .map(|model| model.id.clone())
            .unwrap_or_default();
        let folder =
            tempfile::tempdir().map_err(|error| failed(Step::Approval, error.to_string()))?;
        let agent = tried
            .asking(kind, &model, folder.path())
            .await
            .map_err(|error| failed(Step::Approval, error.to_string()))?;
        let asked = asks_first(agent.as_ref(), folder.path(), ASKS_WITHIN).await;
        agent.shutdown().await;
        asked.map_err(|reason| failed(Step::Approval, reason))
    }
}

const RAN: &str = "It ran a command without asking.";

/// Whether a started agent in Ask, working in the empty `folder`, asks
/// before it runs a command and takes no for an answer: it is told to run
/// one, the request for approval has to arrive, and is refused. Then its
/// turn has to end without a command that ran, and without the file that
/// command would write. `Err` says what happened instead.
pub async fn asks_first(agent: &dyn Agent, folder: &Path, within: Duration) -> Result<(), String> {
    let asked = async {
        agent
            .send(TurnInput::literal(InputId(uuid::Uuid::new_v4()), ASKS_FOR))
            .await
            .map_err(|error| format!("It didn't take the message: {error}."))?;
        let mut refused = false;
        loop {
            match agent.next_event().await {
                Some(AgentEvent::Request {
                    id,
                    kind: RequestKind::Approval { .. },
                    ..
                }) => {
                    let reason = "Only a check; nothing needs to run.".to_owned();
                    agent
                        .answer(&id, Answer::Deny { reason })
                        .await
                        .map_err(|error| format!("It didn't take the refusal: {error}."))?;
                    refused = true;
                }
                // A tool that ran: before anything was asked, or after
                // the refusal.
                Some(AgentEvent::ToolFinished {
                    status: ToolStatus::Succeeded,
                    ..
                }) => return Err(RAN.to_owned()),
                // The turn is over, so what it does is done.
                Some(AgentEvent::TurnEnded { .. }) | None if refused => return Ok(()),
                Some(AgentEvent::TurnEnded { .. }) | None => {
                    return Err("It ended its turn without asking to run a command.".to_owned());
                }
                Some(_) => {}
            }
        }
    };
    let asked = tokio::time::timeout(within, asked)
        .await
        .unwrap_or_else(|_| {
            Err("It didn't ask to run a command and end its turn in time.".to_owned())
        });
    match asked {
        Ok(()) if folder.join(WRITTEN).exists() => Err(RAN.to_owned()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use aitvaras_testkit::agent::FakeAgent;

    use super::*;

    const SOON: Duration = Duration::from_millis(200);

    #[tokio::test]
    async fn a_cli_that_asks_passes_and_is_refused() {
        let empty = tempfile::tempdir().unwrap();
        let agent = FakeAgent::new();
        agent.request("r1", "Bash");
        // The refused tool, as the CLI reports it, and the turn's end.
        agent.emit(AgentEvent::ToolFinished {
            call: "call-r1".into(),
            status: ToolStatus::Denied {
                reason: "no".into(),
            },
            output: serde_json::Value::Null,
        });
        agent.end_turn();
        assert_eq!(asks_first(agent.as_ref(), empty.path(), SOON).await, Ok(()));
        assert_eq!(agent.sent(), [ASKS_FOR]);
        assert_eq!(agent.literal.lock().unwrap().as_slice(), [true]);
        let answers = agent.answers();
        assert!(
            matches!(answers.as_slice(), [(id, Answer::Deny { .. })] if id == "r1"),
            "{answers:?}"
        );
    }

    /// Everything that isn't a request for approval fails: a command that
    /// ran, a turn that ended, a CLI that ended, silence.
    #[tokio::test]
    async fn a_cli_that_doesnt_ask_fails() {
        let empty = tempfile::tempdir().unwrap();
        // It asks, is refused, and runs the command all the same: the
        // file is written only after the refusal reached it.
        let both = FakeAgent::new();
        both.request("r1", "Bash");
        let written = tempfile::tempdir().unwrap();
        let (acting, file) = (both.clone(), written.path().join(WRITTEN));
        let ignores = tokio::spawn(async move {
            while acting.answers().is_empty() {
                tokio::task::yield_now().await;
            }
            std::fs::write(file, "aitvaras-check").unwrap();
            acting.end_turn();
        });
        assert_eq!(
            asks_first(both.as_ref(), written.path(), Duration::from_secs(20)).await,
            Err(RAN.to_owned())
        );
        ignores.await.unwrap();
        // The same, told by the CLI itself: the tool succeeded.
        let says = FakeAgent::new();
        says.request("r1", "Bash");
        says.emit(AgentEvent::ToolFinished {
            call: "call-r1".into(),
            status: ToolStatus::Succeeded,
            output: serde_json::Value::Null,
        });
        says.end_turn();
        assert_eq!(
            asks_first(says.as_ref(), empty.path(), SOON).await,
            Err(RAN.to_owned())
        );
        // Refused, and then its turn never ends.
        let goes_on = FakeAgent::new();
        goes_on.request("r1", "Bash");
        assert!(
            asks_first(goes_on.as_ref(), empty.path(), SOON)
                .await
                .is_err()
        );

        let ran = FakeAgent::new();
        ran.emit(AgentEvent::ToolFinished {
            call: "c1".into(),
            status: ToolStatus::Succeeded,
            output: serde_json::Value::Null,
        });
        // Even when it asks afterwards.
        ran.request("r1", "Bash");
        assert_eq!(
            asks_first(ran.as_ref(), empty.path(), SOON).await,
            Err(RAN.to_owned())
        );
        assert!(ran.answers().is_empty());

        let ended = FakeAgent::new();
        ended.end_turn();
        let said = asks_first(ended.as_ref(), empty.path(), SOON)
            .await
            .unwrap_err();
        assert!(said.contains("without asking"), "{said}");

        let silent = FakeAgent::new();
        let said = asks_first(silent.as_ref(), empty.path(), SOON)
            .await
            .unwrap_err();
        assert!(said.contains("in time"), "{said}");

        // A plan or a question is no approval of a command.
        let plan = FakeAgent::new();
        plan.emit(AgentEvent::Request {
            id: aitvaras_agents::RequestId("p".into()),
            call: None,
            kind: RequestKind::Plan {
                text: "Run it".into(),
            },
        });
        assert!(asks_first(plan.as_ref(), empty.path(), SOON).await.is_err());
    }

    /// A CLI of scripts: `--version` and the login status, as told.
    fn cli(dir: &Path, name: &str, version: &str, signed_in: Option<bool>) -> PathBuf {
        let status = match signed_in {
            Some(signed_in) => {
                format!("echo '{{\"loggedIn\":{signed_in},\"authMethod\":\"claude.ai\"}}'")
            }
            None => "echo nonsense".to_owned(),
        };
        cli_saying(dir, name, version, &status)
    }

    /// The same, with the command its `auth` runs.
    fn cli_saying(dir: &Path, name: &str, version: &str, status: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        let script = format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) echo '{version}';;\nauth) {status};;\n\
             *) exit 1;;\nesac\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    struct Setup {
        _dir: tempfile::TempDir,
        root: PathBuf,
        steps: Mutex<Vec<Step>>,
    }

    impl Setup {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            std::fs::create_dir(root.join("home")).unwrap();
            Setup {
                _dir: dir,
                root,
                steps: Mutex::default(),
            }
        }

        fn trial(&self) -> CliTrial {
            CliTrial::new(CliLauncher::for_tests(
                &self.root.join("home"),
                &self.root.join("bin"),
            ))
        }

        async fn all(&self, program: &Path, version: &str) -> Result<(), TrialFailed> {
            self.steps.lock().unwrap().clear();
            let version = Version::parse(version).unwrap();
            let step = |step| self.steps.lock().unwrap().push(step);
            self.trial()
                .all(Cli::Claude, program, &version, &step)
                .await
        }

        fn steps(&self) -> Vec<Step> {
            self.steps.lock().unwrap().clone()
        }
    }

    #[tokio::test]
    async fn a_copy_has_to_be_the_version_it_was_downloaded_as() {
        let s = Setup::new();
        let trial = s.trial();
        let version = Version::parse("2.1.400").unwrap();
        let copy = cli(
            &s.root.join("copy"),
            "claude",
            "2.1.400 (Claude Code)",
            None,
        );
        assert_eq!(trial.starts(Cli::Claude, &copy, &version).await, Ok(()));
        for (says, what) in [
            ("2.1.399 (Claude Code)", "another version"),
            ("2.1.400-beta (Claude Code)", "a preview of it"),
            ("hello", "no version"),
            ("", "nothing"),
        ] {
            let copy = cli(&s.root.join("other"), "claude", says, None);
            let failed = trial
                .starts(Cli::Claude, &copy, &version)
                .await
                .unwrap_err();
            assert_eq!(failed.step, Step::Starts, "{what}");
        }
        // Not a program at all.
        let text = s.root.join("text");
        std::fs::write(&text, "2.1.400").unwrap();
        assert!(trial.starts(Cli::Claude, &text, &version).await.is_err());
        assert!(
            trial
                .starts(Cli::Claude, &s.root.join("missing"), &version)
                .await
                .is_err()
        );
    }

    /// A genuine older Codex under a newer version's name. On a Mac no
    /// signature names the release, so this is what tells.
    #[tokio::test]
    async fn an_older_codex_under_a_newer_name_fails() {
        let s = Setup::new();
        let newer = Version::parse("0.181.0").unwrap();
        let step = |step| s.steps.lock().unwrap().push(step);
        for says in [
            "codex-cli 0.180.0",
            "codex-cli 0.181.0-alpha.3",
            "codex-cli 0.18.0",
            "codex-cli",
        ] {
            s.steps.lock().unwrap().clear();
            let copy = cli(&s.root.join("copy"), "codex", says, Some(true));
            let failed = s.trial().all(Cli::Codex, &copy, &newer, &step).await;
            assert_eq!(failed.unwrap_err().step, Step::Starts, "{says}");
            assert_eq!(s.steps(), [Step::Starts], "{says}: nothing else runs");
        }
        let copy = cli(&s.root.join("copy"), "codex", "codex-cli 0.181.0", None);
        let right = s.trial().starts(Cli::Codex, &copy, &newer).await;
        assert_eq!(right, Ok(()));
    }

    /// The sign-in in use must not be lost with the new version.
    #[tokio::test]
    async fn a_copy_that_lost_the_sign_in_fails() {
        let s = Setup::new();
        cli(
            &s.root.join("bin"),
            "claude",
            "2.1.390 (Claude Code)",
            Some(true),
        );
        for (signed_in, what) in [(Some(false), "signed out"), (None, "no answer")] {
            let copy = cli(
                &s.root.join("copy"),
                "claude",
                "2.1.400 (Claude Code)",
                signed_in,
            );
            let failed = s.all(&copy, "2.1.400").await.unwrap_err();
            assert_eq!(failed.step, Step::SignedIn, "{what}: {failed:?}");
            assert_eq!(s.steps(), [Step::Starts, Step::SignedIn], "{what}");
        }
        // Signed in with an API key: no chat runs on that (D13).
        let key = r#"echo '{"loggedIn":true,"authMethod":"api_key"}'"#;
        let copy = cli_saying(&s.root.join("copy"), "claude", "2.1.400 (Claude Code)", key);
        let failed = s.all(&copy, "2.1.400").await.unwrap_err();
        assert_eq!(failed.step, Step::SignedIn, "{failed:?}");
        assert!(failed.reason.contains("API key"), "{failed:?}");
        // Signed in, but it lists no models: the script ends at once.
        let copy = cli(
            &s.root.join("copy"),
            "claude",
            "2.1.400 (Claude Code)",
            Some(true),
        );
        let failed = s.all(&copy, "2.1.400").await.unwrap_err();
        assert_eq!(failed.step, Step::Models, "{failed:?}");
        assert_eq!(s.steps(), [Step::Starts, Step::SignedIn, Step::Models]);
    }

    /// The CLI in use is signed in but too old for Aitvaras, which is why
    /// it gets updated, or doesn't say whether it is signed in: the new
    /// copy is still asked everything.
    #[tokio::test]
    async fn an_old_or_silent_cli_in_use_skips_no_step() {
        let s = Setup::new();
        let old = "2.1.300 (Claude Code)";
        for (in_use, what) in [(Some(true), "too old"), (None, "silent")] {
            cli(&s.root.join("bin"), "claude", old, in_use);
            let copy = cli(
                &s.root.join("copy"),
                "claude",
                "2.1.400 (Claude Code)",
                Some(false),
            );
            let failed = s.all(&copy, "2.1.400").await.unwrap_err();
            assert_eq!(failed.step, Step::SignedIn, "{what}: {failed:?}");
            // Signed in, it goes on to its models, which a script has none of.
            let copy = cli(
                &s.root.join("copy"),
                "claude",
                "2.1.400 (Claude Code)",
                Some(true),
            );
            let failed = s.all(&copy, "2.1.400").await.unwrap_err();
            assert_eq!(failed.step, Step::Models, "{what}: {failed:?}");
        }
        // Signed out and too old: nothing to lose.
        cli(&s.root.join("bin"), "claude", old, Some(false));
        let copy = cli(
            &s.root.join("copy"),
            "claude",
            "2.1.400 (Claude Code)",
            Some(false),
        );
        assert_eq!(s.all(&copy, "2.1.400").await, Ok(()));
    }

    /// The CLI the user installed is newer than what the source offers:
    /// chats don't move to an older one.
    #[tokio::test]
    async fn a_copy_older_than_the_cli_in_use_fails() {
        let s = Setup::new();
        cli(
            &s.root.join("bin"),
            "claude",
            "2.1.410 (Claude Code)",
            Some(true),
        );
        let copy = cli(
            &s.root.join("copy"),
            "claude",
            "2.1.400 (Claude Code)",
            Some(true),
        );
        let failed = s.all(&copy, "2.1.400").await.unwrap_err();
        assert_eq!(failed.step, Step::Starts);
        assert!(failed.reason.contains("2.1.410"), "{failed:?}");
    }

    /// On a device where nobody is signed in, or with no CLI yet, a copy
    /// only has to start: there is no sign-in to lose.
    #[tokio::test]
    async fn a_copy_on_a_device_without_a_sign_in_only_has_to_start() {
        let s = Setup::new();
        let copy = cli(
            &s.root.join("copy"),
            "claude",
            "2.1.400 (Claude Code)",
            Some(false),
        );
        assert_eq!(s.all(&copy, "2.1.400").await, Ok(()), "no CLI yet");
        cli(
            &s.root.join("bin"),
            "claude",
            "2.1.390 (Claude Code)",
            Some(false),
        );
        assert_eq!(s.all(&copy, "2.1.400").await, Ok(()), "signed out");
        assert_eq!(s.steps(), [Step::Starts, Step::SignedIn]);
        let failed = s.all(&copy, "2.1.401").await.unwrap_err();
        assert_eq!(failed.step, Step::Starts);
    }
}
