//! The label of the chat that owns this gateway launch.

use std::sync::Arc;

use aitvaras_model::{ChatId, Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_store::{Store, chats};
use async_trait::async_trait;
use rmcp::model::Tool as McpTool;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::glyphs;
use crate::launch::GivenUp;

pub use aitvaras_agents::launch::SET_CHAT_TITLE_TOOL as SET_TITLE;

/// What the agent is asked in the turn that names its chat. `project`: the
/// project's name, where it has no icon of its own yet.
pub fn instructions(project: Option<&str>) -> String {
    let project = project.map_or_else(String::new, |name| {
        format!(
            " Also pass project_glyph: the glyph from that list that fits the whole project {}.",
            Value::from(name)
        )
    });
    format!(
        "Before anything else, call {SET_TITLE} once for this chat with a plain 2–4 word title based on the user's message, and one glyph from: {}. Do it for a vague or short message too, with your best guess from the message and the project.{project} Then answer the user normally.",
        glyphs::choices()
    )
}

fn definition() -> ToolDefinition {
    ToolDefinition {
        name: SET_TITLE.into(),
        title: "Set chat title".into(),
        description: "Updates this chat's title and glyph when the current user turn permits it."
            .into(),
        risk: Risk::ReversibleWrite,
        input_schema: json!({
            "type": "object",
            "required": ["title", "glyph"],
            "additionalProperties": false,
            "properties": {
                "title": { "type": "string", "description": "A plain 2–4 word title" },
                "glyph": { "type": "string", "description": "A glyph name from Aitvaras's set" },
                "project_glyph": { "type": "string", "description": "Only when asked for: a glyph name for the whole project" }
            }
        }),
        annotations: None,
        always_asks: false,
    }
}

pub(crate) fn exposed() -> McpTool {
    let definition = definition();
    let mut tool = McpTool::default();
    tool.name = definition.name.into();
    tool.description = Some(definition.description.into());
    tool.input_schema = Arc::new(
        definition
            .input_schema
            .as_object()
            .cloned()
            .unwrap_or_default(),
    );
    tool
}

#[derive(Debug)]
pub(crate) struct SetTitle {
    definition: ToolDefinition,
    store: Store,
    chat: ChatId,
    input_id: String,
    calls: CancellationToken,
    cancelled: GivenUp,
    ended: CancellationToken,
}

impl SetTitle {
    pub(crate) fn new(
        store: Store,
        chat: ChatId,
        input_id: String,
        calls: CancellationToken,
        cancelled: GivenUp,
        ended: CancellationToken,
    ) -> Self {
        Self {
            definition: definition(),
            store,
            chat,
            input_id,
            calls,
            cancelled,
            ended,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Label {
    title: String,
    glyph: String,
    #[serde(default)]
    project_glyph: Option<String>,
}

/// A title as it may be stored: one to five plain words. Agents are asked for
/// 2–4; one that misses that by a word still named the chat.
pub fn plain_title(title: &str) -> Option<String> {
    let words = title.split_whitespace().collect::<Vec<_>>();
    let plain = (1..=5).contains(&words.len())
        && words
            .iter()
            .all(|word| word.chars().any(char::is_alphanumeric))
        && title.trim().chars().count() <= 60
        && title
            .trim()
            .chars()
            .all(|c| c.is_alphanumeric() || " -'’.,&/+#:".contains(c));
    plain.then(|| words.join(" "))
}

#[async_trait]
impl Tool for SetTitle {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _: &Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let label: Label = serde_json::from_value(input)
            .map_err(|_| ToolError::InvalidInput("Expected a title and glyph.".into()))?;
        let title = plain_title(&label.title)
            .ok_or_else(|| ToolError::InvalidInput("Use a plain title of 2–4 words.".into()))?;
        // A name outside the set, or one no chat uses, is as good as none.
        let glyph = glyphs::for_chat(&label.glyph)
            .or_else(|| glyphs::matching(&title))
            .unwrap_or(glyphs::PLAIN)
            .to_owned();
        let project_glyph = label.project_glyph.as_deref().and_then(glyphs::for_chat);
        let chat = self.chat;
        let input_id = self.input_id.clone();
        let calls = self.calls.clone();
        let cancelled = self.cancelled.clone();
        let ended = self.ended.clone();
        let changed = self
            .store
            .write(move |ctx| {
                if calls.is_cancelled() || cancelled.is_cancelled() || ended.is_cancelled() {
                    return Ok(false);
                }
                let changed = chats::set_model_title(ctx, chat, &input_id, &title, &glyph)?;
                if changed && let Some(glyph) = project_glyph {
                    glyphs::pick_for_project(ctx, chat, glyph)?;
                }
                Ok(changed)
            })
            .await
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        if !changed {
            return Err(ToolError::Failed(
                "This turn can no longer change the chat's title.".into(),
            ));
        }
        Ok(ToolOutput {
            summary: "Chat title updated.".into(),
            detail: None,
        })
    }
}
