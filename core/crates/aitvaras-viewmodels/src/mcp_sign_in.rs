//! Browser sign-ins to MCP servers (#123), as cards and Settings show them.
//!
//! Live state of the gateway, never stored and never sent to another
//! device: a waiting sign-in's address belongs to the browser of the person
//! in front of this one.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use aitvaras_mesh::DeviceId;
use aitvaras_model::{
    ChatId, ConnectProblem, InvocationId, Mode, Provenance, Risk, Tool, ToolDefinition, ToolError,
    ToolOutput, Trigger,
};
use aitvaras_policy::{CallResult, ToolCall};
use aitvaras_store::mcp::{McpServerRecord, get_mcp_server};
use aitvaras_store::proposals;
use aitvaras_tools::{Gateway, SignInState};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Core, CoreError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum McpSignInStatus {
    /// The server wants a sign-in, and this device never had one.
    Needed,
    /// It had one that no longer works.
    Again,
    /// The browser page is ready: show `host` large, open `url` on a tap.
    Waiting,
    Failed,
    SignedIn,
}

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct McpSignIn {
    pub server_id: String,
    pub status: McpSignInStatus,
    /// Whose page opens, for `Waiting`.
    pub host: Option<String>,
    pub url: Option<String>,
    /// Why it failed, in words for the user.
    pub problem: Option<String>,
}

impl fmt::Debug for McpSignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The address carries the sign-in's `state`.
        f.debug_struct("McpSignIn")
            .field("server_id", &self.server_id)
            .field("status", &self.status)
            .field("host", &self.host)
            .field("problem", &self.problem)
            .finish_non_exhaustive()
    }
}

impl McpSignIn {
    fn new(server: Uuid, state: &SignInState) -> Self {
        let (status, prompt, problem) = match state {
            SignInState::Needed { again: false } => (McpSignInStatus::Needed, None, None),
            SignInState::Needed { again: true } => (McpSignInStatus::Again, None, None),
            SignInState::Waiting(prompt) => (McpSignInStatus::Waiting, Some(prompt), None),
            SignInState::Failed(error) => (McpSignInStatus::Failed, None, Some(error.to_string())),
            SignInState::SignedIn => (McpSignInStatus::SignedIn, None, None),
        };
        McpSignIn {
            server_id: server.to_string(),
            status,
            host: prompt.map(|prompt| prompt.host.clone()),
            url: prompt.map(|prompt| prompt.url.clone()),
            problem,
        }
    }
}

/// Every server's sign-in, in a steady order.
pub(crate) fn views(states: &HashMap<Uuid, SignInState>) -> Vec<McpSignIn> {
    let mut views: Vec<_> = states
        .iter()
        .map(|(server, state)| McpSignIn::new(*server, state))
        .collect();
    views.sort_by(|a, b| a.server_id.cmp(&b.server_id));
    views
}

/// Gets all of them, first at once and then on every change.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait McpSignInsListener: Send + Sync {
    fn on_sign_ins(&self, sign_ins: Vec<McpSignIn>);
}

/// Starting a sign-in talks to the server and its sign-in service, and
/// signing out drops tokens: both pass the policy as the user's own action
/// and are in the activity log.
struct SignInAction {
    gateway: Arc<Gateway>,
    definition: ToolDefinition,
    server: McpServerRecord,
    out: bool,
}

impl fmt::Debug for SignInAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignInAction")
            .field("server", &self.server.id)
            .field("out", &self.out)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for SignInAction {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let result = if self.out {
            self.gateway.sign_out(self.server.id).await
        } else {
            self.gateway.sign_in(&self.server).await.map(|_| ())
        };
        result.map_err(|error| ToolError::Failed(error.to_string()))?;
        Ok(ToolOutput {
            summary: self.definition.title.clone(),
            detail: None,
        })
    }
}

pub(crate) async fn run(
    core: &Core,
    gateway: Arc<Gateway>,
    server: Uuid,
    out: bool,
) -> Result<(), CoreError> {
    let store = core.store().clone();
    let record =
        tokio::task::spawn_blocking(move || store.read(|conn| get_mcp_server(conn, server)))
            .await
            .map_err(|_| CoreError::not_found("server"))??
            .ok_or_else(|| CoreError::not_found("server"))?;
    let name = record.definition.name.clone();
    let (tool, title) = if out {
        ("mcp.sign_out", format!("Sign out of {name}"))
    } else {
        ("mcp.sign_in", format!("Sign in to {name}"))
    };
    let signed = gateway.clone();
    let action = Arc::new(SignInAction {
        gateway,
        definition: user_action(tool, &title),
        server: record,
        out,
    });
    run_for_user(core, action).await?;
    if !out {
        // The user may have removed it while its page was prepared.
        let store = core.store().clone();
        let found =
            tokio::task::spawn_blocking(move || store.read(|conn| get_mcp_server(conn, server)));
        if matches!(found.await, Ok(Ok(None))) {
            let _ = signed.sign_out(server).await;
            return Err(CoreError::not_found("server"));
        }
        // It can start now, wherever the user did that: a card that still
        // says why it couldn't would be wrong on every other device.
        core.store()
            .write(
                move |ctx| match proposals::waiting_for(ctx.conn(), server)? {
                    Some(waiting) => {
                        proposals::sign_in_is(ctx, waiting.id, server, ConnectProblem::SignInNeeded)
                    }
                    None => Ok(()),
                },
            )
            .await?;
    }
    Ok(())
}

/// What the user does to a server from the app's own controls.
pub(crate) fn user_action(name: &str, title: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        title: title.into(),
        description: title.into(),
        risk: Risk::ReversibleWrite,
        input_schema: json!({"type": "object"}),
        annotations: None,
        always_asks: false,
    }
}

/// Passes the policy as the user's own action and lands in the activity log.
pub(crate) async fn run_for_user(core: &Core, action: Arc<dyn Tool>) -> Result<(), CoreError> {
    run_for_user_on(core, action, None).await
}

/// `requested_by`: the device where the user did it, if another.
pub(crate) async fn run_for_user_on(
    core: &Core,
    action: Arc<dyn Tool>,
    requested_by: Option<&DeviceId>,
) -> Result<(), CoreError> {
    run_for_user_in(core, action, requested_by, None).await
}

/// `chat`: the one it is about, for the activity log.
pub(crate) async fn run_for_user_in(
    core: &Core,
    action: Arc<dyn Tool>,
    requested_by: Option<&DeviceId>,
    chat: Option<ChatId>,
) -> Result<(), CoreError> {
    let call = ToolCall {
        tool: action.definition().name.clone(),
        input: Value::Null,
        project: None,
        provenance: Provenance {
            chat,
            agent: None,
            input: requested_by.map(crate::core::asked_by),
            device: Some(core.store().device_hex()),
            trigger: Trigger::User,
        },
        chat_mode: false,
        mode: Mode::Auto,
    };
    let invocation = InvocationId::new(core.store().ids().as_ref());
    let invalid = |message: String| CoreError::Invalid { message };
    match core.engine().invoke_tool(invocation, action, call).await {
        Ok(CallResult::Succeeded(_)) => Ok(()),
        // The tool's own words, without the ones meant for an agent.
        Ok(CallResult::Failed(message)) => Err(invalid(message)),
        Ok(other) => Err(invalid(other.message_for_agent())),
        Err(error) => Err(invalid(error.to_string())),
    }
}
