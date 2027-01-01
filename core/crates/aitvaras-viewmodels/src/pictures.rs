//! The pictures of a chat that runs on another device (chat.md, "Pictures of a
//! chat on another device"): that device gives out only a picture the chat
//! really shows, and only to a device that may use it.

use std::path::Path;

use aitvaras_chat::attachments::clean_name;
use aitvaras_mesh::DeviceId;
use aitvaras_model::ChatId;
use sha2::{Digest, Sha256};

use crate::core::{Core, RemoteDevice, unexpected};
use crate::error::CoreError;
use crate::files::short;
use crate::markdown::{MAX_IMAGE_FILE, SMALL_IMAGE_FILE, is_picture};
use crate::remote::attachments::{Audited, TRANSFER_TIMEOUT, audited, hash_hex, on_disk};
use crate::remote::wire::{Action, Reply};
use crate::transcript::picture_in_row;

/// The policy's name for giving a picture to another device.
pub const SHARE_PICTURE_TOOL: &str = "chat.picture.share";
/// The policy's name for receiving it.
pub const VIEW_PICTURE_TOOL: &str = "chat.picture.view";

/// What fetched pictures may take on this device; the oldest go first.
const MAX_KEPT: u64 = 256 * 1024 * 1024;

fn chat_id(chat: &str) -> Result<ChatId, CoreError> {
    chat.parse().map_err(|_| CoreError::not_found("chat"))
}

impl Core {
    /// Lets `to` read a picture the row `seq` shows, through this device's
    /// policy. The caller made sure that it may use this device.
    pub(crate) async fn share_picture(
        &self,
        chat: &str,
        seq: u64,
        reference: String,
        to: DeviceId,
    ) -> Result<Reply, CoreError> {
        let chat = chat_id(chat)?;
        let service = self.chats().clone();
        let named = reference.clone();
        let file = self
            .read_blocking(move |conn| picture_in_row(conn, &service, chat, seq, &named))
            .await?
            .ok_or_else(|| CoreError::Invalid {
                message: "That picture isn't there any more.".into(),
            })?;
        let what = Audited {
            name: SHARE_PICTURE_TOOL,
            title: format!("Show {} a picture of the chat", self.device_name(&to)),
            input: serde_json::json!({ "picture": reference, "to": to.to_hex() }),
            chat: Some(chat),
            project: None,
            reference: format!("request from device {}", short(&to)),
        };
        self.lease_file(what, file, MAX_IMAGE_FILE, to).await
    }
}

impl RemoteDevice {
    /// Brings a picture of a chat there to this device and returns where it
    /// is. `reference` and `version` are those of its `ImageSource`. `asked`:
    /// the user wants it now, so it may be large.
    pub async fn open_picture(
        &self,
        chat: &str,
        seq: u64,
        reference: &str,
        version: &str,
        asked: bool,
    ) -> Result<String, CoreError> {
        let core = self.local()?;
        let id = chat_id(chat)?;
        let from = self.device();
        // Named here: what the other device says never becomes a path.
        let name = picture_name(reference);
        let key = serde_json::json!([from.to_hex(), id.to_string(), seq, reference, version]);
        let kept = core.chats().attachments().root().join("cache/pictures");
        let folder = kept.join(hash_hex(&Sha256::digest(key.to_string())));
        let file = folder.join(&name);
        let _turn = self.client.picture_turn(from).await;
        // It got there whole, or not at all.
        if tokio::fs::try_exists(&file).await.unwrap_or(false) {
            return Ok(file.to_string_lossy().into_owned());
        }
        let ask = Action::OpenPicture {
            chat: id.to_string(),
            seq,
            reference: reference.to_owned(),
        };
        let Reply::ProjectFile { lease, info } = self.act(ask).await? else {
            return Err(unexpected());
        };
        // The file may have grown since the row was made.
        if !asked && info.bytes > SMALL_IMAGE_FILE {
            return Err(CoreError::Invalid {
                message: "The picture is larger now.".into(),
            });
        }
        let what = Audited {
            name: VIEW_PICTURE_TOOL,
            title: format!("Show a picture of a chat on {}", core.device_name(&from)),
            input: serde_json::json!({ "picture": reference, "from": from.to_hex() }),
            chat: None,
            project: None,
            reference: format!("picture from device {}", short(&from)),
        };
        let remote = self.clone();
        audited(&core, what, async move {
            let got = remote.fetch(
                lease,
                &info,
                MAX_IMAGE_FILE,
                TRANSFER_TIMEOUT,
                &folder,
                &name,
                is_picture,
            );
            let path = got.await?;
            let _ = on_disk(move || {
                make_room(&kept, &folder, MAX_KEPT);
                Ok(())
            })
            .await;
            Ok(path)
        })
        .await
    }
}

/// The copy's name. The agent chose the reference, and a system opens a file
/// by its extension, so that is always a picture's.
fn picture_name(reference: &str) -> String {
    let name = clean_name(reference);
    let extension = Path::new(&name).extension().and_then(|end| end.to_str());
    let named = extension.is_some_and(|end| {
        ["png", "jpg", "jpeg"]
            .iter()
            .any(|known| end.eq_ignore_ascii_case(known))
    });
    if named { name } else { format!("{name}.png") }
}

/// Removes the oldest pictures until those left take at most `max`. `newest`
/// stays in any case.
fn make_room(kept: &Path, newest: &Path, max: u64) {
    let mut folders: Vec<_> = std::fs::read_dir(kept)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|folder| {
            let inside = std::fs::read_dir(folder.path()).ok()?.flatten();
            let bytes: u64 = inside
                .filter_map(|file| Some(file.metadata().ok()?.len()))
                .sum();
            Some((
                folder.metadata().ok()?.modified().ok()?,
                bytes,
                folder.path(),
            ))
        })
        .collect();
    folders.sort();
    let mut all: u64 = folders.iter().map(|(_, bytes, _)| bytes).sum();
    for (_, bytes, folder) in folders {
        if all <= max {
            return;
        }
        if folder != newest && std::fs::remove_dir_all(&folder).is_ok() {
            all -= bytes;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_always_named_like_a_picture() {
        for (reference, name) in [
            ("out/a.png", "a.png"),
            ("a.JPEG", "a.JPEG"),
            ("a.apk", "a.apk.png"),
            ("a.png.command", "a.png.command.png"),
            ("../..", "attachment.png"),
            ("chart", "chart.png"),
            ("a.png?x=/../b.html", "b.html.png"),
        ] {
            assert_eq!(picture_name(reference), name);
        }
    }

    #[test]
    fn the_oldest_pictures_make_room() {
        let dir = tempfile::tempdir().unwrap();
        let folder = |name: &str| dir.path().join(name);
        for (age, name) in [(30, "old"), (20, "middle"), (10, "new")] {
            std::fs::create_dir(folder(name)).unwrap();
            std::fs::write(folder(name).join("a.png"), [0; 100]).unwrap();
            let at = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            let opened = std::fs::File::open(folder(name)).unwrap();
            opened.set_modified(at).unwrap();
        }
        let left = || {
            ["old", "middle", "new"]
                .into_iter()
                .filter(|name| folder(name).exists())
                .collect::<Vec<_>>()
        };
        make_room(dir.path(), &folder("new"), 300);
        assert_eq!(left(), ["old", "middle", "new"]);
        make_room(dir.path(), &folder("new"), 150);
        assert_eq!(left(), ["new"]);
        make_room(dir.path(), &folder("new"), 10);
        assert_eq!(left(), ["new"], "the one that just came");
    }
}
