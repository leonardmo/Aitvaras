//! Local user search over this device's chats and mirrored copies.
use super::{Core, CoreError, chat_id};
use aitvaras_store::find;

#[derive(Clone, Debug)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ChatSearch {
    pub query: String,
    /// None for the sidebar.
    pub chat_id: Option<String>,
    pub tool_output: bool,
    pub thinking: bool,
    pub attachment_names: bool,
    /// Fetch an excerpt only on an explicit jump.
    pub selected: Option<u64>,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ChatMatches {
    pub chat_id: String,
    pub count: u64,
    /// All matching row numbers in Find, just the first in the sidebar.
    pub rows: Vec<u64>,
    pub preview: String,
}

impl Core {
    pub async fn search_chats(&self, request: ChatSearch) -> Result<Vec<ChatMatches>, CoreError> {
        let chat = request.chat_id.as_deref().map(chat_id).transpose()?;
        let options = find::Options {
            output: request.tool_output,
            thinking: request.thinking,
            names: request.attachment_names,
        };
        let store = self.store.clone();
        let hits = tokio::task::spawn_blocking(move || {
            store.read(|conn| {
                find::search(
                    conn,
                    chat,
                    &request.query,
                    options,
                    request.selected.filter(|_| chat.is_some()),
                )
            })
        })
        .await
        .map_err(|_| CoreError::Storage {
            message: "Search was cancelled".into(),
        })??;
        Ok(hits
            .into_iter()
            .map(|hit| ChatMatches {
                chat_id: hit.chat.to_string(),
                count: hit.count,
                rows: hit.rows,
                preview: hit.preview,
            })
            .collect())
    }
}
