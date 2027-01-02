//! The shared vocabulary of the core (docs/ARCHITECTURE.md).
//!
//! Plain data and traits only: no storage, no I/O, no async runtime. Every
//! other core crate depends on this one, never the other way round.
//!
//! - [`id`]: UUIDv7 identifiers, one newtype per kind (D10).
//! - [`risk`]: the three risk levels every side effect is judged by (D14).
//! - [`mode`]: Ask / Auto / Full access, the same everywhere (D14).
//! - [`provenance`]: who and what caused an action.
//! - [`tool`]: typed tools with a risk level and a definition hash (D17).
//! - [`capability`]: what the app implements for the core, such as
//!   notifications (D5).
//! - [`record`]: projects, grants, approval cards and activity entries.
//! - [`usage`]: subscription usage limits.
//! - [`warning`]: fixed warnings about commands agents run (D30).
//! - [`mcp`]: MCP server definitions the user set up (#123).
//! - [`model_server`]: addresses of the model servers the user runs.
//! - [`search`]: the web search services a user can set up.
//! - [`settings`]: the settings registry, one list of every setting (D16).
//! - [`suggested`]: the next messages an agent suggests to the user.

pub mod allowed;
pub mod attachment;
pub mod capability;
pub mod conversation;
pub mod handed;
mod hosts;
pub mod id;
pub mod mcp;
pub mod mode;
pub mod model_server;
pub mod provenance;
pub mod record;
pub mod risk;
pub mod search;
pub mod server_grants;
pub mod settings;
pub mod suggested;
mod text;
pub mod tool;
pub mod usage;
pub mod warning;

pub use allowed::AllowedCommand;
pub use capability::{NoNotifier, Notification, NotificationKind, Notifier};
pub use hosts::{HOST_GRANT, granted_hosts, host_grant};
pub use id::{ActivityId, CardId, ChatId, IdSource, InvocationId, ProjectId, RandomIds};
pub use mcp::{
    ConnectProblem, MAX_SERVER_TOOLS, McpServerDefinition, McpTransport, Setting, SettingValue,
    StoredMark, same_host,
};
pub use mode::Mode;
pub use provenance::{Provenance, Trigger};
pub use record::{
    ActivityEntry, ApprovalCard, ApprovalScope, CardState, DecidedBy, Grant, MirrorSetting,
    NO_REVIEWER, Outcome, Project, ProjectCode, ProjectSettings, RunsOn, StorageMode,
    TOO_LONG_TO_REVIEW,
};
pub use risk::Risk;
pub use server_grants::ServerGrant;
pub use text::hides;
pub use tool::{
    ASK_REPOSITORY_TOOL, ASK_SERVER_TOOL, CONFIGURATION_PROPOSAL_TOOL, DefinitionHash, FixedCall,
    GIT_FETCH_TOOL, GIT_PUSH_TOOL, GITHUB_POST_TOOL, GITHUB_TOOL, MEMORY_TOOLS, MemoryEffect,
    MemoryReceipt, OPEN_PAGE_TOOL, READ_SETTINGS_TOOL, RESULT_NOTE, RUN_WITH_HOSTS_TOOL,
    RUN_WITH_PORTS_TOOL, RUNNING_SERVERS_TOOL, SEND_FILE_TOOL, SERVER_TOOL, Screening, Tool,
    ToolDefinition, ToolError, ToolOutput, WEB_SEARCH_TOOL, history_call,
    is_configuration_proposal_call, is_memory_call, is_memory_write, is_open_page,
    is_run_with_hosts, is_run_with_ports, is_running_servers, is_web_search, own_tool_name,
    server_tool,
};
pub use usage::{FIVE_HOURS, MOST_LIMITS, UsageLimit, UsageLimits, WEEK, names_model, plain_name};
pub use warning::{CommandWarning, Computer};
