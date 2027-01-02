//! One helper connection: the MCP server a CLI sees as `aitvaras`.

use std::sync::Arc;

use aitvaras_model::{RUN_WITH_PORTS_TOOL, RUNNING_SERVERS_TOOL};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, RequestMetaObject, ServerCapabilities, ServerConfig,
    Tool as McpTool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::gateway::Inner;
use crate::launch::{GivenUp, Launch};
use crate::network::{self, RunWithHosts};
use crate::outside::{self, RUN_OUTSIDE, Request, RunOutside};
use crate::own;
use crate::ports::{self, RunWithPorts};
use crate::steps::{self, SET_STEPS};
use crate::title::{self, SET_TITLE};
use crate::tool::{shorten, with_note};
use crate::{CALL_TOOL, FIND_TOOLS};

/// The most tools `find_tools` lists.
const FIND_LIMIT: usize = 50;

/// What an agent knows about these tools before it looks at one. Codex
/// shows its model only the first 250 or so characters until it searches
/// its tool list, so how to call a tool comes first. Each agent shows tools
/// under names of its own, so this never says what they look like there.
fn instructions(tools: &[&str]) -> String {
    format!(
        "Your tool list shows these tools under longer names: search it and copy the exact \
         name before the first call, never guess it. Tools of Aitvaras, the app you run in: \
         {}; and those of the user's MCP servers. Use {FIND_TOOLS} and {CALL_TOOL} only for a \
         tool added after this session started. Aitvaras's policy decides every call; a \
         blocked call says so.",
        tools.join(", ")
    )
}

/// The tool name in a `call_tool` request, as the model wrote it: `name` or
/// `tool`, after its `server` if it gave one.
fn wanted(arguments: &Map<String, Value>) -> Option<String> {
    let word = |key: &str| arguments.get(key).and_then(Value::as_str);
    let name = word("name").or(word("tool"))?;
    Some(match word("server") {
        Some(server) => format!("{server}__{name}"),
        None => name.to_owned(),
    })
}

/// Whether `written` is `name` with something in front, as agents do to
/// show which server a tool comes from.
fn ends_with_name(written: &str, name: &str) -> bool {
    written.strip_suffix(name).is_some_and(|front| {
        front.is_empty()
            || front.ends_with("__")
            || front.ends_with(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
    })
}

pub(crate) struct Session {
    gateway: Arc<Inner>,
    launch: Arc<Launch>,
    /// Cancelled when the agent's end of the connection closes.
    gone: CancellationToken,
}

impl Session {
    pub(crate) fn new(gateway: Arc<Inner>, launch: Arc<Launch>, gone: CancellationToken) -> Self {
        Self {
            gateway,
            launch,
            gone,
        }
    }

    /// The current tool a `call_tool` request means, found among the tools
    /// that exist rather than from any agent's naming. Only finds its name:
    /// the call still goes through the policy.
    async fn resolve(&self, written: &str) -> Option<String> {
        if self.gateway.entry(&self.launch, written).await.is_ok() {
            return Some(written.to_owned());
        }
        let found = self
            .gateway
            .catalog(&self.launch)
            .await
            .into_iter()
            .map(|entry| entry.definition.name.to_string())
            .filter(|name| ends_with_name(written, name))
            .max_by_key(String::len)?;
        // Naming one of the user's servers never reaches another one.
        let first = written.split_once("__").map_or("", |(first, _)| first);
        if found.split_once("__").map(|(server, _)| server) != Some(first)
            && self.gateway.has_server(&self.launch, first).await
        {
            return None;
        }
        Some(found)
    }

    async fn find(&self, arguments: Option<&Map<String, Value>>) -> CallToolResult {
        let query = arguments
            .and_then(|a| a.get("query"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_lowercase();
        let catalog = self.gateway.catalog(&self.launch).await;
        let lines: Vec<String> = catalog
            .iter()
            .filter(|e| {
                query.is_empty()
                    || e.definition.name.to_lowercase().contains(&query)
                    || e.definition.description.to_lowercase().contains(&query)
            })
            .take(FIND_LIMIT)
            .map(|e| {
                format!(
                    "{}: {}",
                    e.definition.name,
                    shorten(&e.definition.description, 200)
                )
            })
            .collect();
        let text = if lines.is_empty() {
            "No matching tools.".to_owned()
        } else {
            lines.join("\n")
        };
        CallToolResult::success(vec![ContentBlock::text(text)])
    }
}

impl Session {
    /// One command outside the sandbox, after the user approved it (the
    /// tool always asks). Refused for launches that never leave it.
    async fn run_outside(
        &self,
        arguments: Option<&Map<String, Value>>,
        cancelled: GivenUp,
    ) -> CallToolResult {
        if self.launch.context.unsandboxed() {
            // Not a success: the chat would show a command that never ran.
            return CallToolResult::error(vec![ContentBlock::text(outside::ALREADY_OUTSIDE)]);
        }
        if !self.launch.context.may_leave_sandbox() {
            return CallToolResult::error(vec![ContentBlock::text(
                "This chat can't run commands outside Aitvaras's sandbox.",
            )]);
        }
        let request = match Request::parse(arguments) {
            Ok(request) => request,
            Err(message) => return CallToolResult::error(vec![ContentBlock::text(message)]),
        };
        let tool = Arc::new(RunOutside::new(&self.launch.context.cwd, request));
        let taken = tool.clone();
        self.run_command(tool, || taken.take_result(), arguments, cancelled)
            .await
    }

    /// One command with access to the hosts it names (D31): the reviewer
    /// or the user decides, and only that command reaches them.
    async fn run_with_hosts(
        &self,
        arguments: Option<&Map<String, Value>>,
        cancelled: GivenUp,
    ) -> CallToolResult {
        let context = &self.launch.context;
        let Some(commands) = context.commands() else {
            return CallToolResult::error(vec![ContentBlock::text(
                "This chat can't open other hosts for a command.",
            )]);
        };
        // Read at each call: switched off, it holds at once.
        let web = self.gateway.web_access(context.chat).await;
        let mode = context.state.borrow().mode;
        let tool = match RunWithHosts::new(commands, &context.cwd, mode, web, arguments) {
            Ok(tool) => Arc::new(tool),
            Err(message) => return CallToolResult::error(vec![ContentBlock::text(message)]),
        };
        let taken = tool.clone();
        self.run_command(tool, || taken.take_result(), arguments, cancelled)
            .await
    }

    /// One command with ports of this device (D31), such as a dev server.
    async fn run_with_ports(
        &self,
        arguments: Option<&Map<String, Value>>,
        cancelled: GivenUp,
    ) -> CallToolResult {
        let context = &self.launch.context;
        let commands = context.commands();
        let Some(commands) = commands.filter(|_| aitvaras_sandbox::ports::SUPPORTED) else {
            return CallToolResult::error(vec![ContentBlock::text(
                "This chat can't open ports for a command.",
            )]);
        };
        let mode = context.state.borrow().mode;
        let ports = self.gateway.ports(&self.launch);
        let tool = match RunWithPorts::new(commands, &context.cwd, mode, ports, arguments) {
            Ok(tool) => Arc::new(tool),
            Err(message) => return CallToolResult::error(vec![ContentBlock::text(message)]),
        };
        let taken = tool.clone();
        self.run_command(tool, || taken.take_result(), arguments, cancelled)
            .await
    }

    /// Runs a command's tool through the policy; `result` is what the
    /// command printed, which only the agent gets.
    async fn run_command(
        &self,
        tool: Arc<dyn aitvaras_model::Tool>,
        result: impl Fn() -> Option<String>,
        arguments: Option<&Map<String, Value>>,
        cancelled: GivenUp,
    ) -> CallToolResult {
        let input = Value::Object(arguments.cloned().unwrap_or_default());
        let called = self
            .gateway
            .invoke(&self.launch, self.launch.calls(), tool, input, cancelled)
            .await;
        match called {
            Ok(aitvaras_policy::CallResult::Succeeded(output)) => {
                with_note(CallToolResult::success(vec![ContentBlock::text(
                    result().unwrap_or(output.summary),
                )]))
            }
            Ok(failed @ aitvaras_policy::CallResult::Failed(_)) => {
                let failed = failed.message_for_agent();
                match result() {
                    Some(printed) => {
                        with_note(CallToolResult::error(vec![ContentBlock::text(printed)]))
                    }
                    None => CallToolResult::error(vec![ContentBlock::text(failed)]),
                }
            }
            Ok(other) => CallToolResult::error(vec![ContentBlock::text(other.message_for_agent())]),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(format!(
                "Aitvaras couldn't run this command: {error}"
            ))]),
        }
    }
}

/// Claude Code's own id for the call, which its stream names too.
const CLAUDE_CALL: &str = "claudecode/toolUseId";

/// The agent's own id for a call, if the CLI sends one. It only ever finds a
/// call of the same launch ([`crate::launch::LaunchRegistration::gave_up`]).
fn agents_call(meta: &RequestMetaObject) -> Option<String> {
    let id = meta.get(CLAUDE_CALL)?.as_str()?;
    (id.len() <= 128).then(|| id.to_owned())
}

fn schema(value: Value) -> Arc<Map<String, Value>> {
    Arc::new(value.as_object().cloned().unwrap_or_default())
}

fn gateway_tools() -> [McpTool; 2] {
    let mut find = McpTool::default();
    find.name = FIND_TOOLS.into();
    find.description = Some(
        "Lists the current tools of the user's MCP servers whose name or description \
         contains the query (all tools without one)."
            .into(),
    );
    find.input_schema = schema(json!({
        "type": "object",
        "properties": { "query": { "type": "string" } }
    }));
    let mut read_only = ToolAnnotations::new();
    read_only.read_only_hint = Some(true);
    find.annotations = Some(read_only);

    let mut call = McpTool::default();
    call.name = CALL_TOOL.into();
    call.description = Some(
        "Calls a tool that isn't in your tool list, because it was added after this session \
         started. Takes `name`, as find_tools lists it, and `arguments`. The same policy applies as for a direct call."
            .into(),
    );
    call.input_schema = schema(json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "description": "The tool's full name, as find_tools lists it"
            },
            "arguments": { "type": "object" }
        },
        "required": ["name"]
    }));
    [find, call]
}

impl ServerHandler for Session {
    fn get_info(&self) -> ServerConfig {
        let own = self.gateway.own_tools(&self.launch);
        let mut names: Vec<&str> = own
            .iter()
            .map(|tool| tool.definition().name.as_ref())
            .collect();
        if self.launch.context.may_leave_sandbox() || self.launch.context.unsandboxed() {
            names.push(RUN_OUTSIDE);
        }
        if self.launch.context.commands().is_some() {
            names.push(network::RUN_WITH_HOSTS);
            if aitvaras_sandbox::ports::SUPPORTED {
                names.push(RUN_WITH_PORTS_TOOL);
                names.push(RUNNING_SERVERS_TOOL);
            }
        }
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
        )
        .with_server_info(Implementation::new("aitvaras", env!("CARGO_PKG_VERSION")))
        .with_instructions(instructions(&names))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        // As in `call_tool`: listing starts every MCP server of the project,
        // so an ended launch gets an error instead.
        if self.launch.ended.is_cancelled() {
            return Err(McpError::invalid_request("This launch has ended.", None));
        }
        let mut tools: Vec<McpTool> = self
            .gateway
            .catalog(&self.launch)
            .await
            .into_iter()
            .map(|entry| entry.exposed)
            .collect();
        tools.extend(gateway_tools());
        if self.launch.context.chat.is_some() && self.launch.context.title_input.is_some() {
            tools.push(title::exposed());
        }
        if self.launch.context.steps {
            tools.push(steps::exposed());
        }
        tools.extend(
            self.gateway
                .own_tools(&self.launch)
                .iter()
                .map(|tool| own::exposed(tool.definition())),
        );
        let outside = self.launch.context.unsandboxed();
        if outside || self.launch.context.may_leave_sandbox() {
            tools.push(outside::exposed(outside));
        }
        if self.launch.context.commands().is_some() {
            tools.push(network::exposed());
            if aitvaras_sandbox::ports::SUPPORTED {
                tools.extend(ports::exposed());
            }
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        // An ended launch's session closes on its own, but a call can arrive
        // first. Arriving after the launch ended, it gets nothing, not even an
        // MCP server started for it. (A launch that ends while a call is
        // already past this point is refused by the policy step.)
        if self.launch.ended.is_cancelled() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                aitvaras_policy::CallResult::Cancelled.message_for_agent(),
            )])
            .into());
        }
        let request_ended = context.ct.child_token();
        let _open = self
            .launch
            .open_call(agents_call(&context.meta), &request_ended);
        let cancelled = GivenUp::new(request_ended, self.gone.clone());
        let result = match request.name.as_ref() {
            FIND_TOOLS => self.find(request.arguments.as_ref()).await,
            SET_TITLE => {
                let input = request.arguments.map_or(Value::Null, Value::Object);
                self.gateway.set_title(&self.launch, input, cancelled).await
            }
            SET_STEPS if self.launch.context.steps => steps::answer(request.arguments),
            RUN_OUTSIDE => {
                self.run_outside(request.arguments.as_ref(), cancelled.clone())
                    .await
            }
            network::RUN_WITH_HOSTS => {
                self.run_with_hosts(request.arguments.as_ref(), cancelled.clone())
                    .await
            }
            RUN_WITH_PORTS_TOOL => {
                self.run_with_ports(request.arguments.as_ref(), cancelled.clone())
                    .await
            }
            RUNNING_SERVERS_TOOL => {
                let (runs, arguments) = (&self.launch.runs, request.arguments.as_ref());
                if let Some(stop) = ports::StopServer::new(runs, arguments)
                    && let Err(text) = self.gateway.stop_server(&self.launch, stop).await
                {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(text)]).into());
                }
                match ports::answer(runs, arguments) {
                    // What a server printed may be anyone's words (D19).
                    Ok(text) => with_note(CallToolResult::success(vec![ContentBlock::text(text)])),
                    Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
                }
            }
            CALL_TOOL => {
                let arguments = request.arguments.unwrap_or_default();
                let Some(written) = wanted(&arguments) else {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(
                        "`name` must be the full name of a tool, as find_tools lists it.",
                    )])
                    .into());
                };
                match self.resolve(&written).await {
                    Some(name) => {
                        let inner = match arguments.get("arguments") {
                            None | Some(Value::Null) => None,
                            Some(Value::Object(map)) => Some(map.clone()),
                            Some(_) => {
                                return Ok(CallToolResult::error(vec![ContentBlock::text(
                                    "`arguments` must be an object.",
                                )])
                                .into());
                            }
                        };
                        self.gateway
                            .call(&self.launch, &name, inner, cancelled.clone())
                            .await
                    }
                    // Aitvaras's own tools aren't found either.
                    None => CallToolResult::error(vec![ContentBlock::text(format!(
                        "No tool of the user's MCP servers is named {written:?}. Use \
                         {FIND_TOOLS} to see them. Call Aitvaras's own tools directly."
                    ))]),
                }
            }
            name => {
                let own = self
                    .gateway
                    .own_tools(&self.launch)
                    .into_iter()
                    .find(|tool| tool.definition().name == name);
                match own {
                    Some(tool) => {
                        self.gateway
                            .call_own(&self.launch, tool, request.arguments, cancelled.clone())
                            .await
                    }
                    None => {
                        self.gateway
                            .call(&self.launch, name, request.arguments, cancelled.clone())
                            .await
                    }
                }
            }
        };
        Ok(result.into())
    }
}
