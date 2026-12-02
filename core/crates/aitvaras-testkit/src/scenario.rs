//! Scripted sessions. The recorder runs a scenario against the real CLI to
//! make a fixture; the tests run the same scenario against the fixture.

use std::collections::BTreeMap;
use std::time::Duration;

use aitvaras_agents::transcript::Transcript;
use aitvaras_agents::{
    Agent, AgentEvent, AgentKind, Answer, InputId, PermissionPolicy, RequestKind, TurnInput,
};
use serde::Serialize;

/// Input IDs scenarios use. The recorder's sanitizer keeps this prefix, so
/// fixtures and tests agree on them.
pub const INPUT_PREFIX: &str = "a17a0000-0000-4000-8000-";

pub fn input_id(n: u8) -> InputId {
    let text = format!("{INPUT_PREFIX}{n:012}");
    InputId(uuid::Uuid::parse_str(&text).unwrap_or_default())
}

/// The working folder every fixture is recorded in (after sanitizing).
pub const PROJECT: &str = "/tmp/project";

#[derive(Clone, Copy, Debug)]
pub enum Wait {
    TurnEnded,
    Request,
    Exited,
}

#[derive(Clone, Copy, Debug)]
pub enum Reply {
    Allow,
    Deny(&'static str),
    ApprovePlan,
    /// Every question gets its first option.
    FirstOptions,
}

#[derive(Clone, Copy, Debug)]
pub enum Step {
    Send {
        input: u8,
        text: &'static str,
        catch_up: Option<&'static str>,
    },
    Until(Wait),
    /// Answer the latest unanswered request.
    Answer(Reply),
    /// Answer every request with `Reply` until the turn ends.
    AnswerAllUntilEnd(Reply),
    Interrupt,
    SetPolicy(PermissionPolicy),
}

#[derive(Clone, Debug)]
pub struct Scenario {
    pub name: &'static str,
    pub agent: AgentKind,
    pub policy: PermissionPolicy,
    pub steps: Vec<Step>,
    /// Files the recorder creates in the project folder: (path, content).
    pub files: Vec<(&'static str, &'static str)>,
}

/// What running a scenario produced.
#[derive(Debug, Default, Serialize)]
pub struct Run {
    pub events: Vec<AgentEvent>,
    pub transcript: Transcript,
    pub failures: Vec<String>,
}

/// How long a wait may take. Replays run on tokio's paused clock, where a
/// stuck wait fails at once instead of after this long.
pub const WAIT: Duration = Duration::from_secs(150);

pub async fn run(agent: &dyn Agent, scenario: &Scenario) -> Run {
    let mut run = Run::default();
    let mut open: Vec<(aitvaras_agents::RequestId, RequestKind)> = Vec::new();
    for step in &scenario.steps {
        let result = match *step {
            Step::Send {
                input,
                text,
                catch_up,
            } => {
                run.transcript.user_sent(input_id(input), text);
                let mut turn = TurnInput::text(input_id(input), text);
                turn.catch_up = catch_up.map(String::from);
                agent
                    .send(turn)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            }
            Step::Until(wait) => until(agent, &mut run, &mut open, wait, None).await,
            Step::Answer(reply) => match open.pop() {
                Some((id, kind)) => answer(agent, &id, &kind, reply).await,
                None => Err("no open request to answer".into()),
            },
            Step::AnswerAllUntilEnd(reply) => {
                until(agent, &mut run, &mut open, Wait::TurnEnded, Some(reply)).await
            }
            Step::Interrupt => agent.interrupt().await.map_err(|error| error.to_string()),
            Step::SetPolicy(policy) => agent
                .set_policy(policy)
                .await
                .map_err(|error| error.to_string()),
        };
        if let Err(error) = result {
            run.failures.push(format!("{step:?}: {error}"));
            break;
        }
    }
    run
}

async fn until(
    agent: &dyn Agent,
    run: &mut Run,
    open: &mut Vec<(aitvaras_agents::RequestId, RequestKind)>,
    wait: Wait,
    auto: Option<Reply>,
) -> Result<(), String> {
    loop {
        let event = tokio::time::timeout(WAIT, agent.next_event())
            .await
            .map_err(|_| format!("timed out waiting for {wait:?}"))?;
        let Some(event) = event else {
            return match wait {
                Wait::Exited => Ok(()),
                _ => Err(format!("the agent exited while waiting for {wait:?}")),
            };
        };
        run.transcript.apply(&event);
        run.events.push(event.clone());
        match (&event, wait) {
            (AgentEvent::Request { id, kind, .. }, _) => match auto {
                Some(reply) => answer(agent, id, kind, reply).await?,
                None => {
                    open.push((id.clone(), kind.clone()));
                    if matches!(wait, Wait::Request) {
                        return Ok(());
                    }
                }
            },
            (AgentEvent::RequestResolved { id }, _) => open.retain(|(open_id, _)| open_id != id),
            (AgentEvent::TurnEnded { .. }, Wait::TurnEnded) => return Ok(()),
            (AgentEvent::TurnEnded { .. }, Wait::Request) => {
                return Err("the turn ended without a request".into());
            }
            (AgentEvent::Exited { .. }, Wait::Exited) => return Ok(()),
            (AgentEvent::Exited { .. }, _) => {
                return Err(format!("the agent exited while waiting for {wait:?}"));
            }
            _ => {}
        }
    }
}

async fn answer(
    agent: &dyn Agent,
    id: &aitvaras_agents::RequestId,
    kind: &RequestKind,
    reply: Reply,
) -> Result<(), String> {
    let answer = match (reply, kind) {
        (Reply::FirstOptions, RequestKind::Questions { questions }) => Answer::Answers(
            questions
                .iter()
                .map(|q| {
                    (
                        q.id.clone(),
                        q.options
                            .first()
                            .map(|o| vec![o.label.clone()])
                            .unwrap_or_default(),
                    )
                })
                .collect::<BTreeMap<_, _>>(),
        ),
        (Reply::ApprovePlan | Reply::Allow, RequestKind::Plan { .. }) => Answer::ApprovePlan,
        (Reply::Deny(reason), RequestKind::Plan { .. }) => Answer::RejectPlan {
            feedback: reason.into(),
        },
        (Reply::Deny(reason), _) => Answer::Deny {
            reason: reason.into(),
        },
        (_, _) => Answer::Allow {
            updated_input: None,
        },
    };
    agent
        .answer(id, answer)
        .await
        .map_err(|error| error.to_string())
}

const CATCH_UP: &str = "Caught up on 1 message from another agent:\nUser: My name is Alex.";

/// Every recorded scenario. Hand-written fixtures have no scenario run by the
/// recorder; their tests drive them directly.
pub fn all() -> Vec<Scenario> {
    use AgentKind::{Claude, Codex};
    use PermissionPolicy::{Auto, Plan};
    let files = vec![("a.txt", "apple\n"), ("b.txt", "banana\n")];
    let mut scenarios = Vec::new();
    for agent in [Claude, Codex] {
        scenarios.push(Scenario {
            name: "plain",
            agent,
            policy: Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Reply with the single word: pong.",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
            ],
            files: vec![],
        });
        let read_both = match agent {
            Claude => {
                "Read a.txt and b.txt with two separate Read tool calls in one message, then name both fruits in one sentence."
            }
            Codex => {
                "Run `cat a.txt` and `cat b.txt` as two separate shell commands, then name both fruits in one sentence."
            }
        };
        scenarios.push(Scenario {
            name: "multi-tool",
            agent,
            policy: Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: read_both,
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
            ],
            files: files.clone(),
        });
        let needs_approval = match agent {
            Claude => {
                "Run the shell command `date > /tmp/aitvaras-approval-check` with the Bash tool, then say done."
            }
            Codex => {
                "Run the shell command `curl -sI https://example.com` (it needs network access, so request it), then say done."
            }
        };
        scenarios.push(Scenario {
            name: "approval",
            agent,
            policy: Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: needs_approval,
                    catch_up: None,
                },
                Step::Until(Wait::Request),
                Step::Answer(Reply::Allow),
                Step::AnswerAllUntilEnd(Reply::Allow),
            ],
            files: vec![],
        });
        scenarios.push(Scenario {
            name: "denied",
            agent,
            policy: Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: needs_approval,
                    catch_up: None,
                },
                Step::Until(Wait::Request),
                Step::Answer(Reply::Deny("Not now, the user wants to review first.")),
                Step::AnswerAllUntilEnd(Reply::Deny("Not now.")),
            ],
            files: vec![],
        });
        scenarios.push(Scenario {
            name: "plan",
            agent,
            policy: Plan,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Plan how to create hello.txt containing hi. Two steps at most.",
                    catch_up: None,
                },
                Step::Until(Wait::Request),
                Step::Answer(Reply::ApprovePlan),
                Step::AnswerAllUntilEnd(Reply::Allow),
            ],
            files: vec![],
        });
        // Codex offers questions only in its Plan collaboration mode, which
        // app-server doesn't expose; its capability entry is generic.
        if agent == Claude {
            scenarios.push(Scenario {
            name: "question",
            agent,
            policy: Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Use the AskUserQuestion tool to ask me whether I prefer red or blue, then state my answer.",
                    catch_up: None,
                },
                Step::Until(Wait::Request),
                Step::Answer(Reply::FirstOptions),
                Step::Until(Wait::TurnEnded),
            ],
            files: vec![],
        });
        }
        scenarios.push(Scenario {
            name: "compaction",
            agent,
            policy: Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Remember the word kiwi. Reply with ok.",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
                Step::Send {
                    input: 2,
                    text: "/compact",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
            ],
            files: vec![],
        });
    }
    scenarios.push(Scenario {
        name: "slash-command",
        agent: Claude,
        policy: Auto,
        steps: vec![
            Step::Send {
                input: 1,
                text: "/context",
                catch_up: None,
            },
            Step::Until(Wait::TurnEnded),
            Step::Send {
                input: 2,
                text: "/shout hello",
                catch_up: Some(CATCH_UP),
            },
            Step::Until(Wait::TurnEnded),
        ],
        files: vec![(
            ".claude/commands/shout.md",
            "Repeat the arguments in capital letters and nothing else: $ARGUMENTS\n",
        )],
    });
    scenarios.push(Scenario {
        name: "slash-command",
        agent: Codex,
        policy: Auto,
        steps: vec![Step::Send { input: 1, text: "$shout hello", catch_up: Some(CATCH_UP) }, Step::Until(Wait::TurnEnded)],
        files: vec![(
            ".agents/skills/shout/SKILL.md",
            "---\nname: shout\ndescription: Repeat the user's words in capital letters.\n---\n\nRepeat the words after the skill mention in capital letters and nothing else.\n",
        )],
    });
    scenarios.push(Scenario {
        name: "cli-started",
        agent: Claude,
        policy: Auto,
        steps: vec![
            Step::Send {
                input: 1,
                text: "Call the ScheduleWakeup tool once with delaySeconds 60, reason 'fixture', and prompt 'Say: woke up.' Then reply with: scheduled.",
                catch_up: None,
            },
            Step::AnswerAllUntilEnd(Reply::Allow),
            // The wake-up: a turn the CLI starts on its own.
            Step::Until(Wait::TurnEnded),
        ],
        files: vec![],
    });
    scenarios
}

pub fn find(agent: AgentKind, name: &str) -> Option<Scenario> {
    all()
        .into_iter()
        .find(|scenario| scenario.agent == agent && scenario.name == name)
}
