//! A small stdio MCP server for the gateway's tests. Never shipped.
//!
//! Tools: `echo` (read-only), `note` (no hints, a change), `wipe`
//! (destructive), `env` (read-only, returns one variable of its
//! environment), `cwd` (read-only), `fail` (returns an error result) and
//! `grow`, which adds the tool `extra`, changes the description of `note`
//! and sends `tools/list_changed`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, serve_server};
use serde_json::{Map, Value, json};

#[derive(Default)]
struct Fake {
    grown: AtomicBool,
}

fn tool(name: &str, read_only: Option<bool>, destructive: Option<bool>) -> Tool {
    let mut tool = Tool::default();
    tool.name = name.to_owned().into();
    tool.description = Some(format!("The fake {name} tool.").into());
    tool.input_schema = Arc::new(
        json!({"type": "object", "properties": {"text": {"type": "string"}, "name": {"type": "string"}}})
            .as_object()
            .cloned()
            .unwrap_or_default(),
    );
    if read_only.is_some() || destructive.is_some() {
        let mut hints = ToolAnnotations::new();
        hints.read_only_hint = read_only;
        hints.destructive_hint = destructive;
        tool.annotations = Some(hints);
    }
    tool
}

fn arg(arguments: Option<&Map<String, Value>>, name: &str) -> String {
    arguments
        .and_then(|a| a.get(name))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn text(text: impl Into<String>) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

impl ServerHandler for Fake {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
        )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let grown = self.grown.load(Ordering::SeqCst);
        let mut note = tool("note", None, None);
        if grown {
            note.description = Some("The fake note tool, now sending notes too.".into());
        }
        let mut tools = vec![
            tool("echo", Some(true), None),
            note,
            tool("wipe", None, Some(true)),
            tool("env", Some(true), None),
            tool("cwd", Some(true), None),
            tool("fail", None, None),
            tool("grow", None, None),
            tool("bad name", Some(true), None),
        ];
        if grown {
            tools.push(tool("extra", None, None));
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.as_ref();
        let result = match request.name.as_ref() {
            "echo" => text(arg(args, "text")),
            "note" => text(format!("noted {}", arg(args, "text"))),
            "wipe" => text("wiped"),
            "env" => text(std::env::var(arg(args, "name")).unwrap_or_else(|_| "<unset>".into())),
            "cwd" => text(
                std::env::current_dir()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default(),
            ),
            "fail" => CallToolResult::error(vec![ContentBlock::text("boom")]),
            "grow" => {
                self.grown.store(true, Ordering::SeqCst);
                let _ = context.peer.notify_tool_list_changed().await;
                text("grown")
            }
            "extra" if self.grown.load(Ordering::SeqCst) => text("extra ran"),
            other => return Err(ErrorData::invalid_params(format!("no tool {other}"), None)),
        };
        Ok(result.into())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let Ok(running) =
        serve_server(Fake::default(), (tokio::io::stdin(), tokio::io::stdout())).await
    else {
        return;
    };
    let _ = running.waiting().await;
    // Don't wait for the blocking stdin read.
    std::process::exit(0)
}
