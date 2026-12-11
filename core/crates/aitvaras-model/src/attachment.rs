use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// An attachment as the transcript keeps it, with the user's message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentRef {
    pub id: Uuid,
    /// The file name, without any folder.
    pub name: String,
    /// What the file is, read from its contents.
    pub media_type: String,
    pub bytes: u64,
    /// An image's size in pixels, upright.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// What went to the agent instead of the original: an image scaled to
    /// the model's limits and stored without its metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<SentCopy>,
}

/// The copy of an image that went to the agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentCopy {
    /// Its file name, in the attachment's `scaled` folder.
    pub file: String,
    pub media_type: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}
