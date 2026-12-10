//! One helper connection: the MCP server a CLI sees as `aitvaras`.

use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool as McpTool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde_json::{Map, Value, json};

use crate::gateway::Inner;
use crate::launch::Launch;
use crate::outside::{self, RUN_OUTSIDE, Request, RunOutside};
use crate::own;
use crate::tool::shorten;
use crate::{CALL_TOOL, FIND_TOOLS};

/// The most tools `find_tools` lists.
const FIND_LIMIT: usize = 50;

/// What an agent knows about these tools before it looks at one. Codex
/// shows its model only the first 250 or so characters until it searches
/// its tool list, so how to call a tool comes first.
fn instructions(tools: &[&str]) -> String {
    format!(
        "Aitvaras (the app you run in) and the user's MCP servers. Search your tool list for \
         the exact name (mcp__aitvaras__...) before the first call; never guess it. Tools: {}, \
         and the servers'. Use {FIND_TOOLS} and {CALL_TOOL} only for a tool added after this \
         session started. Aitvaras's policy decides every call; a blocked call says so.",
        tools.join(", ")
    )
}

/// The tool a `call_tool` request means: its `name`, also in the ways
/// models write it, with the agent's own prefix or split into `server` and
/// `tool`. `taken`: one of the user's servers has the gateway's name, which
/// then means that server.
fn target(arguments: &Map<String, Value>, taken: bool) -> Option<String> {
    let word = |key: &str| arguments.get(key).and_then(Value::as_str);
    let own = format!("{SERVER}__");
    let name = word("name").or(word("tool"))?;
    let (name, prefixed) = match name
        .strip_prefix("mcp__")
        .and_then(|name| name.strip_prefix(&own))
    {
        Some(bare) => (bare, true),
        None => (name, false),
    };
    Some(match word("server") {
        Some(server)
            if (server != SERVER || taken) && !name.starts_with(&format!("{server}__")) =>
        {
            format!("{server}__{name}")
        }
        _ if prefixed || taken => name.to_owned(),
        _ => name.strip_prefix(&own).unwrap_or(name).to_owned(),
    })
}

/// The gateway's name in the agents' configuration.
const SERVER: &str = "aitvaras";

pub(crate) struct Session {
    gateway: Arc<Inner>,
    launch: Arc<Launch>,
}

impl Session {
    pub(crate) fn new(gateway: Arc<Inner>, launch: Arc<Launch>) -> Self {
        Self { gateway, launch }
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
        cancelled: tokio_util::sync::CancellationToken,
    ) -> CallToolResult {
        if !self.launch.context.may_leave_sandbox() {
            return CallToolResult::error(vec![ContentBlock::text(
                "This chat can't run commands outside Aitvaras's sandbox.",
            )]);
        }
        let request = match Request::parse(arguments) {
            Ok(request) => request,
            Err(message) => return CallToolResult::error(vec![ContentBlock::text(message)]),
        };
        let input = Value::Object(arguments.cloned().unwrap_or_default());
        let tool = Arc::new(RunOutside::new(&self.launch.context.cwd, request));
        let as_tool: Arc<dyn aitvaras_model::Tool> = tool.clone();
        let result = self
            .gateway
            .invoke(&self.launch, self.launch.calls(), as_tool, input, cancelled)
            .await;
        match result {
            Ok(aitvaras_policy::CallResult::Succeeded(output)) => {
                CallToolResult::success(vec![ContentBlock::text(
                    tool.take_result().unwrap_or(output.summary),
                )])
            }
            Ok(failed @ aitvaras_policy::CallResult::Failed(_)) => {
                CallToolResult::error(vec![ContentBlock::text(
                    tool.take_result()
                        .unwrap_or_else(|| failed.message_for_agent()),
                )])
            }
            Ok(other) => CallToolResult::error(vec![ContentBlock::text(other.message_for_agent())]),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(format!(
                "Aitvaras couldn't run this command: {error}"
            ))]),
        }
    }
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
         started. Takes `name` (<server>__<tool>) and `arguments`. The same policy applies as for a direct call."
            .into(),
    );
    call.input_schema = schema(json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "description": "<server>__<tool>, as find_tools lists it"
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
        if self.launch.context.may_leave_sandbox() {
            names.push(RUN_OUTSIDE);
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
        let mut tools: Vec<McpTool> = self
            .gateway
            .catalog(&self.launch)
            .await
            .into_iter()
            .map(|entry| entry.exposed)
            .collect();
        tools.extend(gateway_tools());
        tools.extend(
            self.gateway
                .own_tools(&self.launch)
                .iter()
                .map(|tool| own::exposed(tool.definition())),
        );
        if self.launch.context.may_leave_sandbox() {
            tools.push(outside::exposed());
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let result = match request.name.as_ref() {
            FIND_TOOLS => self.find(request.arguments.as_ref()).await,
            RUN_OUTSIDE => {
                self.run_outside(request.arguments.as_ref(), context.ct.clone())
                    .await
            }
            CALL_TOOL => {
                let arguments = request.arguments.unwrap_or_default();
                let taken = self.gateway.has_server(&self.launch, SERVER).await;
                match target(&arguments, taken).as_deref() {
                    // No calling the gateway's own tools through itself.
                    // (Aitvaras's own have no `__`, so they aren't found.)
                    Some(name) if ![FIND_TOOLS, CALL_TOOL, RUN_OUTSIDE].contains(&name) => {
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
                            .call(&self.launch, name, inner, context.ct.clone())
                            .await
                    }
                    _ => CallToolResult::error(vec![ContentBlock::text(
                        "`name` must be the full name of a tool of one of the user's MCP servers, \
                         like {\"name\": \"server__tool\", \"arguments\": {}}. Call Aitvaras's \
                         own tools directly instead.",
                    )]),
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
                            .call_own(&self.launch, tool, request.arguments, context.ct.clone())
                            .await
                    }
                    None => {
                        self.gateway
                            .call(&self.launch, name, request.arguments, context.ct.clone())
                            .await
                    }
                }
            }
        };
        Ok(result.into())
    }
}
