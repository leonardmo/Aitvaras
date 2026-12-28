//! Updating this device's own copies of the agent CLIs (D37, agents.md,
//! "Aitvaras's own copies of the CLIs").
//!
//! The update is fixed code behind one policy tool, `agent.update`: it
//! takes a CLI's name and "newest" or "previous", nothing else, always
//! asks, and is not among the tools agents get.

use std::sync::{Arc, OnceLock};

use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_models::copies::{Cli, Copies, Step, Trial, UpdateError};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::ChatAgent;

/// The policy tool that updates a CLI's own copy.
pub const UPDATE_TOOL: &str = "agent.update";

/// How long a page waits for the source's newest version.
const LOOK_WITHIN: std::time::Duration = std::time::Duration::from_secs(4);

/// Which version of a CLI's own copy to make the one in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum UpdateTo {
    /// The official source's newest, downloaded, checked and tested first.
    Newest,
    /// The one from before the last update ("Go back").
    Previous,
}

/// Where a running update is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum UpdateStep {
    Download,
    Check,
    Starts,
    SignedIn,
    Models,
    Approval,
}

impl From<Step> for UpdateStep {
    fn from(step: Step) -> Self {
        match step {
            Step::Download => UpdateStep::Download,
            Step::Check => UpdateStep::Check,
            Step::Starts => UpdateStep::Starts,
            Step::SignedIn => UpdateStep::SignedIn,
            Step::Models => UpdateStep::Models,
            Step::Approval => UpdateStep::Approval,
        }
    }
}

/// One CLI's own copy on a device, for its settings page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AgentCopy {
    pub agent: ChatAgent,
    /// The version of the own copy chats use; `None`: the CLI the user
    /// installed, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// What "Go back" would switch to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// The official source's newest version, as last asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newest: Option<String>,
    /// The running update's step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<UpdateStep>,
    /// Why the last update changed nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// Why Aitvaras keeps no own copy of this CLI here. Nothing else is
    /// set then, and no update is offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_offered: Option<String>,
    /// `failed` is about going back, not about an update.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub back_failed: bool,
    /// How many CLIs still run another version than the own copy in use.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = 0))]
    pub others: u32,
    /// The source didn't answer when it was last asked.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub unanswered: bool,
}

/// Resolves when a copy's state changed; never where there are none.
pub(crate) async fn changed(copies: &mut Option<tokio::sync::watch::Receiver<u64>>) {
    if let Some(copies) = copies
        && copies.changed().await.is_ok()
    {
        return;
    }
    std::future::pending().await
}

pub(crate) fn cli_of(agent: ChatAgent) -> Option<Cli> {
    match agent {
        ChatAgent::ClaudeCode => Some(Cli::Claude),
        ChatAgent::Codex => Some(Cli::Codex),
        ChatAgent::Pi => None,
    }
}

fn agent_of(cli: Cli) -> ChatAgent {
    match cli {
        Cli::Claude => ChatAgent::ClaudeCode,
        Cli::Codex => ChatAgent::Codex,
    }
}

/// This device's copies and how a new one is tested.
pub struct Updates {
    copies: Arc<Copies>,
    /// Set once the launcher exists; without it nothing is updated.
    trial: OnceLock<Arc<dyn Trial>>,
    /// Told once chats use another version.
    switched: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for Updates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Updates").finish_non_exhaustive()
    }
}

impl Updates {
    pub(crate) fn new(copies: Arc<Copies>) -> Arc<Self> {
        Arc::new(Updates {
            copies,
            trial: OnceLock::new(),
            switched: OnceLock::new(),
        })
    }

    pub(crate) fn tested_by(&self, trial: Arc<dyn Trial>) {
        let _ = self.trial.set(trial);
    }

    pub(crate) fn then(&self, switched: impl Fn() + Send + Sync + 'static) {
        let _ = self.switched.set(Box::new(switched));
    }

    pub(crate) fn copies(&self) -> &Arc<Copies> {
        &self.copies
    }

    /// Every CLI's copy. With `look`, the source is asked for its newest
    /// version first, at most once a day.
    pub(crate) async fn list(&self, look: bool) -> Vec<AgentCopy> {
        let mut list = Vec::new();
        for cli in Cli::ALL {
            if look {
                // What it can't tell, or not soon, stays as it was: the
                // page shows what is known, and a paired device's request
                // is answered in time.
                // The look itself goes on, so a slow source's answer is
                // there the next time.
                let copies = Arc::clone(&self.copies);
                let look = tokio::spawn(async move {
                    let _ = copies.newest(cli, false).await;
                });
                let _ = tokio::time::timeout(LOOK_WITHIN, look).await;
            }
            let state = self.copies.state(cli);
            list.push(AgentCopy {
                agent: agent_of(cli),
                current: state.current.map(|version| version.to_string()),
                previous: state.previous.map(|version| version.to_string()),
                newest: state.newest.map(|version| version.to_string()),
                step: state.running.map(UpdateStep::from),
                failed: state.failed,
                back_failed: state.back_failed,
                not_offered: state.not_offered,
                others: state.others,
                unanswered: state.unanswered,
            });
        }
        list
    }

    async fn run(&self, cli: Cli, to: UpdateTo) -> Result<String, UpdateError> {
        let Some(trial) = self.trial.get() else {
            return Err(UpdateError::NotOffered(
                "Agents are off on this device.".to_owned(),
            ));
        };
        let version = match to {
            UpdateTo::Newest => self.copies.update(cli, trial.as_ref()).await?,
            UpdateTo::Previous => self.copies.go_back(cli, trial.as_ref()).await?,
        };
        if let Some(switched) = self.switched.get() {
            switched();
        }
        Ok(format!(
            "{} is version {version} now. Chats use it from their next message.",
            cli.title()
        ))
    }
}

/// `agent.update`: after the card is approved, downloads, checks and tests
/// the CLI's newest version and switches to it, or goes back.
#[derive(Debug)]
pub struct UpdateTool {
    updates: Option<Arc<Updates>>,
    definition: ToolDefinition,
}

impl UpdateTool {
    pub(crate) fn new(updates: Option<Arc<Updates>>) -> Arc<Self> {
        Arc::new(UpdateTool {
            updates,
            definition: ToolDefinition {
                name: UPDATE_TOOL.to_owned(),
                title: "Update an agent CLI".to_owned(),
                description: "Downloads the CLI's newest version from its official source into \
                              Aitvaras's own folder on this device, checks that it is genuine, \
                              tests it, and then uses it for chats. The CLI the user installed \
                              stays as it is."
                    .to_owned(),
                risk: Risk::Confirmable,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "cli": {"enum": ["claude", "codex"]},
                        "to": {"enum": ["newest", "previous"]}
                    },
                    "required": ["cli", "to"],
                    "additionalProperties": false
                }),
                annotations: None,
                // Only the user decides, each time: no grant covers it.
                always_asks: true,
            },
        })
    }
}

/// All the tool takes: no address, no version, no path.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateInput {
    cli: String,
    to: UpdateTo,
}

impl UpdateInput {
    fn read(input: &serde_json::Value) -> Option<(Cli, UpdateTo)> {
        let input: UpdateInput = serde_json::from_value(input.clone()).ok()?;
        let cli = Cli::ALL.into_iter().find(|cli| cli.name() == input.cli)?;
        Some((cli, input.to))
    }
}

/// What a card's call, as the card shows it, asks for.
pub(crate) fn asked(detail: &str) -> Option<(ChatAgent, UpdateTo)> {
    let (cli, to) = UpdateInput::read(&serde_json::from_str(detail).ok()?)?;
    Some((agent_of(cli), to))
}

pub(crate) fn input(cli: Cli, to: UpdateTo) -> serde_json::Value {
    serde_json::json!({ "cli": cli.name(), "to": to })
}

#[async_trait]
impl Tool for UpdateTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        match UpdateInput::read(input) {
            Some((cli, UpdateTo::Newest)) => {
                format!(
                    "Update {} on this device to its newest version",
                    cli.title()
                )
            }
            Some((cli, UpdateTo::Previous)) => {
                format!(
                    "Go back to the previous version of {} on this device",
                    cli.title()
                )
            }
            None => "Update an agent CLI on this device".to_owned(),
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let (cli, to) = UpdateInput::read(&input)
            .ok_or_else(|| ToolError::InvalidInput("a CLI and newest or previous".to_owned()))?;
        let Some(updates) = &self.updates else {
            return Err(ToolError::Failed(
                "This device keeps no copies of its own.".to_owned(),
            ));
        };
        let summary = updates
            .run(cli, to)
            .await
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card's call names a CLI and one of two words. Anything more,
    /// such as an address, a version or a path, is no call at all.
    #[test]
    fn the_tool_takes_a_cli_and_one_of_two_words_only() {
        let read = |text: &str| UpdateInput::read(&serde_json::from_str(text).unwrap());
        assert_eq!(
            read(r#"{"cli":"claude","to":"newest"}"#),
            Some((Cli::Claude, UpdateTo::Newest))
        );
        assert_eq!(
            read(r#"{"cli":"codex","to":"previous"}"#),
            Some((Cli::Codex, UpdateTo::Previous))
        );
        assert_eq!(
            read(&input(Cli::Claude, UpdateTo::Previous).to_string()).map(|i| i.1),
            Some(UpdateTo::Previous)
        );
        for hostile in [
            r#"{"cli":"claude","to":"newest","from":"https://evil.invalid"}"#,
            r#"{"cli":"claude","to":"newest","version":"0.0.1"}"#,
            r#"{"cli":"claude","to":"0.0.1"}"#,
            r#"{"cli":"../../bin/sh","to":"newest"}"#,
            r#"{"cli":"Claude","to":"newest"}"#,
            r#"{"cli":"pi","to":"newest"}"#,
            r#"{"cli":["claude"],"to":"newest"}"#,
            r#"{"cli":"claude"}"#,
            r#"{}"#,
            r#""claude""#,
        ] {
            assert_eq!(read(hostile), None, "{hostile}");
        }
    }

    #[tokio::test]
    async fn a_device_without_copies_updates_nothing() {
        let tool = UpdateTool::new(None);
        assert!(tool.definition().always_asks);
        assert_eq!(tool.definition().risk, Risk::Confirmable);
        let failed = tool.run(input(Cli::Claude, UpdateTo::Newest)).await;
        assert!(matches!(failed, Err(ToolError::Failed(_))));
        let invalid = tool
            .run(serde_json::json!({"cli": "claude", "to": "9.9.9"}))
            .await;
        assert!(matches!(invalid, Err(ToolError::InvalidInput(_))));
    }
}
