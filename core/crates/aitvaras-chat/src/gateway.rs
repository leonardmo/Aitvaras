//! The MCP gateway in chat launches (agents.md, "MCP gateway").
//!
//! Each launch gets a token and a socket of its own ([`ChatGateway::open`]);
//! both end when the returned connection drops. A launch the gateway can't
//! serve still starts, and the chat says what it's missing.

use std::path::PathBuf;
use std::sync::Arc;

use aitvaras_agents::launch::{self, GATEWAY_SERVER, LaunchSpec, LaunchToken, McpOrigin};
use aitvaras_agents::{AgentKind, McpServerInfo};
use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::restricted::Mark;
use aitvaras_tools::network::Commands;
use aitvaras_tools::{CallState, Gateway, LaunchConnection, LaunchContext};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::bridge::agent_name;
use crate::launcher::is_executable;

/// The stdio helper a CLI starts as its `aitvaras` MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Helper {
    pub program: PathBuf,
    /// What comes before `--socket`, such as `mcp` for `aitvarasd mcp`.
    pub args: Vec<String>,
}

/// The chat a launch is for, and what its tool calls run under.
#[derive(Clone, Debug)]
pub struct ChatLaunch {
    /// The user's instructions for the project; empty for none.
    pub instructions: String,
    /// Which of the CLI's accounts runs it ([`crate::Backend::account`]).
    pub account: Option<String>,
    pub edit_hook: Option<Arc<dyn aitvaras_agents::claude::EditHook>>,
    pub chat: ChatId,
    pub project: ProjectId,
    /// The chat's mode and running turn, which the chat service keeps
    /// current.
    pub state: watch::Receiver<CallState>,
    /// The only input this launch may name, independent of later turns.
    pub title_input: Option<String>,
    /// Hosts the user always allows in the project (D31).
    pub hosts: Vec<String>,
    /// The Auto reviewer for the launch's calls (D33).
    pub reviewer: Option<aitvaras_tools::CallReviewer>,
    /// The chat's model and effort; empty: the CLI's default (#282).
    pub model: String,
    pub effort: String,
    /// The turn it starts for was stopped. A launch that still waits for its
    /// model ends then: loading one can take minutes.
    pub stopped: CancellationToken,
    /// Whether its text may go to a cloud model.
    pub mark: Mark,
    /// It stands under another chat, so it gets no tool to start subchats.
    pub subchat: bool,
    /// The user started it, and not Aitvaras.
    pub user_started: bool,
}

impl ChatLaunch {
    /// Whether the chat can propose configuration changes (D16). A
    /// subchat's proposals reach the user through its parent (#595).
    pub(crate) fn proposes(&self) -> bool {
        self.user_started || self.subchat
    }
}

/// The gateway as chats use it.
#[derive(Debug)]
pub struct ChatGateway {
    gateway: Arc<Gateway>,
    /// Where the launches' sockets are.
    dir: PathBuf,
    helper: Helper,
}

impl ChatGateway {
    /// `dir` is made, private to the user, when the first launch needs it.
    pub fn new(gateway: Arc<Gateway>, dir: PathBuf, helper: Helper) -> Self {
        // Only tidying up; whatever stops it stops `open` too, which says so.
        let _ = aitvaras_tools::socket::prepare(&dir);
        ChatGateway {
            gateway,
            dir,
            helper,
        }
    }

    /// The program the CLI starts to reach the gateway.
    pub fn helper(&self) -> &std::path::Path {
        &self.helper.program
    }

    /// A token and a socket for the launch `spec` describes, and the spec's
    /// entry for them. `commands` is how the launch's `run_with_hosts` runs.
    /// `spec` must otherwise be final. The error says why
    /// in words for the chat.
    pub fn open(
        &self,
        spec: &LaunchSpec,
        kind: AgentKind,
        launch: &ChatLaunch,
        commands: Option<Commands>,
    ) -> Result<(launch::Gateway, LaunchConnection), String> {
        if !is_executable(&self.helper.program) {
            return Err("the aitvaras-mcp helper isn't installed".into());
        }
        let context = context(spec, kind, launch).with_commands(commands);
        let connection = self
            .gateway
            .open_launch(&self.dir, context)
            .map_err(|error| format!("the tool gateway didn't start ({error})"))?;
        let mut args = self.helper.args.clone();
        args.push("--socket".into());
        args.push(connection.socket().to_string_lossy().into_owned());
        let entry = launch::Gateway {
            helper: self.helper.program.clone(),
            args,
            token: LaunchToken::new(connection.registration().token().expose()),
        };
        Ok((entry, connection))
    }
}

/// What a chat's launch may do at the gateway.
fn context(spec: &LaunchSpec, kind: AgentKind, launch: &ChatLaunch) -> LaunchContext {
    LaunchContext::new(
        spec,
        agent_name(kind),
        Some(launch.chat),
        Some(launch.project),
        launch.state.clone(),
    )
    .with_title_input(launch.title_input.clone())
    .with_steps(spec.offers_steps(kind))
    .with_parent(launch.subchat)
    .with_proposals(launch.proposes())
    .with_reviewer(launch.reviewer.clone())
    // Pi has no reviewer, and D30's fallback knows only commands.
    .with_server_changes_asking(kind == AgentKind::Pi)
}

/// What the chat says when a launch runs without Aitvaras's tools.
pub(crate) fn missing_notice(reason: &str) -> String {
    format!("Aitvaras's tools aren't available in this chat: {reason}.")
}

/// Whether the CLI reports that it couldn't start the gateway's helper.
pub(crate) fn failed_to_connect(servers: &[McpServerInfo]) -> bool {
    servers.iter().any(|server| {
        server.name == GATEWAY_SERVER
            && server.origin == McpOrigin::Aitvaras
            && server.status.eq_ignore_ascii_case("failed")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `aitvaras-tools/tests/gateway.rs` shows what it changes.
    #[test]
    fn a_launch_gets_what_its_agent_needs() {
        let (_sender, state) = tokio::sync::watch::channel(aitvaras_tools::CallState {
            mode: aitvaras_model::Mode::Auto,
            turn: None,
        });
        let launch = ChatLaunch {
            instructions: String::new(),
            account: None,
            chat: aitvaras_model::ChatId(uuid::Uuid::from_u128(1)),
            project: aitvaras_model::ProjectId(uuid::Uuid::from_u128(2)),
            state,
            title_input: None,
            hosts: Vec::new(),
            reviewer: None,
            model: String::new(),
            effort: String::new(),
            stopped: CancellationToken::new(),
            edit_hook: None,
            mark: Default::default(),
            subchat: false,
            user_started: true,
        };
        let spec = LaunchSpec::new("/", launch::Profile::default_home("default"));
        for (kind, asks) in [
            (AgentKind::Pi, true),
            (AgentKind::Claude, false),
            (AgentKind::Codex, false),
        ] {
            assert_eq!(context(&spec, kind, &launch).server_changes_ask(), asks);
            let steps = kind != AgentKind::Codex;
            assert_eq!(context(&spec, kind, &launch).has_steps(), steps);
        }
        // Only a chat Aitvaras started, with no parent, can't propose.
        for (user_started, subchat, proposes) in [
            (true, false, true),
            (false, true, true),
            (true, true, true),
            (false, false, false),
        ] {
            let launch = ChatLaunch {
                user_started,
                subchat,
                ..launch.clone()
            };
            let context = context(&spec, AgentKind::Claude, &launch);
            assert_eq!(context.proposes(), proposes, "{user_started} {subchat}");
        }
        // The Aitvaras chat works on no task.
        let mut locked = spec;
        locked.policy = aitvaras_agents::PermissionPolicy::Lockdown;
        assert!(!context(&locked, AgentKind::Claude, &launch).has_steps());
    }
}
