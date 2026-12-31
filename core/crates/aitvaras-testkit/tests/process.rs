//! The adapters over a real child process (`aitvaras-replay`): a clean turn,
//! a crash mid-turn, garbage output and a frame the CLI didn't expect.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::claude::ClaudeAdapter;
use aitvaras_agents::{
    Agent, AgentEvent, FailureKind, ProcessSpec, ProcessTransport, SessionStart, TurnInput,
    TurnOutcome,
};
use aitvaras_testkit::fixture::fixtures_dir;
use aitvaras_testkit::scenario::{PROJECT, input_id};

fn stub(extra: &[&str]) -> Arc<ProcessTransport> {
    aitvaras_sandbox::set_test_helper(std::path::Path::new(env!(
        "CARGO_BIN_EXE_aitvaras-testkit-sandbox-helper"
    )));
    let mut args = vec![
        fixtures_dir()
            .join("claude/minimal.jsonl")
            .to_string_lossy()
            .into_owned(),
    ];
    args.extend(extra.iter().map(|arg| (*arg).to_owned()));
    let spec = ProcessSpec {
        program: PathBuf::from(env!("CARGO_BIN_EXE_aitvaras-replay")),
        args,
        cwd: std::env::temp_dir(),
        env: Vec::new(),
        sandbox: None,
        pi: None,
        model: None,
    };
    Arc::new(ProcessTransport::spawn(&spec).expect("spawn the stub"))
}

async fn events_until_exit(agent: &ClaudeAdapter) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_secs(20), agent.next_event()).await
    {
        let done = matches!(event, AgentEvent::Exited { .. });
        events.push(event);
        if done {
            break;
        }
    }
    events
}

fn turn_end(events: &[AgentEvent]) -> Option<&TurnOutcome> {
    events.iter().find_map(|event| match event {
        AgentEvent::TurnEnded { outcome, .. } => Some(outcome),
        _ => None,
    })
}

#[tokio::test]
async fn clean_turn_over_a_process() {
    let transport = stub(&[]);
    let agent = ClaudeAdapter::new(transport.clone(), PROJECT, None);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(
            input_id(1),
            "Reply with the single word: pong.",
        ))
        .await
        .unwrap();
    let mut events = Vec::new();
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_secs(20), agent.next_event()).await
    {
        let done = matches!(event, AgentEvent::TurnEnded { .. });
        events.push(event);
        if done {
            break;
        }
    }
    assert_eq!(turn_end(&events), Some(&TurnOutcome::Completed));
    agent.shutdown().await;
    assert!(matches!(
        events_until_exit(&agent).await.last(),
        Some(AgentEvent::Exited { failure: None })
    ));
}

#[tokio::test]
async fn crash_mid_turn_ends_the_turn_and_the_session() {
    // Exits after the init response and the system/init line.
    let agent = ClaudeAdapter::new(
        stub(&["--exit-after", "2", "--exit-code", "9"]),
        PROJECT,
        None,
    );
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(
            input_id(1),
            "Reply with the single word: pong.",
        ))
        .await
        .unwrap();
    let events = events_until_exit(&agent).await;
    assert_eq!(
        turn_end(&events),
        Some(&TurnOutcome::Failed(FailureKind::Crashed))
    );
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Exited {
            failure: Some(FailureKind::Crashed)
        })
    ));
    assert!(agent.next_event().await.is_none());
}

#[tokio::test]
async fn garbage_lines_are_skipped() {
    let agent = ClaudeAdapter::new(stub(&["--garbage"]), PROJECT, None);
    agent.start(SessionStart::New).await.unwrap();
    agent
        .send(TurnInput::text(
            input_id(1),
            "Reply with the single word: pong.",
        ))
        .await
        .unwrap();
    let mut outcome = None;
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_secs(20), agent.next_event()).await
    {
        if let AgentEvent::TurnEnded { outcome: o, .. } = event {
            outcome = Some(o);
            break;
        }
    }
    assert_eq!(outcome, Some(TurnOutcome::Completed));
    agent.shutdown().await;
}

#[tokio::test]
async fn unexpected_frame_ends_the_session() {
    let agent = ClaudeAdapter::new(stub(&[]), PROJECT, None);
    agent.start(SessionStart::New).await.unwrap();
    // The recording expects different text: the stub exits with code 3.
    agent
        .send(TurnInput::text(input_id(1), "Something else."))
        .await
        .unwrap();
    let events = events_until_exit(&agent).await;
    assert_eq!(
        turn_end(&events),
        Some(&TurnOutcome::Failed(FailureKind::Crashed))
    );
}

#[tokio::test]
async fn missing_cli_fails_to_spawn() {
    let spec = ProcessSpec {
        program: PathBuf::from("/nonexistent/claude"),
        args: vec![],
        cwd: std::env::temp_dir(),
        env: vec![],
        sandbox: None,
        pi: None,
        model: None,
    };
    assert!(ProcessTransport::spawn(&spec).is_err());
}
