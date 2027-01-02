//! One upstream MCP tool as the policy sees it: a typed tool whose risk
//! level is the user's mark (D14). Its definition hash covers the tool as
//! the server defines it, so a changed tool drops its grants (#53).

use aitvaras_contain::lock;
use std::sync::{Arc, Mutex};

use aitvaras_model::{RESULT_NOTE, Risk, StoredMark, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_policy::marks::effective_mark;
use async_trait::async_trait;
use rmcp::model::{CallToolResult, ContentBlock, Tool as McpTool, ToolAnnotations};
use serde_json::Value;
use uuid::Uuid;

use crate::upstream::Upstream;

/// The longest argument text in a call's one-line description.
const DESCRIBE_ARGS: usize = 120;

/// The longest error text taken from a server's error result.
const ERROR_TEXT: usize = 500;

/// The result as the agent gets it: the note first, then what the server
/// sent. A CLI may show its model the structured answer alone, without the
/// note, so that one becomes text, unless the text has it already.
pub(crate) fn with_note(mut result: CallToolResult) -> CallToolResult {
    if let Some(answer) = result.structured_content.take() {
        let texts: Vec<&str> = result
            .content
            .iter()
            .filter_map(ContentBlock::as_text)
            .map(|block| block.text.as_str())
            .collect();
        if !says(&texts, &answer) {
            result.content.push(ContentBlock::text(answer.to_string()));
        }
    }
    result.content.insert(0, ContentBlock::text(RESULT_NOTE));
    result
}

/// Whether the texts have the structured `answer` already: as JSON, or as
/// what is in its only field `result`, where some servers put a plain
/// answer (a list has one text per item).
fn says(texts: &[&str], answer: &Value) -> bool {
    let same = |text: &str, value: &Value| {
        value.as_str() == Some(text)
            || serde_json::from_str::<Value>(text).is_ok_and(|read| read == *value)
    };
    let one = |value: &Value| texts.iter().any(|text| same(text, value));
    let wrapped = answer
        .as_object()
        .filter(|fields| fields.len() == 1)
        .and_then(|fields| fields.get("result"));
    one(answer)
        || wrapped.is_some_and(|value| {
            one(value)
                || value.as_array().is_some_and(|items| {
                    !texts.is_empty()
                        && items.len() == texts.len()
                        && texts.iter().zip(items).all(|(text, item)| same(text, item))
                })
        })
}

/// The policy definition of `tool` from `server`, with the user's mark.
pub(crate) fn definition(
    server: &str,
    tool: &McpTool,
    stored: Option<&StoredMark>,
) -> ToolDefinition {
    let annotations = tool
        .annotations
        .as_ref()
        .and_then(|a| serde_json::to_value(a).ok());
    let title = tool
        .title
        .clone()
        .or_else(|| tool.annotations.as_ref().and_then(|a| a.title.clone()))
        .unwrap_or_else(|| tool.name.to_string());
    let mut definition = ToolDefinition {
        name: format!("{server}__{}", tool.name),
        title,
        description: tool.description.as_deref().unwrap_or_default().to_owned(),
        // Replaced below; the hash doesn't cover it.
        risk: Risk::ReversibleWrite,
        input_schema: Value::Object((*tool.input_schema).clone()),
        annotations,
        always_asks: false,
    };
    definition.risk = effective_mark(&definition, stored);
    definition
}

/// The tool as the agent sees it: namespaced, and with hints that say what
/// Aitvaras decided (the mark), not what the server claimed.
pub(crate) fn exposed(definition: &ToolDefinition, upstream: &McpTool) -> McpTool {
    let mut tool = upstream.clone();
    tool.name = definition.name.clone().into();
    // It describes the structured answer, which goes back as text.
    tool.output_schema = None;
    let mut hints = ToolAnnotations::new();
    hints.title = upstream.annotations.as_ref().and_then(|a| a.title.clone());
    hints.read_only_hint = Some(definition.risk == Risk::Read);
    hints.destructive_hint = Some(definition.risk == Risk::Confirmable);
    tool.annotations = Some(hints);
    tool
}

/// One call of an upstream tool. The engine runs it at most once; the
/// server's full result is kept for the agent, the log gets only the
/// one-line description.
#[derive(Debug)]
pub(crate) struct UpstreamTool {
    definition: ToolDefinition,
    server: Uuid,
    upstream_name: String,
    upstream: Arc<Upstream>,
    result: Mutex<Option<CallToolResult>>,
}

impl UpstreamTool {
    pub(crate) fn new(
        definition: ToolDefinition,
        server: Uuid,
        upstream_name: String,
        upstream: Arc<Upstream>,
    ) -> Self {
        Self {
            definition,
            server,
            upstream_name,
            upstream,
            result: Mutex::new(None),
        }
    }

    /// The server's own result or error, if the tool ran and the server
    /// answered. Aitvaras's own errors aren't in it.
    pub(crate) fn take_result(&self) -> Option<CallToolResult> {
        lock(&self.result).take()
    }
}

#[async_trait]
impl Tool for UpstreamTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn grant_scope(&self) -> Option<String> {
        Some(self.server.to_string())
    }

    fn describe(&self, input: &Value) -> String {
        let args = match input {
            Value::Null => String::new(),
            Value::Object(map) if map.is_empty() => String::new(),
            other => other.to_string(),
        };
        if args.is_empty() {
            self.definition.title.clone()
        } else {
            format!(
                "{}: {}",
                self.definition.title,
                shorten(&args, DESCRIBE_ARGS)
            )
        }
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let arguments = match input {
            Value::Null => None,
            Value::Object(map) => Some(map),
            _ => {
                return Err(ToolError::InvalidInput(
                    "arguments must be an object".into(),
                ));
            }
        };
        let result = self
            .upstream
            .call(&self.upstream_name, arguments)
            .await
            .map_err(|error| {
                if error.is_the_servers()
                    && let Ok(mut slot) = self.result.lock()
                {
                    let text = format!("The tool failed: {error}");
                    *slot = Some(CallToolResult::error(vec![ContentBlock::text(text)]));
                }
                ToolError::Failed(error.to_string())
            })?;
        let text = text_of(&result);
        let failed = result.is_error == Some(true);
        {
            let mut slot = lock(&self.result);
            *slot = Some(result);
        }
        if failed {
            let error = if text.is_empty() {
                "the server reported an error".to_owned()
            } else {
                shorten(&text, ERROR_TEXT)
            };
            return Err(ToolError::Failed(error));
        }
        // The agent gets the full result from `take_result`; the summary is
        // its text, which the activity log never stores.
        Ok(ToolOutput {
            summary: text,
            detail: None,
        })
    }
}

/// The text blocks of a result, joined.
pub(crate) fn text_of(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(ContentBlock::as_text)
        .map(|t| t.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// At most `max` characters, with "…" when cut.
pub(crate) fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mcp_tool(annotations: Option<ToolAnnotations>) -> McpTool {
        let mut tool = McpTool::default();
        tool.name = "close".into();
        tool.description = Some("Closes an issue.".into());
        tool.input_schema = Arc::new(
            json!({"type": "object"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        );
        tool.annotations = annotations;
        tool
    }

    #[test]
    fn a_structured_answer_the_text_has_isnt_repeated() {
        for (texts, answer, there) in [
            (vec!["milk"], json!({"result": "milk"}), true),
            (vec!["7"], json!({"result": 7}), true),
            (vec!["a", "b"], json!({"result": ["a", "b"]}), true),
            (vec![r#"{"a": 1}"#], json!({"a": 1}), true),
            (vec!["a"], json!({"result": ["a", "b"]}), false),
            (vec!["milk"], json!({"result": "tea"}), false),
            (vec!["milk"], json!({"result": "milk", "more": 1}), false),
            (vec!["2 found"], json!({"found": ["a", "b"]}), false),
            // "Nothing found" must reach the agent.
            (vec![], json!({"result": []}), false),
            (vec![], json!({"a": 1}), false),
        ] {
            assert_eq!(says(&texts, &answer), there, "{texts:?} {answer}");
        }
    }

    #[test]
    fn the_mark_comes_from_annotations_or_the_user() {
        let mut read_only = ToolAnnotations::new();
        read_only.read_only_hint = Some(true);
        let tool = mcp_tool(Some(read_only));
        let def = definition("tracker", &tool, None);
        assert_eq!(def.name, "tracker__close");
        assert_eq!(def.risk, Risk::Read);
        let mark = StoredMark {
            risk: Risk::Confirmable,
            definition_hash: def.hash(),
        };
        assert_eq!(
            definition("tracker", &tool, Some(&mark)).risk,
            Risk::Confirmable
        );
        assert_eq!(
            definition("tracker", &mcp_tool(None), None).risk,
            Risk::ReversibleWrite
        );
    }

    #[test]
    fn the_agent_sees_aitvaras_hints_not_the_servers() {
        let mut claims = ToolAnnotations::new();
        claims.read_only_hint = Some(true);
        let tool = mcp_tool(Some(claims));
        let def = definition("tracker", &tool, None);
        let mark = StoredMark {
            risk: Risk::Confirmable,
            definition_hash: def.hash(),
        };
        let def = definition("tracker", &tool, Some(&mark));
        let shown = exposed(&def, &tool);
        assert_eq!(shown.name, "tracker__close");
        let hints = shown.annotations.unwrap_or_default();
        assert_eq!(hints.read_only_hint, Some(false));
        assert_eq!(hints.destructive_hint, Some(true));
    }

    #[test]
    fn shortens_by_characters() {
        assert_eq!(shorten("abc", 3), "abc");
        assert_eq!(shorten("äöüß", 3), "äö…");
    }
}
