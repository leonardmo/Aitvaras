//! The label of the chat that owns this gateway launch.

use std::sync::{Arc, LazyLock};

use aitvaras_model::{ChatId, Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_store::{Store, chats};
use async_trait::async_trait;
use rmcp::model::Tool as McpTool;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub use aitvaras_agents::launch::SET_CHAT_TITLE_TOOL as SET_TITLE;

#[derive(Deserialize)]
struct Glyphs {
    fallback: String,
    glyphs: Vec<Glyph>,
}

#[derive(Deserialize)]
struct Glyph {
    name: String,
    #[serde(rename = "use")]
    purpose: String,
}

static GLYPHS: LazyLock<Glyphs> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../design/glyphs.json"))
        .expect("design/glyphs.json is checked by make design")
});

pub fn glyph_name(name: &str) -> &str {
    GLYPHS
        .glyphs
        .iter()
        .find(|glyph| glyph.name == name)
        .map_or(GLYPHS.fallback.as_str(), |glyph| glyph.name.as_str())
}

pub fn instructions() -> String {
    let names = GLYPHS
        .glyphs
        .iter()
        .map(|glyph| format!("{} ({})", glyph.name, glyph.purpose))
        .collect::<Vec<_>>();
    format!(
        "Call {SET_TITLE} once for this chat with a plain 2–4 word title based on the user's message, and one glyph from: {}. Then answer the user normally.",
        names.join(", ")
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
                "glyph": { "type": "string", "description": "A glyph name from Aitvaras's set" }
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
    cancelled: CancellationToken,
    ended: CancellationToken,
}

impl SetTitle {
    pub(crate) fn new(
        store: Store,
        chat: ChatId,
        input_id: String,
        calls: CancellationToken,
        cancelled: CancellationToken,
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
        let title = label.title.trim();
        let words = title.split_whitespace().collect::<Vec<_>>();
        if !(2..=4).contains(&words.len())
            || words
                .iter()
                .any(|word| !word.chars().any(char::is_alphanumeric))
            || title.chars().count() > 60
            || !label
                .title
                .chars()
                .all(|c| c.is_alphanumeric() || c == ' ' || "-'’.,".contains(c))
        {
            return Err(ToolError::InvalidInput(
                "Use a plain title of 2–4 words.".into(),
            ));
        }
        let title = words.join(" ");
        let glyph = glyph_name(&label.glyph).to_owned();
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
                chats::set_model_title(ctx, chat, &input_id, &title, &glyph)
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
