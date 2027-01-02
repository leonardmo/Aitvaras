//! Chunked transfers of attachments. A staged original is available only
//! to the device handling that particular send. A sent original is served
//! by the chat's owner using the row, never a path supplied by a peer.

use aitvaras_contain::Caught;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::{AttachmentRef, transcript::Row};
use aitvaras_chat::attachments::{Attachments, MAX_FILE_BYTES, clean_name};
use aitvaras_mesh::{DeviceId, Mesh};
use aitvaras_model::{
    ChatId, InvocationId, Mode, ProjectId, Provenance, Risk, Tool, ToolDefinition, ToolError,
    ToolOutput, Trigger,
};
use aitvaras_peer::PeerClient;
use aitvaras_policy::ToolCall;
use aitvaras_store::{Store, StoreError, chats, devices, mirrors, ops, turns};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

use super::client::RemoteClient;
use super::devices::DeviceLink;
use super::wire::{
    Action, AppMessage, AttachmentChunk, AttachmentRequest, OfferedAttachment, PartInfo, Reply,
};
use crate::accounts::AgentPick;
use crate::turn_flow::SendTiming;
use crate::{ChatMode, Core, CoreError};

pub(crate) const CHUNK: usize = 512 * 1024;
pub(crate) const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_FILES: usize = 32;
const MAX_SEND: u64 = 400 * 1024 * 1024;
const READ_TOOL: &str = "chat.attachment.share";
const WRITE_TOOL: &str = "chat.attachment.receive";

const MAX_READ_LEASES: usize = 64;

pub(crate) type ReadLeases = Arc<Mutex<HashMap<Uuid, ReadLease>>>;

pub(crate) struct ReadLease {
    from: DeviceId,
    request: AttachmentRequest,
    expires: tokio::time::Instant,
}

pub(super) type Offers = Mutex<HashMap<Uuid, SendOffer>>;

pub(super) struct SendOffer {
    device: DeviceId,
    files: OfferedFiles,
}

struct StopOffering<'a>(&'a Offers, Uuid);

impl Drop for StopOffering<'_> {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.1);
    }
}

/// A temporary directory, removed after an error, cancellation or use.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let path = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let _ = std::fs::remove_dir_all(path);
        });
    }
}

struct Staged {
    store: Attachments,
    ids: Vec<Uuid>,
}

impl Drop for Staged {
    fn drop(&mut self) {
        let store = self.store.clone();
        let ids = std::mem::take(&mut self.ids);
        tokio::task::spawn_blocking(move || {
            for id in ids {
                let _ = store.discard(id);
            }
        });
    }
}

pub(super) async fn discard_staged(store: Attachments, ids: Vec<Uuid>) {
    let _ = tokio::task::spawn_blocking(move || {
        for id in ids {
            let _ = store.discard(id);
        }
    })
    .await;
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::Invalid {
        message: message.into(),
    }
}

pub(crate) fn file_error(error: std::io::Error) -> CoreError {
    CoreError::Storage {
        message: error.to_string(),
    }
}

pub(crate) async fn on_disk<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::from(Caught::from(e)))?
}

pub(crate) fn hash_hex(hash: &[u8]) -> String {
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) async fn file_info(path: &Path, max: u64) -> Result<PartInfo, CoreError> {
    let mut file = tokio::fs::File::open(path).await.map_err(file_error)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    let mut bytes = 0;
    loop {
        let n = file.read(&mut buffer).await.map_err(file_error)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if bytes > max {
            return Err(invalid("The file is too large to transfer."));
        }
        hash.update(&buffer[..n]);
    }
    Ok(PartInfo {
        bytes,
        sha256: hash_hex(&hash.finalize()),
    })
}

pub(crate) async fn file_chunk(path: &Path, total: u64, offset: u64) -> Result<Reply, CoreError> {
    if offset > total {
        return Err(invalid("The requested offset is past the end."));
    }
    let mut file = tokio::fs::File::open(path).await.map_err(file_error)?;
    if file.metadata().await.map_err(file_error)?.len() != total {
        return Err(invalid("The file size changed during transfer."));
    }
    file.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(file_error)?;
    let mut data = vec![0; CHUNK.min((total - offset) as usize)];
    file.read_exact(&mut data).await.map_err(file_error)?;
    Ok(Reply::Chunk {
        data: STANDARD.encode(data),
        total,
    })
}

pub(crate) async fn download_into<F: Future<Output = Result<Reply, CoreError>> + Send>(
    info: &PartInfo,
    max: u64,
    output: &mut (impl AsyncWrite + Unpin),
    mut pull: impl FnMut(u64) -> F + Send,
) -> Result<(), CoreError> {
    if info.bytes > max {
        return Err(invalid("The offered file is too large."));
    }
    let mut offset = 0;
    let mut hash = Sha256::new();
    loop {
        let Reply::Chunk { data, total } = pull(offset).await? else {
            return Err(invalid("The other device sent an unexpected answer."));
        };
        if total != info.bytes || data.len() > CHUNK.div_ceil(3) * 4 {
            return Err(invalid("The file size changed during transfer."));
        }
        let chunk = STANDARD
            .decode(data)
            .map_err(|_| invalid("A broken piece arrived."))?;
        if chunk.len() != CHUNK.min((total - offset) as usize) {
            return Err(invalid("A piece arrived with the wrong size."));
        }
        offset += chunk.len() as u64;
        hash.update(&chunk);
        output.write_all(&chunk).await.map_err(file_error)?;
        output.flush().await.map_err(file_error)?;
        if offset == total {
            break;
        }
    }
    if hash_hex(&hash.finalize()) != info.sha256 {
        return Err(invalid("What arrived doesn't match what was offered."));
    }
    Ok(())
}

pub(crate) async fn download_file<F: Future<Output = Result<Reply, CoreError>> + Send>(
    path: &Path,
    info: &PartInfo,
    max: u64,
    pull: impl FnMut(u64) -> F + Send,
) -> Result<(), CoreError> {
    if info.bytes > max {
        return Err(invalid("The offered file is too large."));
    }
    let folder = path
        .parent()
        .ok_or_else(|| invalid("Missing attachment folder."))?;
    tokio::fs::create_dir_all(folder)
        .await
        .map_err(file_error)?;
    let mut file = tokio::fs::File::create_new(path)
        .await
        .map_err(file_error)?;
    download_into(info, max, &mut file, pull).await?;
    file.sync_all().await.map_err(file_error)?;
    Ok(())
}

async fn call(
    mesh: Arc<dyn Mesh>,
    peer: DeviceId,
    message: AppMessage,
) -> Result<Reply, CoreError> {
    let value =
        serde_json::to_value(message).map_err(|_| invalid("Invalid attachment request."))?;
    let value = PeerClient::new(mesh, peer, Duration::from_secs(10))
        .app(value)
        .await
        .map_err(|e| CoreError::Unreachable {
            message: e.to_string(),
        })?;
    match serde_json::from_value(value).map_err(|_| invalid("Invalid attachment reply."))? {
        Reply::Failed { error } => Err(error),
        reply => Ok(reply),
    }
}

async fn read_db<T: Send + 'static>(
    store: &Store,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, StoreError> + Send + 'static,
) -> Result<T, CoreError> {
    let store = store.clone();
    on_disk(move || Ok(store.read(f)?)).await
}

pub(super) async fn peer_allowed(store: &Store, peer: DeviceId) -> Result<(), CoreError> {
    let standing = read_db(store, move |conn| devices::standing(conn, &peer.to_hex())).await?;
    if standing != devices::Standing::Paired {
        return Err(CoreError::not_found("device"));
    }
    Ok(())
}

/// Once the files are here: the user may have unpaired the device meanwhile
/// or withdrawn that it may use this one (D35).
pub(super) async fn still_allowed(store: &Store, peer: DeviceId) -> Result<(), CoreError> {
    peer_allowed(store, peer).await?;
    if crate::access::may_use(store, peer).await {
        Ok(())
    } else {
        Err(crate::access::not_allowed())
    }
}

impl RemoteClient {
    pub(super) async fn attachment_chunk(
        &self,
        from: DeviceId,
        transfer: Uuid,
        attachment: Uuid,
        offset: u64,
    ) -> Result<Reply, CoreError> {
        peer_allowed(self.store(), from).await?;
        let (path, total) = self
            .attachment_offers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&transfer)
            .filter(|offer| offer.device == from)
            .and_then(|offer| offer.files.get(&attachment).cloned())
            .ok_or_else(|| CoreError::not_found("attachment"))?;
        file_chunk(&path, total, offset).await
    }

    pub(crate) async fn send_with_attachments(
        self: &Arc<Self>,
        core: &Core,
        device: DeviceId,
        chat: ChatId,
        text: String,
        ids: Vec<Uuid>,
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        let text = text.trim().to_owned();
        validate_text(&text)?;
        let store = core.chats().attachments().clone();
        let prepared = prepare_files(&store, &ids, None).await?;
        let behind = super::outbox::behind(self.store(), device, chat).await?;
        if !behind && self.link(&device) != Some(DeviceLink::Offline) {
            match self
                .offer_attachments(core, device, chat, text.clone(), prepared, true, timing)
                .await
            {
                Ok(()) => {
                    discard_staged(store, ids).await;
                    return Ok(());
                }
                Err(error) if self.link(&device) != Some(DeviceLink::Offline) => return Err(error),
                // The owner deduplicates by the staged IDs if it accepted
                // the message but went away before acknowledging it.
                Err(_) => {}
            }
        }
        self.keep_attachments(core, device, chat, text, ids, timing)
            .await
    }

    pub(super) async fn deliver_attachments(
        self: &Arc<Self>,
        device: DeviceId,
        message: &turns::Outgoing,
    ) -> Result<(), CoreError> {
        let core = self
            .core
            .upgrade()
            .ok_or_else(|| CoreError::not_found("device"))?;
        let prepared = prepare_files(
            core.chats().attachments(),
            &message.attachments,
            Some(message.id),
        )
        .await?;
        self.offer_attachments(
            &core,
            device,
            message.chat,
            message.text.clone(),
            prepared,
            false,
            super::outbox::kept_timing(message),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn offer_attachments(
        self: &Arc<Self>,
        core: &Core,
        device: DeviceId,
        chat: ChatId,
        text: String,
        prepared: (Vec<OfferedAttachment>, OfferedFiles),
        live_send: bool,
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        let (attachments, files) = prepared;
        let client = self.clone();
        audit(core, READ_TOOL, Some(chat), None, device, async move {
            let transfer = Uuid::new_v4();
            client
                .attachment_offers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(transfer, SendOffer { device, files });
            let _offered = StopOffering(&client.attachment_offers, transfer);
            match client
                .act(
                    device,
                    Action::SendMessageWithAttachments {
                        live_send,
                        chat: chat.to_string(),
                        text,
                        transfer,
                        attachments,
                        timing,
                    },
                )
                .await?
            {
                Reply::Done => Ok(()),
                _ => Err(invalid("The other device sent an unexpected answer.")),
            }
        })
        .await
    }
}

/// A chat to start on another device, as the user set it up.
pub(crate) struct NewChat {
    pub project: String,
    pub agent: AgentPick,
    pub text: String,
    pub mode: Option<ChatMode>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub worktree: bool,
    /// The chat it stands under (#595).
    pub parent: Option<String>,
}

impl NewChat {
    fn action(self, transfer: Uuid, attachments: Vec<OfferedAttachment>) -> Action {
        Action::StartChatWithOptions {
            project: self.project,
            agent: self.agent.agent,
            text: self.text,
            mode: self.mode,
            model: self.model,
            effort: self.effort,
            account: self.agent.account,
            worktree: self.worktree,
            transfer,
            attachments,
            parent: self.parent,
            attempt: None,
        }
    }
}

impl RemoteClient {
    /// Starts a chat on `device` with this device's staged files `ids`.
    /// They stay staged unless the chat exists there afterwards.
    pub(crate) async fn start_with_options(
        self: &Arc<Self>,
        core: &Core,
        device: DeviceId,
        chat: NewChat,
        ids: Vec<Uuid>,
    ) -> Result<String, CoreError> {
        validate_text(&chat.text)?;
        let started = |reply| match reply {
            Reply::Created { id } => Ok(id),
            _ => Err(invalid("The other device sent an unexpected answer.")),
        };
        if ids.is_empty() {
            let action = chat.action(Uuid::nil(), Vec::new());
            return started(self.act(device, action).await?);
        }
        let project = crate::core::project_id(&chat.project)?;
        let store = core.chats().attachments().clone();
        let (attachments, files) = prepare_files(&store, &ids, None).await?;
        let client = self.clone();
        let id = audit(core, READ_TOOL, None, Some(project), device, async move {
            let transfer = Uuid::new_v4();
            client
                .attachment_offers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(transfer, SendOffer { device, files });
            let _offered = StopOffering(&client.attachment_offers, transfer);
            started(
                client
                    .act(device, chat.action(transfer, attachments))
                    .await?,
            )
        })
        .await?;
        discard_staged(store, ids).await;
        Ok(id)
    }
}

/// The other side of [`RemoteClient::start_with_options`]: fetches the files,
/// then starts the chat as if the user had done it here.
pub(super) async fn receive_start(
    core: &Arc<Core>,
    mesh: Arc<dyn Mesh>,
    from: DeviceId,
    id: Option<ChatId>,
    chat: NewChat,
    (transfer, attachments): (Uuid, Vec<OfferedAttachment>),
) -> Result<String, CoreError> {
    validate_text(&chat.text)?;
    if attachments.is_empty() {
        return core.start_new_chat(id, chat, &[]).await;
    }
    validate_offer(&attachments)?;
    peer_allowed(core.store(), from).await?;
    let project = crate::core::project_id(&chat.project)?;
    let _slot = receive_slot(core)?;
    let receiver = core.clone();
    audit(core, WRITE_TOOL, None, Some(project), from, async move {
        let staged = fetch_offered(&receiver, mesh, from, transfer, attachments).await?;
        still_allowed(receiver.store(), from).await?;
        let ids: Vec<String> = staged.ids.iter().map(Uuid::to_string).collect();
        receiver.start_new_chat(id, chat, &ids).await
    })
    .await
}

fn receive_slot(core: &Core) -> Result<tokio::sync::SemaphorePermit<'_>, CoreError> {
    core.attachment_receives
        .try_acquire()
        .map_err(|_| invalid("Too many attachments are arriving. Try again shortly."))
}

/// Fetches and checks every offered file. They are discarded again unless a
/// message takes them.
async fn fetch_offered(
    core: &Core,
    mesh: Arc<dyn Mesh>,
    from: DeviceId,
    transfer: Uuid,
    attachments: Vec<OfferedAttachment>,
) -> Result<Staged, CoreError> {
    let store = core.chats().attachments().clone();
    let scratch = Scratch(
        store
            .root()
            .join("incoming")
            .join(Uuid::new_v4().to_string()),
    );
    let mut staged = Staged {
        store,
        ids: Vec::new(),
    };
    let deadline = tokio::time::Instant::now() + TRANSFER_TIMEOUT;
    for attachment in attachments {
        let path = scratch.0.join(attachment.id.to_string());
        tokio::time::timeout_at(
            deadline,
            download_file(&path, &attachment.info, MAX_FILE_BYTES, |offset| {
                call(
                    mesh.clone(),
                    from,
                    AppMessage::StagedAttachmentChunk {
                        transfer,
                        attachment: attachment.id,
                        offset,
                    },
                )
            }),
        )
        .await
        .map_err(|_| invalid("The attachments did not arrive in time."))??;
        let store = staged.store.clone();
        let stored = on_disk(move || {
            let file = std::fs::File::open(path).map_err(file_error)?;
            store
                .stage_download(&attachment.name, file)
                .map_err(|e| invalid(e.to_string()))
        })
        .await?;
        staged.ids.push(stored.id);
    }
    Ok(staged)
}

type OfferedFiles = HashMap<Uuid, (PathBuf, u64)>;

async fn prepare_files(
    store: &Attachments,
    ids: &[Uuid],
    kept: Option<Uuid>,
) -> Result<(Vec<OfferedAttachment>, OfferedFiles), CoreError> {
    if ids.len() > MAX_FILES || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Err(invalid(
            "There are too many attachments or one is listed twice.",
        ));
    }
    let mut files = HashMap::new();
    let mut attachments = Vec::new();
    for &id in ids {
        let store = store.clone();
        let path = on_disk(move || {
            match kept {
                Some(delivery) => store.outgoing(delivery, id),
                None => store.staged(id),
            }
            .map_err(|e| invalid(e.to_string()))
        })
        .await?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid("Invalid attachment name."))?
            .to_owned();
        let info = file_info(&path, MAX_FILE_BYTES).await?;
        files.insert(id, (path, info.bytes));
        attachments.push(OfferedAttachment { id, name, info });
    }
    validate_offer(&attachments)?;
    Ok((attachments, files))
}

fn validate_text(text: &str) -> Result<(), CoreError> {
    if text.trim() == "/compact" {
        return Err(invalid(
            "/compact can't carry attachments. Send it on its own.",
        ));
    }
    if text.trim().len() > aitvaras_chat::MAX_MESSAGE_BYTES {
        return Err(invalid(format!(
            "Messages can be at most {} KB.",
            aitvaras_chat::MAX_MESSAGE_BYTES / 1024
        )));
    }
    Ok(())
}

fn validate_offer(attachments: &[OfferedAttachment]) -> Result<(), CoreError> {
    let mut ids = HashSet::new();
    let mut total = 0;
    if attachments.is_empty() || attachments.len() > MAX_FILES {
        return Err(invalid("Invalid number of attachments."));
    }
    for attachment in attachments {
        if attachment.info.bytes > MAX_FILE_BYTES || !ids.insert(attachment.id) {
            return Err(invalid("An attachment is too large or listed twice."));
        }
        total += attachment.info.bytes;
    }
    if total > MAX_SEND {
        return Err(invalid("The attachments are too large to send together."));
    }
    Ok(())
}

pub(super) struct IncomingSend {
    pub chat: String,
    pub text: String,
    pub transfer: Uuid,
    pub attachments: Vec<OfferedAttachment>,
    pub live_send: bool,
    pub timing: SendTiming,
}

pub(super) async fn receive_send(
    core: &Arc<Core>,
    mesh: Arc<dyn Mesh>,
    from: DeviceId,
    send: IncomingSend,
) -> Result<(), CoreError> {
    let IncomingSend {
        chat,
        text,
        transfer,
        attachments,
        live_send,
        timing,
    } = send;
    validate_offer(&attachments)?;
    validate_text(&text)?;
    peer_allowed(core.store(), from).await?;
    let chat: ChatId = chat.parse().map_err(|_| CoreError::not_found("chat"))?;
    // A caller cannot consume a delivery ID chosen by a different device
    // or chat. Retries with the same staged IDs use the same delivery ID.
    // One that arrived has arrived, whatever became of the chat since.
    let mut hash = Sha256::new();
    hash.update(b"aitvaras attachment delivery");
    hash.update(from.to_hex().as_bytes());
    hash.update(chat.as_bytes());
    for attachment in &attachments {
        hash.update(attachment.id.as_bytes());
    }
    let id = Uuid::from_slice(&hash.finalize()[..16]).expect("first 16 bytes");
    if read_db(core.store(), move |conn| turns::was_delivered(conn, id)).await? {
        return Ok(());
    }
    let record = read_db(core.store(), move |conn| chats::get(conn, chat))
        .await?
        .ok_or_else(|| CoreError::not_found("chat"))?;
    let project = record.project;
    if record.archived
        && !read_db(core.store(), move |conn| {
            ops::project_is_live(conn, project)
        })
        .await?
    {
        return Err(CoreError::not_found("project"));
    }
    if record.archived || record.status == chats::ChatStatus::Moving {
        return Err(invalid("This chat is archived or moving."));
    }
    let _slot = receive_slot(core)?;
    let receiver = core.clone();
    audit(
        core,
        WRITE_TOOL,
        Some(chat),
        Some(record.project),
        from,
        async move {
            let staged = fetch_offered(&receiver, mesh, from, transfer, attachments).await?;
            still_allowed(receiver.store(), from).await?;
            receiver
                .chats()
                .deliver_with(
                    chat,
                    id,
                    &text,
                    staged.ids.clone(),
                    live_send.then_some(record.stop_revision),
                    timing.into(),
                )
                .await?;
            Ok(())
        },
    )
    .await
}

fn in_row(json: &str, id: Uuid) -> Option<AttachmentRef> {
    let Row::User { attachments, .. } = serde_json::from_str(json).ok()? else {
        return None;
    };
    attachments
        .into_iter()
        .find(|attachment| attachment.id == id)
}

fn own_ref(
    conn: &rusqlite::Connection,
    chat: ChatId,
    seq: u64,
    id: Uuid,
) -> Result<AttachmentRef, StoreError> {
    chats::range(conn, chat, seq, seq)?
        .first()
        .and_then(|row| in_row(&row.json, id))
        .ok_or(StoreError::NotFound("attachment"))
}

pub(crate) async fn serve_chat(
    core: &Core,
    from: DeviceId,
    mut request: AttachmentRequest,
) -> Result<Reply, CoreError> {
    peer_allowed(core.store(), from).await?;
    let chat = request
        .chat
        .parse::<ChatId>()
        .map_err(|_| CoreError::not_found("chat"))?;
    let asker = from.to_hex();
    let chunk = request.chunk.take();
    if let Some(chunk) = &chunk {
        let leases = core
            .attachment_reads
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !leases.get(&chunk.lease).is_some_and(|lease| {
            lease.from == from
                && lease.request == request
                && lease.expires > tokio::time::Instant::now()
        }) {
            return Err(CoreError::not_found("attachment"));
        }
    }
    let AttachmentRequest {
        seq,
        attachment: id,
        mirror,
        ..
    } = request;
    let (project, attachment) = read_db(core.store(), move |conn| {
        let record = chats::get(conn, chat)?.ok_or(StoreError::NotFound("chat"))?;
        if mirror && !crate::mirrors::may_have(conn, record.project, &asker)? {
            return Err(StoreError::NotFound("attachment"));
        }
        Ok((record.project, own_ref(conn, chat, seq, id)?))
    })
    .await?;
    let store = core.chats().attachments().clone();
    let bytes = attachment.bytes;
    let name = attachment.name.clone();
    if bytes > MAX_FILE_BYTES {
        return Err(invalid("The file is too large to transfer."));
    }
    let path = on_disk(move || {
        store
            .original(chat, &attachment)
            .ok_or_else(|| CoreError::not_found("attachment"))
    })
    .await?;
    if let Some(chunk) = chunk {
        return file_chunk(&path, bytes, chunk.offset).await;
    }
    let read_leases = core.attachment_reads.clone();
    audit(
        core,
        READ_TOOL,
        Some(chat),
        Some(project),
        from,
        async move {
            let info = file_info(&path, MAX_FILE_BYTES).await?;
            if info.bytes != bytes {
                return Err(invalid("The attachment no longer matches the transcript."));
            }
            let lease = Uuid::new_v4();
            let mut leases = read_leases.lock().unwrap_or_else(|e| e.into_inner());
            let now = tokio::time::Instant::now();
            leases.retain(|_, lease| lease.expires > now);
            if leases.len() >= MAX_READ_LEASES
                && let Some(oldest) = leases
                    .iter()
                    .min_by_key(|(_, lease)| lease.expires)
                    .map(|(&id, _)| id)
            {
                leases.remove(&oldest);
            }
            leases.insert(
                lease,
                ReadLease {
                    from,
                    request,
                    expires: now + TRANSFER_TIMEOUT,
                },
            );
            Ok(Reply::AttachmentInfo { lease, name, info })
        },
    )
    .await
}

pub(crate) async fn open_local(
    core: &Core,
    chat: ChatId,
    seq: u64,
    id: Uuid,
) -> Result<String, CoreError> {
    let store = core.chats().attachments().clone();
    let attachment = read_db(core.store(), move |conn| own_ref(conn, chat, seq, id)).await?;
    on_disk(move || {
        store
            .original(chat, &attachment)
            .map(|path| path.to_string_lossy().into_owned())
            .ok_or_else(|| CoreError::not_found("attachment"))
    })
    .await
}

pub(crate) async fn open_mirror(
    core: &Core,
    client: &RemoteClient,
    chat: ChatId,
    seq: u64,
    id: Uuid,
) -> Result<String, CoreError> {
    let (owner, attachment) = read_db(core.store(), move |conn| {
        let mirror = mirrors::get(conn, chat)?.ok_or(StoreError::NotFound("mirror"))?;
        let attachment = mirrors::range(conn, chat, seq, seq)?
            .first()
            .and_then(|row| in_row(&row.json, id))
            .ok_or(StoreError::NotFound("attachment"))?;
        Ok((mirror.head.owner, attachment))
    })
    .await?;
    let owner = DeviceId::from_hex(&owner).ok_or_else(|| CoreError::not_found("device"))?;
    open_remote(
        client,
        core.chats().attachments(),
        owner,
        chat,
        seq,
        id,
        Some(attachment),
    )
    .await
}

/// Downloads to a temporary file and publishes the local path only after
/// verification. The mirror reference supplies the expected size.
pub(crate) async fn open_remote(
    client: &RemoteClient,
    store: &Attachments,
    owner: DeviceId,
    chat: ChatId,
    seq: u64,
    id: Uuid,
    mirror: Option<AttachmentRef>,
) -> Result<String, CoreError> {
    peer_allowed(client.store(), owner).await?;
    let dir = store
        .root()
        .join("cache")
        .join(owner.to_hex())
        .join(chat.to_string())
        .join(id.to_string());
    if let Some(reference) = &mirror {
        let path = dir.join(clean_name(&reference.name));
        if tokio::fs::metadata(&path)
            .await
            .is_ok_and(|meta| meta.len() == reference.bytes)
        {
            return Ok(path.to_string_lossy().into_owned());
        }
    }
    let mirrored = mirror.is_some();
    let request = move |chunk| AppMessage::ChatAttachment {
        request: AttachmentRequest {
            chat: chat.to_string(),
            seq,
            attachment: id,
            chunk,
            mirror: mirrored,
        },
    };
    let Reply::AttachmentInfo { lease, name, info } =
        call(client.mesh.clone(), owner, request(None)).await?
    else {
        return Err(invalid("The other device sent an unexpected answer."));
    };
    if info.bytes > MAX_FILE_BYTES
        || mirror
            .as_ref()
            .is_some_and(|reference| reference.bytes != info.bytes || reference.name != name)
    {
        return Err(invalid("The attachment does not match the transcript."));
    }
    let name = clean_name(&name);
    let path = dir.join(&name);
    if file_info(&path, MAX_FILE_BYTES)
        .await
        .is_ok_and(|cached| cached == info)
    {
        return Ok(path.to_string_lossy().into_owned());
    }
    let core = client
        .core
        .upgrade()
        .ok_or_else(|| CoreError::not_found("device"))?;
    let root = store.root().to_owned();
    let mesh = client.mesh.clone();
    audit(&core, WRITE_TOOL, Some(chat), None, owner, async move {
        let scratch = Scratch(root.join("incoming").join(Uuid::new_v4().to_string()));
        let temp = scratch.0.join(name);
        tokio::time::timeout(
            TRANSFER_TIMEOUT,
            download_file(&temp, &info, MAX_FILE_BYTES, |offset| {
                call(
                    mesh.clone(),
                    owner,
                    request(Some(AttachmentChunk { lease, offset })),
                )
            }),
        )
        .await
        .map_err(|_| invalid("The attachment did not arrive in time."))??;
        tokio::fs::create_dir_all(dir).await.map_err(file_error)?;
        tokio::fs::rename(temp, &path).await.map_err(file_error)?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await
}

/// A cross-device transfer is an effect on both devices. A private,
/// per-invocation tool carries the already scoped operation through policy
/// without advertising network file access to agents.
async fn audit<T: Send + 'static>(
    core: &Core,
    name: &str,
    chat: Option<ChatId>,
    project: Option<ProjectId>,
    peer: DeviceId,
    operation: impl Future<Output = Result<T, CoreError>> + Send + 'static,
) -> Result<T, CoreError> {
    let title = if name == READ_TOOL {
        "Share a chat attachment with a paired device"
    } else {
        "Receive a chat attachment from a paired device"
    };
    let what = Audited {
        name,
        title: title.into(),
        input: serde_json::Value::Null,
        chat,
        project,
        reference: format!("attachment transfer with device {}", peer.to_hex()),
    };
    audited(core, what, operation).await
}

/// What the policy and the activity log hear about one transfer.
pub(crate) struct Audited<'a> {
    pub name: &'a str,
    pub title: String,
    pub input: serde_json::Value,
    pub chat: Option<ChatId>,
    pub project: Option<ProjectId>,
    pub reference: String,
}

pub(crate) async fn audited<T: Send + 'static>(
    core: &Core,
    what: Audited<'_>,
    operation: impl Future<Output = Result<T, CoreError>> + Send + 'static,
) -> Result<T, CoreError> {
    let Audited {
        name,
        title,
        input,
        chat,
        project,
        reference,
    } = what;
    let output = Arc::new(Mutex::new(None));
    let finished = output.clone();
    let tool = Arc::new(AttachmentTool {
        definition: ToolDefinition {
            name: name.into(),
            title: title.clone(),
            description: title,
            risk: Risk::ReversibleWrite,
            input_schema: serde_json::json!({"type": "object"}),
            annotations: None,
            always_asks: false,
        },
        operation: Mutex::new(Some(Box::pin(async move {
            let result = operation.await;
            let status = result
                .as_ref()
                .map(|_| ())
                .map_err(|e| ToolError::Failed(e.to_string()));
            *finished.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
            status
        }))),
    });
    let outcome = core
        .engine()
        .invoke_tool(
            InvocationId::new(core.store().ids().as_ref()),
            tool,
            ToolCall {
                tool: name.into(),
                input,
                project,
                provenance: Provenance {
                    chat,
                    input: Some(reference),
                    trigger: Trigger::User,
                    ..Provenance::default()
                },
                chat_mode: false,
                mode: Mode::Auto,
            },
        )
        .await?;
    if let Some(result) = output.lock().unwrap_or_else(|e| e.into_inner()).take() {
        return result;
    }
    Err(invalid(outcome.message_for_agent()))
}

type TransferTask = Pin<Box<dyn Future<Output = Result<(), ToolError>> + Send>>;

struct AttachmentTool {
    definition: ToolDefinition,
    operation: Mutex<Option<TransferTask>>,
}

impl std::fmt::Debug for AttachmentTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttachmentTool").finish_non_exhaustive()
    }
}

#[async_trait]
impl Tool for AttachmentTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _: &serde_json::Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let task = self
            .operation
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or_else(|| ToolError::Failed("This attachment transfer already ran.".into()))?;
        task.await?;
        Ok(ToolOutput {
            summary: self.describe(&input),
            detail: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;

    #[tokio::test]
    async fn oversized_offer_never_requests_a_chunk() {
        let info = PartInfo {
            bytes: MAX_FILE_BYTES + 1,
            sha256: String::new(),
        };
        let mut bytes = Vec::new();
        let error = download_into(&info, MAX_FILE_BYTES, &mut bytes, |_| {
            panic!("an oversized offer must fail before any file bytes are fetched");
            #[allow(unreachable_code)]
            ready(Ok(Reply::Done))
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("too large"));
        assert!(bytes.is_empty());
    }

    #[tokio::test]
    async fn same_size_tampering_fails_sha256_verification() {
        let info = PartInfo {
            bytes: 3,
            sha256: hash_hex(&Sha256::digest(b"abc")),
        };
        let mut bytes = Vec::new();
        let offered = |chunk: &[u8]| Reply::Chunk {
            data: STANDARD.encode(chunk),
            total: 3,
        };
        let error = download_into(&info, MAX_FILE_BYTES, &mut bytes, |_| {
            ready(Ok(offered(b"xyz")))
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("doesn't match"));
        bytes.clear();
        download_into(&info, MAX_FILE_BYTES, &mut bytes, |_| {
            ready(Ok(offered(b"abc")))
        })
        .await
        .expect("the original bytes pass");
        assert_eq!(bytes, b"abc");
    }

    #[test]
    fn old_text_only_actions_do_not_parse_sends_with_attachments() {
        #[derive(serde::Deserialize)]
        #[serde(tag = "type", rename_all = "camelCase")]
        enum OldAction {
            SendMessage { chat: String, text: String },
        }
        let plain = Action::SendMessage {
            chat: "chat".into(),
            text: "hello".into(),
            timing: SendTiming::AfterTurn,
        };
        let decoded: OldAction =
            serde_json::from_value(serde_json::to_value(plain).expect("encode"))
                .expect("old action remains supported");
        let OldAction::SendMessage { chat, text } = decoded;
        assert_eq!((chat.as_str(), text.as_str()), ("chat", "hello"));
        let with_files = Action::SendMessageWithAttachments {
            live_send: true,
            chat,
            text,
            transfer: Uuid::nil(),
            attachments: Vec::new(),
            timing: SendTiming::default(),
        };
        assert!(
            serde_json::from_value::<OldAction>(serde_json::to_value(with_files).expect("encode"))
                .is_err()
        );
    }
}
