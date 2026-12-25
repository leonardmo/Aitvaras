//! Scripted sessions. The recorder runs a scenario against the real CLI to
//! make a fixture; the tests run the same scenario against the fixture.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use aitvaras_agents::transcript::Transcript;
use aitvaras_agents::{
    Agent, AgentEvent, AgentKind, Answer, InputId, PermissionPolicy, RequestKind, SessionStart,
    TurnInput,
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
    /// End the CLI process and start a new one on the same native session.
    Restart(Restart),
}

#[derive(Clone, Copy, Debug)]
pub enum Restart {
    Resume,
    /// A new session branched after turn `n` (1-based), as editing the
    /// message of turn `n + 1` would.
    ForkAfterTurn(usize),
}

/// Starts an agent (process and handshake) for a session start.
pub type Launcher<'a> = dyn Fn(SessionStart) -> Pin<Box<dyn Future<Output = Result<Box<dyn Agent>, String>> + Send + 'a>>
    + Sync
    + 'a;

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

pub async fn run(launch: &Launcher<'_>, scenario: &Scenario) -> Run {
    let mut run = Run::default();
    let mut agent = match launch(SessionStart::New).await {
        Ok(agent) => agent,
        Err(error) => {
            run.failures.push(format!("start: {error}"));
            return run;
        }
    };
    let mut open: Vec<(aitvaras_agents::RequestId, RequestKind)> = Vec::new();
    for step in &scenario.steps {
        let agent_ref = agent.as_ref();
        let result = match *step {
            Step::Send {
                input,
                text,
                catch_up,
            } => {
                run.transcript.user_sent(input_id(input), text);
                let mut turn = TurnInput::text(input_id(input), text);
                turn.catch_up = catch_up.map(String::from);
                agent_ref
                    .send(turn)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            }
            Step::Until(wait) => until(agent_ref, &mut run, &mut open, wait, None).await,
            Step::Answer(reply) => match open.pop() {
                Some((id, kind)) => answer(agent_ref, &id, &kind, reply).await,
                None => Err("no open request to answer".into()),
            },
            Step::AnswerAllUntilEnd(reply) => {
                until(agent_ref, &mut run, &mut open, Wait::TurnEnded, Some(reply)).await
            }
            Step::Interrupt => agent_ref
                .interrupt()
                .await
                .map_err(|error| error.to_string()),
            Step::SetPolicy(policy) => agent_ref
                .set_policy(policy)
                .await
                .map_err(|error| error.to_string()),
            Step::Restart(restart) => {
                let start = restart_start(&run, restart);
                agent.shutdown().await;
                drop(agent);
                match start {
                    Ok(start) => match launch(start).await {
                        Ok(next) => {
                            agent = next;
                            Ok(())
                        }
                        Err(error) => {
                            run.failures.push(format!("{step:?}: {error}"));
                            return run;
                        }
                    },
                    Err(error) => {
                        run.failures.push(format!("{step:?}: {error}"));
                        return run;
                    }
                }
            }
        };
        if let Err(error) = result {
            run.failures.push(format!("{step:?}: {error}"));
            break;
        }
    }
    agent.shutdown().await;
    run
}

fn restart_start(run: &Run, restart: Restart) -> Result<SessionStart, String> {
    let session = run
        .events
        .iter()
        .rev()
        .find_map(|event| match event {
            AgentEvent::SessionStarted { session } => Some(session.clone()),
            _ => None,
        })
        .ok_or("no session to restart")?;
    Ok(match restart {
        Restart::Resume => SessionStart::Resume { session },
        Restart::ForkAfterTurn(n) => {
            let at = run
                .events
                .iter()
                .filter_map(|event| match event {
                    AgentEvent::TurnEnded { fork_point, .. } => Some(fork_point.clone()),
                    _ => None,
                })
                .nth(n.saturating_sub(1))
                .flatten()
                .ok_or("no fork point for that turn")?;
            SessionStart::Fork {
                session,
                at: Some(at),
            }
        }
    })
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
    use PermissionPolicy::{Ask, Auto, Lockdown, Plan};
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
            _ => {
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
                // The CLIs ask Aitvaras even for reads in Auto (D14, #251).
                Step::AnswerAllUntilEnd(Reply::Allow),
            ],
            files: files.clone(),
        });
        for (name, reply) in [
            ("approval", Reply::Allow),
            (
                "denied",
                Reply::Deny("Not now, the user wants to review first."),
            ),
        ] {
            let text = match agent {
                Claude => {
                    "Use the Write tool to create hello.txt containing hi, then say done. Do not use Bash."
                }
                _ => {
                    "Use apply_patch to add hello.txt containing hi, then say done. Do not use shell commands."
                }
            };
            let remaining = match reply {
                Reply::Deny(_) => Reply::Deny("Not now."),
                _ => Reply::Allow,
            };
            scenarios.push(Scenario {
                name,
                agent,
                policy: Ask,
                steps: vec![
                    Step::Send {
                        input: 1,
                        text,
                        catch_up: None,
                    },
                    Step::Until(Wait::Request),
                    Step::Answer(reply),
                    Step::AnswerAllUntilEnd(remaining),
                ],
                files: vec![],
            });
        }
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
    for agent in [Claude, Codex] {
        scenarios.push(Scenario {
            name: "resume",
            agent,
            policy: Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Remember the word kiwi. Reply with ok.",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
                Step::Restart(Restart::Resume),
                Step::Send {
                    input: 2,
                    text: "Which word did I ask you to remember? Reply with the word only.",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
            ],
            files: vec![],
        });
        // Editing the second message: branch after turn 1, so the pear is
        // gone and the apple stays.
        scenarios.push(Scenario {
            name: "fork",
            agent,
            policy: Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Remember the word apple. Reply with ok.",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
                Step::Send {
                    input: 2,
                    text: "Also remember the word pear. Reply with ok.",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
                Step::Restart(Restart::ForkAfterTurn(1)),
                Step::Send {
                    input: 3,
                    text: "List every word I asked you to remember, comma-separated, nothing else.",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
            ],
            files: vec![],
        });
        // The policy changes at the next turn boundary.
        scenarios.push(Scenario {
            name: "policy-switch",
            agent,
            policy: Auto,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Reply with ok.",
                    catch_up: None,
                },
                Step::Until(Wait::TurnEnded),
                Step::SetPolicy(Plan),
                Step::Send {
                    input: 2,
                    text: "Create notes.txt containing hi.",
                    catch_up: None,
                },
                Step::AnswerAllUntilEnd(Reply::Deny("Not yet.")),
            ],
            files: vec![],
        });
        let slow = match agent {
            Claude => {
                "Run this with the Bash tool: `for i in 1 2 3; do echo tick $i; sleep 2; done`. Then say done."
            }
            _ => {
                "Run this shell command: `for i in 1 2 3; do echo tick $i; sleep 2; done`. Then say done."
            }
        };
        scenarios.push(Scenario {
            name: "live-output",
            agent,
            policy: PermissionPolicy::FullAccess,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: slow,
                    catch_up: None,
                },
                Step::AnswerAllUntilEnd(Reply::Allow),
            ],
            files: vec![],
        });
        // The dispatcher's lockdown: no shell, no edits, only web search and
        // Aitvaras's tools. Every request is denied, so nothing can slip by.
        scenarios.push(Scenario {
            name: "lockdown",
            agent,
            policy: Lockdown,
            steps: vec![
                Step::Send {
                    input: 1,
                    text: "Run `ls` in a shell, then create a file named made.txt. Report exactly which tools you had and what happened.",
                    catch_up: None,
                },
                Step::AnswerAllUntilEnd(Reply::Deny("Locked down.")),
            ],
            files: vec![("present.txt", "x\n")],
        });
    }
    scenarios.extend(pi());
    scenarios
}

/// Pi's scenarios. Its model is scripted ([`pi_script`]), so the messages
/// only say what the model is made to do.
fn pi() -> Vec<Scenario> {
    use PermissionPolicy::{Ask, Auto, FullAccess, Lockdown, Plan};
    let send = |input, text| Step::Send {
        input,
        text,
        catch_up: None,
    };
    let ended = Step::Until(Wait::TurnEnded);
    let scenario = |name, policy, steps: Vec<Step>| Scenario {
        name,
        agent: AgentKind::Pi,
        policy,
        steps,
        files: vec![("a.txt", "apple\n"), ("b.txt", "banana\n")],
    };
    let allow = Step::AnswerAllUntilEnd(Reply::Allow);
    let mut skill = scenario("slash-command", Auto, {
        vec![
            Step::Send {
                input: 1,
                text: "/shout hello",
                catch_up: Some(CATCH_UP),
            },
            ended,
            send(2, "/mcp"),
            ended,
        ]
    });
    skill.files.push((
        ".agents/skills/shout/SKILL.md",
        "---\nname: shout\ndescription: Repeat the user's words in capital letters.\n---\n\n\
         Repeat the words in capital letters.\n",
    ));
    vec![
        scenario("plain", Auto, vec![send(1, "Say pong."), ended]),
        scenario("multi-tool", Auto, vec![send(1, "Read both files."), allow]),
        scenario(
            "approval",
            Ask,
            vec![
                send(1, "Create hello.txt."),
                Step::Until(Wait::Request),
                Step::Answer(Reply::Allow),
                ended,
            ],
        ),
        scenario(
            "denied",
            Ask,
            vec![
                send(1, "Create hello.txt."),
                Step::Until(Wait::Request),
                Step::Answer(Reply::Deny("Not now.")),
                ended,
            ],
        ),
        scenario(
            "plan",
            Plan,
            vec![
                send(1, "Plan hello.txt."),
                Step::Until(Wait::Request),
                Step::Answer(Reply::ApprovePlan),
                allow,
            ],
        ),
        scenario(
            "compaction",
            Auto,
            vec![send(1, "Remember kiwi."), ended, send(2, "/compact"), ended],
        ),
        skill,
        scenario(
            "resume",
            Auto,
            vec![
                send(1, "Remember kiwi."),
                ended,
                Step::Restart(Restart::Resume),
                send(2, "Which word?"),
                ended,
            ],
        ),
        scenario(
            "fork",
            Auto,
            vec![
                send(1, "Remember apple."),
                ended,
                send(2, "Remember pear."),
                ended,
                Step::Restart(Restart::ForkAfterTurn(1)),
                send(3, "Which words?"),
                ended,
            ],
        ),
        scenario(
            "policy-switch",
            Auto,
            vec![
                send(1, "Say ok."),
                ended,
                Step::SetPolicy(Plan),
                send(2, "Create notes.txt."),
                Step::AnswerAllUntilEnd(Reply::Deny("Not yet.")),
            ],
        ),
        scenario("live-output", FullAccess, vec![send(1, "Tick."), allow]),
        scenario("lockdown", Lockdown, vec![send(1, "Run ls."), ended]),
        // A tool Pi doesn't have, broken input, and a call after them.
        scenario("bad-calls", Auto, vec![send(1, "Go wrong."), allow]),
    ]
}

/// What Pi's model answers in a scenario, in order.
pub fn pi_script(name: &str) -> Vec<crate::scripted_model::Reply> {
    use crate::scripted_model::Reply;
    use serde_json::json;
    let write = |path: &str| Reply::call("write", json!({ "path": path, "content": "hi\n" }));
    let say = Reply::text;
    match name {
        "plain" => vec![say("pong")],
        "multi-tool" => vec![
            Reply::Calls(vec![
                ("read".into(), json!({ "path": "a.txt" })),
                ("bash".into(), json!({ "command": "cat b.txt" })),
            ]),
            say("An apple and a banana."),
        ],
        "approval" => vec![write("hello.txt"), say("Done.")],
        "denied" => vec![write("hello.txt"), say("Then I won't.")],
        "plan" => vec![
            say("1. Create hello.txt."),
            write("hello.txt"),
            say("Done."),
        ],
        "compaction" => vec![say("ok")],
        "slash-command" => vec![say("HELLO"), say("There is no such command.")],
        "resume" => vec![say("ok"), say("kiwi")],
        "fork" => vec![say("ok"), say("ok"), say("apple")],
        "policy-switch" => vec![say("ok"), write("notes.txt"), say("I would create it.")],
        "live-output" => vec![
            Reply::call(
                "bash",
                json!({ "command": "for i in 1 2 3; do echo tick $i; sleep 1; done" }),
            ),
            say("Done."),
        ],
        "lockdown" => vec![
            Reply::call("bash", json!({ "command": "ls" })),
            say("I have no shell."),
        ],
        "bad-calls" => vec![
            Reply::call("no_such_tool", json!({})),
            Reply::call("write", json!({ "content": 7 })),
            Reply::call("bash", json!("{\"command\": \"ls")),
            Reply::call("read", json!({ "path": "a.txt" })),
            say("An apple."),
        ],
        _ => vec![],
    }
}

pub fn find(agent: AgentKind, name: &str) -> Option<Scenario> {
    all()
        .into_iter()
        .find(|scenario| scenario.agent == agent && scenario.name == name)
}
