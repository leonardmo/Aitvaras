//! How a file gets to another of the user's devices (D51).
//!
//! The sending device offers it and keeps its copy; the receiving one
//! decides, fetches the pieces over the same connection and answers once the
//! file is whole and in its place. So a phone, which only dials out, gets
//! files too, and nothing is written on a device that didn't ask for it.
//! Being one of the user's devices is enough: nothing runs there (D35).

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_contain::lock;
use aitvaras_mesh::DeviceId;
use aitvaras_model::settings::id::RECEIVE_FILES;
use aitvaras_peer::{PeerClient, ProtocolError};
use aitvaras_store::device_files::{self, FileFacts, FileProblem, ReceivedFile};
use aitvaras_store::{Change, Store, settings};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::core::Core;
use crate::device_files::{
    MAX_BYTES, RECEIVE_TOOL, file_name, hash_to, notice, private_folder, words,
};
use crate::error::CoreError;
use crate::remote::attachments::{
    Audited, Scratch, audited, download_file, file_chunk, file_error, on_disk, peer_allowed,
};
use crate::remote::client::RemoteClient;
use crate::remote::wire::{AppMessage, PartInfo, Reply};

/// How long one file may take.
const WHOLE: Duration = Duration::from_secs(30 * 60);
/// How long one piece may take: a phone's network can be slow.
const PIECE: Duration = Duration::from_secs(60);
/// What stays free on both devices.
const KEEPS_FREE: u64 = 1 << 30;

/// A file another device offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileOffer {
    pub id: Uuid,
    pub name: String,
    pub info: PartInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// The devices whose file is on its way here: one at a time each.
#[derive(Debug, Default)]
pub(crate) struct Arriving(Mutex<HashSet<DeviceId>>);

struct Slot<'a> {
    arriving: &'a Arriving,
    from: DeviceId,
    store: Store,
}

impl Arriving {
    pub(crate) fn any(&self) -> bool {
        !lock(&self.0).is_empty()
    }

    fn take(&self, from: DeviceId, store: &Store) -> Option<Slot<'_>> {
        let free = lock(&self.0).insert(from);
        free.then(|| {
            store.announce(Change::Files);
            Slot {
                arriving: self,
                from,
                store: store.clone(),
            }
        })
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        lock(&self.arriving.0).remove(&self.from);
        self.store.announce(Change::Files);
    }
}

fn invalid(message: &str) -> CoreError {
    CoreError::Invalid {
        message: message.to_owned(),
    }
}

/// Whether `bytes` fit and enough stays free; unknown counts as yes.
pub(crate) fn has_room(free: Option<u64>, bytes: u64) -> bool {
    free.is_none_or(|free| free >= bytes.saturating_add(KEEPS_FREE))
}

/// What speaks against a file, before any of it is fetched.
fn refused(on: bool, unopened: u32, free: Option<u64>, bytes: u64) -> Option<FileProblem> {
    if !on {
        Some(FileProblem::NotTaken)
    } else if unopened >= device_files::MAX_WAITING {
        Some(FileProblem::TooMany)
    } else if !has_room(free, bytes) {
        Some(FileProblem::NoSpace)
    } else {
        None
    }
}

#[cfg(unix)]
pub(crate) fn free_space(folder: &Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(folder).ok()?;
    Some(disk.f_bavail.saturating_mul(disk.f_frsize))
}

#[cfg(not(unix))]
pub(crate) fn free_space(_folder: &Path) -> Option<u64> {
    None
}

/// Only the user may read it, nobody may run it, and macOS checks it like
/// any download before it opens.
fn guard_file(file: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(target_os = "macos")]
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        rustix::fs::setxattr(
            file,
            "com.apple.quarantine",
            format!("0083;{now:08x};Aitvaras;").as_bytes(),
            rustix::fs::XattrFlags::empty(),
        )?;
    }
    Ok(())
}

/// What the log says of a file that is offered. All of it is the other
/// device's words, so each part stays within its quotation marks.
fn received_title(facts: &FileFacts, device: &str) -> String {
    use crate::access::plain_name;
    let size = crate::device_files::size(facts.bytes);
    let mut title = format!(
        "Receive “{}” ({size}) from {}",
        plain_name(&facts.name),
        plain_name(device)
    );
    if let Some(agent) = &facts.agent {
        title += &format!(", sent by “{}”", plain_name(agent));
    }
    if let Some(chat) = &facts.chat_title {
        title += &format!(" in chat “{}”", plain_name(chat));
    }
    title
}

impl Core {
    /// Another device offers a file. Answers once it is here.
    pub(crate) async fn receive_file(
        &self,
        from: DeviceId,
        offer: FileOffer,
    ) -> Result<Reply, CoreError> {
        peer_allowed(self.store(), from).await?;
        let device = from.to_hex();
        let (id, of) = (offer.id, device.clone());
        // Its answer got lost.
        if self
            .read_blocking(move |conn| device_files::has_received(conn, &of, id))
            .await?
        {
            return Ok(Reply::Done);
        }
        let info = offer.info;
        let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
        if info.bytes > MAX_BYTES || info.sha256.len() != 64 || !info.sha256.chars().all(hex) {
            return Err(invalid("The offered file is invalid."));
        }
        let Some(_slot) = self.arriving.take(from, self.store()) else {
            return Err(invalid("Another file of this device is on its way."));
        };
        let facts = FileFacts {
            id,
            device: device.clone(),
            name: file_name(&offer.name),
            bytes: info.bytes,
            note: words(offer.note.as_deref(), 300),
            chat_title: words(offer.chat_title.as_deref(), 120),
            agent: words(offer.agent.as_deref(), 60),
        };
        let device_name = self.device_name(&from);
        let what = Audited {
            name: RECEIVE_TOOL,
            title: received_title(&facts, &device_name),
            input: json!({
                "file": facts.name,
                "bytes": facts.bytes,
                "device": device_name,
                "chat": facts.chat_title,
                "agent": facts.agent,
            }),
            chat: None,
            project: None,
            reference: format!("file from device {device}"),
        };
        let refusal = Arc::new(Mutex::new(None));
        let said = refusal.clone();
        let (store, folder) = (self.store().clone(), self.files.clone());
        let mesh = self.remote_client()?.mesh.clone();
        let (kept, name) = (facts.clone(), device_name.clone());
        // Inside the policy's call, so that a refused file is in the log too.
        let received = audited(self, what, async move {
            let arriving = folder.arriving();
            let (reading, place, of) = (store.clone(), arriving.clone(), kept.device.clone());
            let (on, unopened, free) = on_disk(move || {
                private_folder(&place).map_err(file_error)?;
                let (on, unopened) = reading.read(|conn| {
                    let on = settings::value(conn, RECEIVE_FILES, None)?;
                    Ok((on.as_bool(), device_files::unopened_from(conn, &of)?))
                })?;
                Ok((on == Some(true), unopened, free_space(&place)))
            })
            .await?;
            let scratch = Scratch(arriving);
            if let Some(problem) = refused(on, unopened, free, info.bytes) {
                *lock(&said) = Some(problem);
                return Err(invalid(match problem {
                    FileProblem::NotTaken => "“Receive files” is off on this device.",
                    FileProblem::NoSpace => "There isn't enough space.",
                    _ => "Too many files of that device wait to be opened.",
                }));
            }
            let part = scratch.0.join(&kept.name);
            download_file(&part, &info, MAX_BYTES, |offset| {
                let client = PeerClient::new(mesh.clone(), from, PIECE);
                async move {
                    let message = AppMessage::FileChunk { id, offset };
                    let body =
                        serde_json::to_value(message).map_err(|_| invalid("Invalid request."))?;
                    let reply = client.app(body).await.map_err(|e| CoreError::Unreachable {
                        message: e.to_string(),
                    })?;
                    match serde_json::from_value(reply) {
                        Ok(Reply::Failed { error }) => Err(error),
                        Ok(reply) => Ok(reply),
                        Err(_) => Err(invalid("The other device sent an unexpected answer.")),
                    }
                }
            })
            .await?;
            let target = folder.received_file(&kept);
            let moving = target.clone();
            on_disk(move || {
                guard_file(&part).map_err(file_error)?;
                let dir = moving.parent().ok_or_else(|| invalid("Missing folder."))?;
                // What an earlier try left that stored no row.
                let _ = std::fs::remove_dir_all(dir);
                private_folder(dir).map_err(file_error)?;
                std::fs::rename(&part, &moving).map_err(file_error)
            })
            .await?;
            // Also checks that the device wasn't unpaired meanwhile.
            let stored = store
                .write(move |ctx| device_files::add_received(ctx, &kept, &name))
                .await;
            if stored.is_err()
                && let Some(dir) = target.parent()
            {
                let _ = tokio::fs::remove_dir_all(dir).await;
            }
            stored?;
            drop(scratch);
            Ok(())
        })
        .await;
        if let Err(error) = received {
            return match lock(&refusal).take() {
                Some(problem) => Ok(Reply::FileRefused { problem }),
                None => Err(error),
            };
        }
        self.notify(notice(&ReceivedFile {
            file: facts,
            device_name,
            received_ms: 0,
            opened: false,
        }));
        Ok(Reply::Done)
    }

    /// A piece of a file that waits here, only for the device it is for.
    pub(crate) async fn sent_file_chunk(
        &self,
        from: DeviceId,
        id: Uuid,
        offset: u64,
    ) -> Result<Reply, CoreError> {
        peer_allowed(self.store(), from).await?;
        let of = from.to_hex();
        let file = self
            .read_blocking(move |conn| device_files::sent_one(conn, id))
            .await?
            .filter(|file| file.file.device == of)
            .ok_or_else(|| CoreError::not_found("file"))?;
        file_chunk(&self.files.sent_file(&file.file), file.file.bytes, offset).await
    }
}

/// How one offer ended.
enum Offered {
    Arrived,
    Problem(FileProblem),
    /// Not this time: the next round tries again.
    Later,
    /// The device can't be reached, so nothing else can be sent either.
    Away,
}

impl RemoteClient {
    /// Sends what waits for `device` now, after what is being sent to it.
    pub(crate) async fn send_files_now(self: Arc<Self>, device: DeviceId) {
        let turn = self.file_turn(device);
        // On its own: who waits for it may stop waiting.
        let sending = tokio::spawn(async move {
            let _turn = turn.lock_owned().await;
            self.send_files(device).await;
        });
        let _ = sending.await;
    }

    /// The same for a round, which doesn't wait, and only if nothing is sent
    /// to that device already.
    pub(super) fn send_waiting_files(self: &Arc<Self>, device: DeviceId) {
        let Ok(turn) = self.file_turn(device).try_lock_owned() else {
            return;
        };
        let client = self.clone();
        tokio::spawn(async move {
            let _turn = turn;
            client.send_files(device).await;
        });
    }

    fn file_turn(&self, device: DeviceId) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.file_turns).entry(device).or_default().clone()
    }

    async fn send_files(&self, device: DeviceId) {
        let of = device.to_hex();
        let store = self.store().clone();
        let waiting = tokio::task::spawn_blocking(move || store.read(device_files::sent)).await;
        let Ok(Ok(waiting)) = waiting else {
            return;
        };
        // The small ones first: one that is too much for the connection may
        // break it off each time, and would hold up all others.
        let mut waiting = waiting;
        waiting.sort_by_key(|file| file.file.bytes);
        for file in waiting {
            if file.file.device != of
                || !matches!(file.problem, None | Some(FileProblem::NeedsUpdate))
            {
                continue;
            }
            let id = file.file.id;
            let before = file.problem;
            let offer = FileOffer {
                id,
                name: file.file.name,
                info: PartInfo {
                    bytes: file.file.bytes,
                    sha256: file.sha256,
                },
                note: file.file.note,
                chat_title: file.file.chat_title,
                agent: file.file.agent,
            };
            match self.offer_file(device, offer).await {
                Offered::Arrived => {
                    if let Some(arrived) = lock(&self.awaited_files).get_mut(&id) {
                        *arrived = true;
                    }
                    let removed = self
                        .store()
                        .write(move |ctx| device_files::remove_sent(ctx, id))
                        .await;
                    // A copy that stays goes with the next start.
                    if removed.is_ok()
                        && let Some(core) = self.core.upgrade()
                    {
                        let _ = tokio::fs::remove_dir_all(core.files.sent(id)).await;
                    }
                }
                Offered::Problem(problem) => {
                    if before != Some(problem) {
                        let _ = self
                            .store()
                            .write(move |ctx| device_files::set_problem(ctx, id, Some(problem)))
                            .await;
                    }
                }
                Offered::Later => {}
                Offered::Away => return,
            }
        }
    }

    async fn offer_file(&self, device: DeviceId, offer: FileOffer) -> Offered {
        let Some(core) = self.core.upgrade() else {
            return Offered::Later;
        };
        let (of, id) = (device.to_hex(), offer.id);
        let (folder, info) = (core.files.clone(), offer.info.clone());
        let bytes = info.bytes;
        drop(core);
        // A copy that is gone or cut off can never arrive whole.
        let store = self.store().clone();
        let whole = on_disk(move || {
            let file = store.read(|conn| device_files::sent_one(conn, id))?;
            let file = file.filter(|file| file.file.device == of);
            Ok(file.map(|file| {
                let path = folder.sent_file(&file.file);
                let whole = std::fs::metadata(&path)
                    .is_ok_and(|meta| meta.is_file() && meta.len() == bytes);
                (path, whole)
            }))
        })
        .await;
        let copy = match whole {
            Ok(Some((path, true))) => path,
            Ok(Some((_, false))) => return Offered::Problem(FileProblem::Broken),
            // Deleted meanwhile.
            _ => return Offered::Later,
        };
        let Ok(body) = serde_json::to_value(AppMessage::OfferFile { offer }) else {
            return Offered::Later;
        };
        let reply = PeerClient::new(self.mesh.clone(), device, WHOLE)
            .app(body)
            .await;
        match reply {
            Ok(reply) => match serde_json::from_value(reply) {
                Ok(Reply::Done) => Offered::Arrived,
                Ok(Reply::FileRefused { problem }) => Offered::Problem(problem),
                // It may be this device's copy that changed: then each try
                // would send all of it for nothing.
                Ok(Reply::Failed { .. }) => {
                    let now = on_disk(move || {
                        let mut file = std::fs::File::open(copy).map_err(file_error)?;
                        hash_to(&mut file, &mut std::io::sink())
                    })
                    .await;
                    match now {
                        Ok(now) if now != info => Offered::Problem(FileProblem::Broken),
                        _ => Offered::Later,
                    }
                }
                _ => Offered::Later,
            },
            Err(ProtocolError::Remote(said)) if said.ends_with(super::UNKNOWN_MESSAGE) => {
                Offered::Problem(FileProblem::NeedsUpdate)
            }
            // It answered, or not in time.
            Err(ProtocolError::Remote(_)) => Offered::Later,
            Err(_) => Offered::Away,
        }
    }

    /// Whether a file waits for `device`: a resting one is told of it too.
    pub(super) async fn has_files_for(&self, device: DeviceId) -> bool {
        let (store, of) = (self.store().clone(), device.to_hex());
        let waiting = tokio::task::spawn_blocking(move || store.read(device_files::sent)).await;
        matches!(waiting, Ok(Ok(files))
            if files.iter().any(|f| f.file.device == of && f.problem.is_none()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_keeps_room_and_says_why_it_refuses() {
        let gb = 1u64 << 30;
        assert_eq!(refused(true, 0, Some(2 * gb), gb), None);
        assert_eq!(
            refused(true, 0, Some(2 * gb - 1), gb),
            Some(FileProblem::NoSpace)
        );
        assert_eq!(
            refused(true, device_files::MAX_WAITING, Some(9 * gb), 1),
            Some(FileProblem::TooMany)
        );
        // The switch comes first: a device that takes none says nothing else.
        assert_eq!(
            refused(false, device_files::MAX_WAITING, Some(0), 1),
            Some(FileProblem::NotTaken)
        );
    }
}
