//! The MCP gateway (#123, `docs/features/agents.md`, "MCP gateway").
//!
//! One [`Gateway`] per peer serves every agent CLI it launches. Each CLI
//! gets one MCP entry, `aitvaras`, which starts the `aitvaras-mcp` helper;
//! the helper connects to the gateway's socket and presents its launch's
//! token. Everything behind it runs through the policy:
//!
//! - [`launch`]: per-launch tokens. A token binds the launch to its chat,
//!   project, agent and profile, and dies with its [`LaunchRegistration`].
//! - [`socket`]: the Unix socket only the user can open, and the handshake
//!   the helper sends first. A connection without a valid token gets
//!   nothing back.
//! - [`upstream`]: the user's stdio servers, started by the gateway in the
//!   project's folder with their secrets in the environment only.
//! - [`oauth`]: the browser sign-in for the user's HTTP servers, once per
//!   device, with its tokens in the OS secret store.
//! - The session per connection lists the servers that are on in the
//!   launch's project, namespaced `<server>__<tool>`, and runs every call
//!   through [`aitvaras_policy::Engine`] with the tool's mark as its risk
//!   level (D14). What a server returns is data for the agent (D19).
//! - `tools/list_changed` goes to every session when a server's tools or
//!   the settings change. For agents that don't refetch (Codex), two
//!   gateway tools, `find_tools` and `call_tool`, reach any current tool.
//! - [`own`]: Aitvaras's own tools, added with [`Gateway::add_tool`];
//!   [`devices`] and [`memory`] are.
//! - [`page`]: `aitvaras_open_page`, a public web page as text. Which
//!   addresses need the reviewer is in [`address`].
//! - [`search`]: `aitvaras_web_search`, with the service the user set up.
//! - [`ports`]: `run_with_ports`, one command with ports of this device,
//!   such as a dev server (D31).
//! - [`network`]: `run_with_hosts`, one command with hosts the sandbox
//!   doesn't reach, in a sandbox and a proxy of its own (D31).
//! - [`outside`]: `run_outside_sandbox`, one command outside Aitvaras's
//!   sandbox, which always asks (D31).

pub mod address;
pub mod devices;
mod gateway;
pub mod glyphs;
pub mod helper;
pub mod launch;
pub mod memory;
pub mod network;
pub mod oauth;
pub mod outside;
pub mod own;
pub mod page;
pub mod ports;
mod problem;
pub mod search;
pub mod secrets;
mod session;
mod signed_in;
pub mod socket;
mod steps;
pub mod title;
mod tool;
pub mod upstream;

pub use gateway::{ASK_WITHIN, Gateway, GatewayError, GatewayServer, LaunchConnection};
pub use launch::{CallReviewer, CallState, GatewayToken, LaunchContext, LaunchRegistration};
pub use oauth::{Prompt, SignInError, SignInOffer, SignInState};
pub use own::AitvarasTool;
pub use page::PageTool;
pub use search::{SearchTool, WebSearch};
pub use secrets::{McpSecrets, MemorySecrets, SecretWriteError};
pub use upstream::Timeouts;
pub use upstream::UpstreamError;

/// The definitions of Aitvaras's own tools that ask every time, so nothing
/// stored for them can let a call run.
pub fn tools_that_always_ask() -> impl Iterator<Item = aitvaras_model::ToolDefinition> {
    [outside::definition()]
        .into_iter()
        .chain(memory::trash_that_asks())
}

/// The tool that searches the current tools by name and description.
pub const FIND_TOOLS: &str = "find_tools";
/// The tool that calls any current tool by name, for agents that don't
/// refetch the tool list.
pub const CALL_TOOL: &str = "call_tool";

/// The longest tool name the gateway exposes. The CLIs see it as
/// `mcp__aitvaras__<name>` and cut names at 128 characters.
pub const MAX_TOOL_NAME: usize = 128 - "mcp__aitvaras__".len();
