//! The user's MCP servers as the gateway reaches them. A stdio server is
//! started by the gateway, once per server and project folder, with a
//! cleared environment: the basics plus the server's own settings, secrets
//! included. Nothing else from Aitvaras's environment reaches it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::Duration;

use aitvaras_model::{McpServerDefinition, McpTransport, SettingValue};
use aitvaras_store::mcp::McpServerRecord;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
    ProtocolVersion, Tool as McpTool,
};
use rmcp::service::{NotificationContext, RunningService};
use rmcp::transport::TokioChildProcess;
use rmcp::{ClientHandler, RoleClient, ServiceExt};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::MAX_TOOL_NAME;
use crate::secrets::McpSecrets;

/// Variables a stdio server inherits from Aitvaras's own environment, as
/// for agent CLIs. Anything else, including API keys, is dropped.
const INHERITED: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "TERM", "TZ",
];

/// How long a server may take for each step before the gateway gives up
/// on it. A server that stalls never holds up another server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// Starting and answering the handshake.
    pub start: Duration,
    /// Answering `tools/list` (all pages).
    pub list: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            start: Duration::from_secs(30),
            list: Duration::from_secs(30),
        }
    }
}

/// The most tool-list pages read from one server.
const MAX_PAGES: usize = 20;

/// Which running server: one per server and project folder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) server: Uuid,
    pub(crate) cwd: PathBuf,
}

/// Sent when a server says its tools changed.
pub(crate) type ChangeSender = mpsc::UnboundedSender<Key>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UpstreamError {
    #[error("HTTP servers aren't supported by the gateway yet")]
    HttpNotSupported,
    #[error("the setting {0:?} needs its secret, which isn't entered yet")]
    MissingSecret(String),
    #[error("the server couldn't start: {0}")]
    Start(String),
    #[error("the server didn't answer in time")]
    Timeout,
    #[error("the server stopped")]
    Closed,
    #[error("{0}")]
    Call(String),
}

/// One running server.
pub(crate) struct Upstream {
    pub(crate) name: String,
    definition: McpServerDefinition,
    /// SHA-256 over the secret values it was started with: a rotated
    /// secret starts the server again.
    secrets: [u8; 32],
    list_timeout: Duration,
    service: RunningService<RoleClient, Client>,
    tools: RwLock<Vec<McpTool>>,
}

impl std::fmt::Debug for Upstream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Upstream")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Upstream {
    pub(crate) fn tools(&self) -> Vec<McpTool> {
        self.tools.read().map(|t| t.clone()).unwrap_or_default()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.service.is_closed()
    }

    /// Fetches the tool list again. Tools whose namespaced name the CLIs
    /// can't take are left out.
    pub(crate) async fn refetch(&self) -> Result<Vec<McpTool>, UpstreamError> {
        let list = tokio::time::timeout(
            self.list_timeout,
            self.service.peer().list_all_tools_with_max_pages(MAX_PAGES),
        )
        .await
        .map_err(|_| UpstreamError::Timeout)?
        .map_err(|error| UpstreamError::Call(error.to_string()))?;
        let tools: Vec<McpTool> = list
            .items
            .into_iter()
            .filter(|tool| exposable(&self.name, &tool.name))
            .collect();
        if let Ok(mut current) = self.tools.write() {
            current.clone_from(&tools);
        }
        Ok(tools)
    }

    pub(crate) async fn call(
        &self,
        tool: &str,
        arguments: Option<serde_json::Map<String, serde_json::Value>>,
    ) -> Result<CallToolResult, UpstreamError> {
        if self.service.is_closed() {
            return Err(UpstreamError::Closed);
        }
        let mut params = CallToolRequestParams::new(tool.to_owned());
        if let Some(arguments) = arguments {
            params = params.with_arguments(arguments);
        }
        self.service
            .peer()
            .call_tool(params)
            .await
            .map_err(|error| UpstreamError::Call(error.to_string()))
    }
}

/// Whether `<server>__<tool>` is a name every CLI takes.
pub(crate) fn exposable(server: &str, tool: &str) -> bool {
    !tool.is_empty()
        && server.len() + 2 + tool.len() <= MAX_TOOL_NAME
        && tool
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

type Slot = Arc<Mutex<Option<Arc<Upstream>>>>;

/// The running servers of one gateway. Each server and folder has its own
/// slot, locked only while that server starts, so a slow or stalled server
/// never holds up another.
#[derive(Default)]
pub(crate) struct Upstreams {
    slots: StdMutex<HashMap<Key, Slot>>,
    timeouts: Timeouts,
}

impl Upstreams {
    pub(crate) fn new(timeouts: Timeouts) -> Self {
        Self {
            slots: StdMutex::default(),
            timeouts,
        }
    }

    fn slot(&self, key: &Key) -> Slot {
        self.lock_slots().entry(key.clone()).or_default().clone()
    }

    fn lock_slots(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Slot>> {
        self.slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The running server for `record` in `cwd`, started if needed. A server
    /// whose definition or secrets changed, or that stopped, is started
    /// again.
    pub(crate) async fn get(
        &self,
        record: &McpServerRecord,
        cwd: &Path,
        secrets: &dyn McpSecrets,
        changes: &ChangeSender,
    ) -> Result<Arc<Upstream>, UpstreamError> {
        let key = Key {
            server: record.id,
            cwd: cwd.to_owned(),
        };
        let environment = environment(record, secrets)?;
        let slot = self.slot(&key);
        // Held while this one server starts, so it isn't started twice.
        let mut current = slot.lock().await;
        if let Some(upstream) = current.as_ref()
            && upstream.definition == record.definition
            && upstream.secrets == environment.digest
            && !upstream.is_closed()
        {
            return Ok(upstream.clone());
        }
        if let Some(old) = current.take() {
            old.service.cancellation_token().cancel();
        }
        let upstream =
            Arc::new(start(record, &key, environment, self.timeouts, changes.clone()).await?);
        if let Err(error) = upstream.refetch().await {
            upstream.service.cancellation_token().cancel();
            return Err(error);
        }
        *current = Some(upstream.clone());
        Ok(upstream)
    }

    pub(crate) async fn find(&self, key: &Key) -> Option<Arc<Upstream>> {
        let slot = self.lock_slots().get(key).cloned()?;
        let current = slot.lock().await;
        current.clone()
    }

    /// Stops servers that aren't defined any more or whose definition
    /// changed; they start again with the new one when next needed. A
    /// server that's starting right now is checked when it's next used.
    pub(crate) fn retain(&self, live: &[McpServerRecord]) {
        self.lock_slots().retain(|key, slot| {
            let Ok(mut current) = slot.try_lock() else {
                return true;
            };
            let keep = current.as_ref().is_some_and(|upstream| {
                live.iter()
                    .any(|r| r.id == key.server && r.definition == upstream.definition)
            });
            if !keep && let Some(old) = current.take() {
                old.service.cancellation_token().cancel();
            }
            keep
        });
    }
}

/// A server's environment settings with their secrets filled in.
struct Environment {
    vars: Vec<(String, Zeroizing<String>)>,
    digest: [u8; 32],
}

fn environment(
    record: &McpServerRecord,
    secrets: &dyn McpSecrets,
) -> Result<Environment, UpstreamError> {
    let McpTransport::Stdio { env, .. } = &record.definition.transport else {
        return Err(UpstreamError::HttpNotSupported);
    };
    let mut vars = Vec::new();
    let mut digest = Sha256::new();
    for setting in env {
        let value = match &setting.value {
            SettingValue::Plain(value) => Zeroizing::new(value.clone()),
            SettingValue::Secret => {
                let value = secrets
                    .get(record.id, &setting.name)
                    .ok_or_else(|| UpstreamError::MissingSecret(setting.name.clone()))?;
                digest.update(setting.name.as_bytes());
                digest.update([0]);
                digest.update(value.as_bytes());
                digest.update([0]);
                value
            }
        };
        vars.push((setting.name.clone(), value));
    }
    Ok(Environment {
        vars,
        digest: digest.finalize().into(),
    })
}

async fn start(
    record: &McpServerRecord,
    key: &Key,
    environment: Environment,
    timeouts: Timeouts,
    changes: ChangeSender,
) -> Result<Upstream, UpstreamError> {
    let McpTransport::Stdio { command, args, .. } = &record.definition.transport else {
        return Err(UpstreamError::HttpNotSupported);
    };
    let mut cmd = tokio::process::Command::new(command);
    cmd.args(args).current_dir(&key.cwd).env_clear();
    for (name, value) in std::env::vars() {
        if INHERITED.contains(&name.as_str()) || name.starts_with("LC_") {
            cmd.env(name, value);
        }
    }
    for (name, value) in &environment.vars {
        cmd.env(name, value.as_str());
    }
    let (transport, _) = TokioChildProcess::builder(cmd)
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| UpstreamError::Start(error.to_string()))?;
    let client = Client {
        key: key.clone(),
        changes,
    };
    let service = tokio::time::timeout(timeouts.start, client.serve(transport))
        .await
        .map_err(|_| UpstreamError::Timeout)?
        .map_err(|error| UpstreamError::Start(error.to_string()))?;
    Ok(Upstream {
        name: record.definition.name.clone(),
        definition: record.definition.clone(),
        secrets: environment.digest,
        list_timeout: timeouts.list,
        service,
        tools: RwLock::new(Vec::new()),
    })
}

/// The gateway's side of one server connection.
#[derive(Debug, Clone)]
pub(crate) struct Client {
    key: Key,
    changes: ChangeSender,
}

impl ClientHandler for Client {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("aitvaras", env!("CARGO_PKG_VERSION")),
        )
        .with_protocol_version(ProtocolVersion::LATEST_WITH_INITIALIZE)
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        let _ = self.changes.send(self.key.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_every_cli_takes() {
        assert!(exposable("tracker", "search_issues"));
        assert!(exposable("tracker", "get-item2"));
        for bad in ["", "has space", "dots.in.name", "slash/x", "ü"] {
            assert!(!exposable("tracker", bad), "{bad}");
        }
        let longest = "x".repeat(MAX_TOOL_NAME - "tracker__".len());
        assert!(exposable("tracker", &longest));
        assert!(!exposable("tracker", &format!("{longest}x")));
    }
}
