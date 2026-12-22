//! The placeholder title a chat gets on its first Send (chat.md, "Titles").
//! A model title replaces it later.

/// Words that open a request without saying what it's about.
const FILLER: &[&str] = &[
    "please", "can", "could", "would", "you", "hey", "hi", "hello", "bitte", "kannst", "du",
];

const MAX_WORDS: usize = 6;
const MAX_CHARS: usize = 60;

/// A bare slash command or attachment mention gives no subject to name.
pub(crate) fn has_title_text(text: &str) -> bool {
    let mut words = text.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    if first.strip_prefix(['/', '$']).is_some_and(|command| {
        !command.is_empty()
            && command
                .chars()
                .all(|c| c.is_alphanumeric() || "-_:.".contains(c))
    }) {
        return false;
    }
    std::iter::once(first)
        .chain(words)
        .any(|word| !word.starts_with('@'))
}

/// The first meaningful words of the first line, without leading filler.
pub fn placeholder_title(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let words: Vec<&str> = line.split_whitespace().collect();
    let start = words
        .iter()
        .position(|w| {
            let bare: String = w
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase();
            !FILLER.contains(&bare.as_str())
        })
        .unwrap_or(0);
    let mut title = String::new();
    for word in words.iter().skip(start).take(MAX_WORDS) {
        if title.chars().count() + word.chars().count() + 1 > MAX_CHARS {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
    }
    let title = title
        .trim_end_matches(['?', '.', ',', ':', ';', '!'])
        .to_owned();
    let mut chars = title.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "New chat".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filler_is_dropped_and_length_capped() {
        assert_eq!(
            placeholder_title("can you please fix the login bug?"),
            "Fix the login bug"
        );
        assert_eq!(placeholder_title("Bitte erkläre das"), "Erkläre das");
        assert_eq!(
            placeholder_title("one two three four five six seven"),
            "One two three four five six"
        );
        assert_eq!(
            placeholder_title("\n\n  rename the module\nmore"),
            "Rename the module"
        );
        assert_eq!(placeholder_title("   "), "New chat");
        assert_eq!(placeholder_title("please"), "Please");
        let long = "a".repeat(100);
        assert_eq!(placeholder_title(&long), "New chat");
    }
}

#[derive(Clone, Debug)]
pub(crate) enum LabelEdit {
    Rename(String),
    Archive(bool),
    /// One of `design/glyphs.json`.
    Glyph(String),
}

#[derive(Debug)]
pub(crate) struct EditLabel {
    definition: aitvaras_model::ToolDefinition,
    chat: aitvaras_model::ChatId,
    service: std::sync::Arc<crate::ChatService>,
    edit: LabelEdit,
}

impl EditLabel {
    pub(crate) fn new(
        chat: aitvaras_model::ChatId,
        service: std::sync::Arc<crate::ChatService>,
        edit: LabelEdit,
    ) -> Self {
        let (name, title) = match edit {
            LabelEdit::Rename(_) => ("chat.rename", "Rename chat"),
            LabelEdit::Glyph(_) => ("chat.glyph", "Change chat glyph"),
            LabelEdit::Archive(true) => ("chat.archive", "Archive chat"),
            LabelEdit::Archive(false) => ("chat.unarchive", "Unarchive chat"),
        };
        Self {
            definition: aitvaras_model::ToolDefinition {
                name: name.into(),
                title: title.into(),
                description: title.into(),
                risk: aitvaras_model::Risk::ReversibleWrite,
                input_schema: serde_json::json!({"type": "object"}),
                annotations: None,
                always_asks: false,
            },
            chat,
            service,
            edit,
        }
    }
}

#[async_trait::async_trait]
impl aitvaras_model::Tool for EditLabel {
    fn definition(&self) -> &aitvaras_model::ToolDefinition {
        &self.definition
    }

    fn describe(&self, _: &serde_json::Value) -> String {
        self.definition.title.clone()
    }

    async fn run(
        &self,
        _: serde_json::Value,
    ) -> Result<aitvaras_model::ToolOutput, aitvaras_model::ToolError> {
        use aitvaras_store::chats;

        let chat = self.chat;
        let edit = self.edit.clone();
        self.service
            .store()
            .write(move |ctx| match edit {
                LabelEdit::Rename(title) => chats::rename(ctx, chat, &title),
                LabelEdit::Archive(archived) => chats::set_archived(ctx, chat, archived),
                LabelEdit::Glyph(glyph) => chats::set_glyph(ctx, chat, &glyph),
            })
            .await
            .map_err(|error| aitvaras_model::ToolError::Failed(error.to_string()))?;
        let detail = if matches!(self.edit, LabelEdit::Archive(true)) {
            self.service
                .cleanup_archived_chat(chat)
                .await
                .err()
                .map(|error| error.to_string())
        } else {
            None
        };
        Ok(aitvaras_model::ToolOutput {
            summary: self.definition.title.clone(),
            detail,
        })
    }
}
