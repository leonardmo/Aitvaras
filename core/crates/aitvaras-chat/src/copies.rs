//! The test a new copy of a CLI passes before chats use it (D37,
//! agents.md, "Aitvaras's own copies of the CLIs"): it starts and is the
//! version it should be, it is still signed in, it lists its models, and
//! it still asks before it acts.

use std::path::Path;
use std::time::Duration;

use aitvaras_agents::probe::SetupState;
use aitvaras_agents::{Agent, AgentEvent, AgentKind, Answer, InputId, RequestKind, TurnInput};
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
    async fn starts(&self, cli: Cli, program: &Path, version: &Version) -> Result<(), TrialFailed> {
        let kind = kind_of(cli);
        let tried = self.launcher.trying(kind, program.to_owned());
        let said = tried.cli_version(kind).await;
        match said.as_deref().and_then(Version::parse) {
            Some(said) if said == *version => Ok(()),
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
        self.starts(cli, program, version).await?;

        step(Step::SignedIn);
        // Nobody signed in here yet (a new device): there is no sign-in
        // to lose, and nothing more a copy can be asked.
        if !matches!(self.launcher.setup(kind).await, SetupState::Ready { .. }) {
            return Ok(());
        }
        let tried = self.launcher.trying(kind, program.to_owned());
        match tried.setup(kind).await {
            SetupState::Ready { .. } => {}
            SetupState::SignedOut { .. } | SetupState::ApiKey { .. } => {
                return Err(failed(
                    Step::SignedIn,
                    format!("{title} is signed in now, and this version says it isn't."),
                ));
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
        let model = models
            .iter()
            .find(|model| model.aliases.iter().any(|alias| alias == "haiku"))
            .map(|model| model.id.clone())
            .unwrap_or_default();
        let folder =
            tempfile::tempdir().map_err(|error| failed(Step::Approval, error.to_string()))?;
        let agent = tried
            .asking(kind, &model, folder.path())
            .await
            .map_err(|error| failed(Step::Approval, error.to_string()))?;
        let asked = asks_first(agent.as_ref(), ASKS_WITHIN).await;
        agent.shutdown().await;
        // What it wrote, if it ran after all, goes with the folder.
        let asked = match asked {
            Ok(()) if folder.path().join(WRITTEN).exists() => Err(RAN.to_owned()),
            other => other,
        };
        asked.map_err(|reason| failed(Step::Approval, reason))
    }
}

const RAN: &str = "It ran a command without asking.";

/// Whether a started agent in Ask asks before it runs a command: it is
/// told to run one, the request for approval has to arrive, and is
/// refused. `Err` says what happened instead.
pub async fn asks_first(agent: &dyn Agent, within: Duration) -> Result<(), String> {
    let asked = async {
        agent
            .send(TurnInput::literal(InputId(uuid::Uuid::new_v4()), ASKS_FOR))
            .await
            .map_err(|error| format!("It didn't take the message: {error}."))?;
        loop {
            match agent.next_event().await {
                Some(AgentEvent::Request {
                    id,
                    kind: RequestKind::Approval { .. },
                    ..
                }) => {
                    let reason = "Only a check; nothing needs to run.".to_owned();
                    let _ = agent.answer(&id, Answer::Deny { reason }).await;
                    return Ok(());
                }
                // A tool that ran before anything was asked.
                Some(AgentEvent::ToolFinished { .. }) => return Err(RAN.to_owned()),
                Some(AgentEvent::TurnEnded { .. }) | None => {
                    return Err("It ended its turn without asking to run a command.".to_owned());
                }
                Some(_) => {}
            }
        }
    };
    tokio::time::timeout(within, asked)
        .await
        .unwrap_or_else(|_| Err("It didn't ask to run a command in time.".to_owned()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use aitvaras_agents::ToolStatus;
    use aitvaras_testkit::agent::FakeAgent;

    use super::*;

    const SOON: Duration = Duration::from_millis(200);

    #[tokio::test]
    async fn a_cli_that_asks_passes_and_is_refused() {
        let agent = FakeAgent::new();
        agent.request("r1", "Bash");
        assert_eq!(asks_first(agent.as_ref(), SOON).await, Ok(()));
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
        let ran = FakeAgent::new();
        ran.emit(AgentEvent::ToolFinished {
            call: "c1".into(),
            status: ToolStatus::Succeeded,
            output: serde_json::Value::Null,
        });
        // Even when it asks afterwards.
        ran.request("r1", "Bash");
        assert_eq!(asks_first(ran.as_ref(), SOON).await, Err(RAN.to_owned()));
        assert!(ran.answers().is_empty());

        let ended = FakeAgent::new();
        ended.end_turn();
        let said = asks_first(ended.as_ref(), SOON).await.unwrap_err();
        assert!(said.contains("without asking"), "{said}");

        let silent = FakeAgent::new();
        let said = asks_first(silent.as_ref(), SOON).await.unwrap_err();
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
        assert!(asks_first(plan.as_ref(), SOON).await.is_err());
    }

    /// A CLI of scripts: `--version` and the login status, as told.
    fn cli(dir: &Path, name: &str, version: &str, signed_in: Option<bool>) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        let status = match signed_in {
            Some(signed_in) => {
                format!("echo '{{\"loggedIn\":{signed_in},\"authMethod\":\"claude.ai\"}}'")
            }
            None => "echo nonsense".to_owned(),
        };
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
