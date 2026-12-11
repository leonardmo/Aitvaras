//! The reviewer's model: a one-shot run of the chat's own agent and model
//! (D33, as the maintainer decided), so a review goes only where the chat
//! already goes and a local chat's review stays local.
//!
//! Each prompt gets a fresh session launched with `one_shot` (no tools,
//! one answer), which is shut down afterwards. A tool request, a failed
//! turn or an exit without an answer is an error, and the reviewer blocks.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use aitvaras_agents::{Agent, AgentEvent, InputId, Role, SessionStart, TurnInput, TurnOutcome};
use async_trait::async_trait;

use crate::{AskError, Model};

/// Launches a fresh one-shot agent for one prompt. It must be the chat's
/// agent kind and model with `one_shot` set, no gateway, and an empty
/// folder of its own as the working folder: the prompt goes through the
/// agent's ordinary input, where `@path` mentions resolve against that
/// folder and Codex loads its `AGENTS.md`, and the reviewer must never
/// see project files (D33, D19).
pub type Launch = Box<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<Arc<dyn Agent>, AskError>> + Send>>
        + Send
        + Sync,
>;

/// [`Model`] over one-shot agent runs.
pub struct OneShot {
    launch: Launch,
}

impl std::fmt::Debug for OneShot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OneShot")
    }
}

impl OneShot {
    pub fn new(launch: Launch) -> Self {
        Self { launch }
    }
}

#[async_trait]
impl Model for OneShot {
    async fn ask(&self, prompt: String) -> Result<String, AskError> {
        let agent = ShutDown(Some((self.launch)().await?));
        let run = agent.0.as_ref().map(Arc::clone);
        let answer = match run {
            Some(run) => answer(run.as_ref(), prompt).await,
            None => Err(AskError("no agent".into())),
        };
        agent.now().await;
        answer
    }
}

/// Shuts the run's agent down however `ask` ends: also when the review's
/// timeout drops it mid-turn, so no CLI process is left behind.
struct ShutDown(Option<Arc<dyn Agent>>);

impl ShutDown {
    async fn now(mut self) {
        if let Some(agent) = self.0.take() {
            agent.shutdown().await;
        }
    }
}

impl Drop for ShutDown {
    fn drop(&mut self) {
        if let Some(agent) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move { agent.shutdown().await });
        }
    }
}

/// Runs one turn and returns the agent's final answer.
pub async fn answer(agent: &dyn Agent, prompt: String) -> Result<String, AskError> {
    let failed = |what: &str| AskError(what.to_owned());
    agent
        .start(SessionStart::New)
        .await
        .map_err(|e| AskError(format!("couldn't start: {e}")))?;
    agent
        .send(TurnInput::text(InputId(uuid::Uuid::new_v4()), prompt))
        .await
        .map_err(|e| AskError(format!("couldn't send: {e}")))?;
    let mut text = String::new();
    while let Some(event) = agent.next_event().await {
        match event {
            AgentEvent::Message {
                role: Role::Assistant,
                text: message,
                commentary: false,
                ..
            } => text = message,
            AgentEvent::Request { .. } | AgentEvent::ToolStarted { .. } => {
                return Err(failed("the reviewer's run asked to use a tool"));
            }
            AgentEvent::TurnEnded { outcome, .. } => {
                return match outcome {
                    TurnOutcome::Completed if !text.trim().is_empty() => Ok(text),
                    TurnOutcome::Completed => Err(failed("no answer")),
                    TurnOutcome::UsageLimit { .. } => Err(failed("usage limit reached")),
                    TurnOutcome::Interrupted => Err(failed("interrupted")),
                    TurnOutcome::Failed(kind) => Err(AskError(format!("failed: {kind:?}"))),
                };
            }
            AgentEvent::Exited { .. } => return Err(failed("the agent exited")),
            _ => {}
        }
    }
    Err(failed("the agent exited"))
}
