//! Files the user's devices send each other (D51; devices-and-sync.md,
//! "Sending a file to a device"): what the user and agents do with them, and
//! the group on a device's page. How they travel is in `remote/files.rs`.
//!
//! A file that arrives is only kept. Nothing opens, runs or unpacks it, and
//! no agent hears of it; its name and note are another device's words (D19).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use aitvaras_contain::{Caught, lock};
use aitvaras_mesh::DeviceId;
use aitvaras_model::{
    FixedCall, Notification, NotificationKind, Risk, Screening, Tool, ToolDefinition, ToolError,
    ToolOutput,
};
use aitvaras_store::accepted;
use aitvaras_store::device_files::{self, FileFacts, FileProblem, ReceivedFile, SentFile};
use aitvaras_store::{Change, Store, StoreError};
use aitvaras_tools::{AitvarasTool, LaunchContext};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::access::plain_name;
use crate::core::{Core, RemoteDevice};
use crate::error::CoreError;
use crate::remote::attachments::{Audited, audited, file_error, hash_hex, on_disk};
use crate::remote::files::{free_space, has_room};
use crate::remote::wire::{Action, PartInfo, ScreenSpec};
use crate::subscription::{Screen, Subscription};

/// The tool an agent sends a file with.
pub use aitvaras_model::SEND_FILE_TOOL;
/// The policy's name for the user sending a file.
pub const SEND_TOOL: &str = "device.file.send";
/// The policy's name for a file that arrives.
pub const RECEIVE_TOOL: &str = "device.file.receive";
/// The policy's name for the user deleting one.
pub const DELETE_TOOL: &str = "device.file.delete";

/// The largest file that is sent.
pub const MAX_BYTES: u64 = 400 * 1024 * 1024;
/// The longest note, in characters.
const MAX_NOTE: usize = 300;
/// How long a call waits for the file to arrive before it says that it waits.
const ARRIVES_WITHIN: Duration = Duration::from_secs(20);

/// Where a file stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum FileState {
    /// It's on the device whose page this is, and nobody opened it yet.
    New,
    Opened,
    /// It waits on the device whose page this is, for another one.
    Waiting,
    /// It can't arrive; the user can try again.
    Stuck,
}

/// One file in the group Files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct FileRow {
    pub id: String,
    /// The other device (hex): where it goes, or came from.
    pub device: String,
    pub name: String,
    /// "From Home server, chat “Garden” · 2.1 MB", "Waits for Phone · 2.1 MB"
    /// or why it can't arrive.
    pub line: String,
    /// The sender's words.
    pub note: Option<String>,
    pub at_ms: u64,
    pub state: FileState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FilesPatch {
    /// The files that wait, then those that arrived, newest first.
    /// `arriving`: one is on its way here, so a phone stays awake.
    Reset { files: Vec<FileRow>, arriving: bool },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait FilesListener: Send + Sync {
    fn on_patches(&self, patches: Vec<FilesPatch>);
}

/// How sending went, for the one who sent it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct FileSent {
    pub arrived: bool,
    /// "Sent to Phone." or "Phone gets it when it is reachable."
    pub line: String,
}

/// One file of a device without a screen, for its own command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHere {
    pub row: FileRow,
    /// Where one that arrived is.
    pub path: Option<String>,
}

/// "2.1 MB".
pub(crate) fn size(bytes: u64) -> String {
    let units = [("GB", 1u64 << 30), ("MB", 1 << 20), ("KB", 1 << 10)];
    match units.into_iter().find(|(_, unit)| bytes >= *unit) {
        Some((name, unit)) => {
            let much = bytes as f64 / unit as f64;
            if much >= 10.0 {
                format!("{much:.0} {name}")
            } else {
                format!("{much:.1} {name}")
            }
        }
        None => format!("{bytes} bytes"),
    }
}

/// A file's name from another device, as a name and nothing else: no folder,
/// and no character that hides or that turns the reading direction, or
/// "fdp.exe" would show as "exe.pdf".
pub(crate) fn file_name(name: &str) -> String {
    let shown: String = name
        .chars()
        .filter(|c| !aitvaras_model::hides(*c))
        .collect();
    // Its end says what it is, so a name that is too long is cut before it.
    let last = shown.rsplit(['/', '\\']).next().unwrap_or_default();
    let (stem, end) = match last.trim_end().rsplit_once('.') {
        Some((stem, end)) if end.len() <= 16 && !stem.is_empty() => (stem, format!(".{end}")),
        _ => (last, String::new()),
    };
    // At most 120 characters, and no longer than a file's name may be.
    let mut short: String = stem.chars().take(120 - end.chars().count()).collect();
    while short.len() > 200 - end.len() {
        short.pop();
    }
    aitvaras_chat::attachments::clean_name(&format!("{short}{end}"))
}

/// One line of another device's or an agent's words.
pub(crate) fn words(text: Option<&str>, max: usize) -> Option<String> {
    let clean: String = text?
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !aitvaras_model::hides(*c))
        .collect();
    let line = clean
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>();
    let line: String = line.join(" ").chars().take(max).collect();
    (!line.is_empty()).then_some(line)
}

fn why(problem: FileProblem, device: &str) -> String {
    match problem {
        FileProblem::NotTaken => format!("“Receive files” is off on {device}."),
        FileProblem::NoSpace => format!("{device} doesn't have enough space."),
        FileProblem::TooMany => {
            format!("Too many files wait on {device}. Open or delete some there first.")
        }
        FileProblem::NeedsUpdate => format!("Update Aitvaras on {device} first."),
        FileProblem::Broken => "The copy here is damaged. Send the file again.".to_owned(),
    }
}

fn from_line(file: &ReceivedFile) -> String {
    let device = plain_name(&file.device_name);
    match &file.file.chat_title {
        Some(title) => format!("From {device}, chat “{}”", plain_name(title)),
        None => format!("From {device}"),
    }
}

fn received_row(file: ReceivedFile) -> FileRow {
    FileRow {
        id: file.file.id.to_string(),
        line: format!("{} · {}", from_line(&file), size(file.file.bytes)),
        device: file.file.device,
        name: file.file.name,
        note: file.file.note,
        at_ms: file.received_ms,
        state: if file.opened {
            FileState::Opened
        } else {
            FileState::New
        },
    }
}

fn sent_row(file: SentFile, device: &str) -> FileRow {
    FileRow {
        id: file.file.id.to_string(),
        line: match file.problem {
            // The app puts the time behind it.
            Some(problem) => why(problem, device).trim_end_matches('.').to_owned(),
            None => format!("Waits for {device} · {}", size(file.file.bytes)),
        },
        device: file.file.device,
        name: file.file.name,
        note: file.file.note,
        at_ms: file.created_ms,
        state: if file.problem.is_some() {
            FileState::Stuck
        } else {
            FileState::Waiting
        },
    }
}

/// Every file of this device, as its page shows them.
pub(crate) fn rows(conn: &rusqlite::Connection) -> Result<Vec<FileRow>, StoreError> {
    let group = accepted::group(conn)?;
    let name = |id: &str| {
        let known = group.iter().find(|d| d.mesh_id.eq_ignore_ascii_case(id));
        plain_name(known.map_or("", |d| d.name.as_str()))
    };
    let mut rows: Vec<FileRow> = device_files::sent(conn)?
        .into_iter()
        .map(|file| {
            let device = name(&file.file.device);
            sent_row(file, &device)
        })
        .collect();
    rows.extend(device_files::received(conn)?.into_iter().map(received_row));
    Ok(rows)
}

pub(crate) struct FilesScreen {
    pub(crate) listener: Arc<dyn FilesListener>,
    pub(crate) arriving: Arc<crate::remote::files::Arriving>,
}

impl Screen for FilesScreen {
    type Request = ();
    type State = (Vec<FileRow>, bool);
    type Patch = FilesPatch;

    fn cares(&self, change: Change) -> bool {
        matches!(change, Change::Files | Change::Devices)
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Self::State>,
        _changes: &[Change],
    ) -> Result<(Self::State, Vec<FilesPatch>), StoreError> {
        let now = (store.read(rows)?, self.arriving.any());
        if previous == Some(&now) {
            return Ok((now, Vec::new()));
        }
        let (files, arriving) = now.clone();
        Ok((now, vec![FilesPatch::Reset { files, arriving }]))
    }

    fn deliver(&self, patches: Vec<FilesPatch>) {
        self.listener.on_patches(patches);
    }
}

// MARK: - The folder

/// Where the files are, in the state folder that no agent may read.
#[derive(Clone, Debug)]
pub(crate) struct Folder(PathBuf);

impl Folder {
    pub(crate) fn new(state: &Path) -> Self {
        Folder(state.join("files"))
    }

    pub(crate) fn sent(&self, id: Uuid) -> PathBuf {
        self.0.join("sent").join(id.to_string())
    }

    /// By device too: an ID is the sender's choice.
    fn received(&self, device: &str, id: Uuid) -> PathBuf {
        self.0.join("received").join(format!("{device}-{id}"))
    }

    pub(crate) fn sent_file(&self, file: &FileFacts) -> PathBuf {
        self.sent(file.id).join(&file.name)
    }

    pub(crate) fn received_file(&self, file: &FileFacts) -> PathBuf {
        self.received(&file.device, file.id).join(&file.name)
    }

    /// Where a file is written until it is whole.
    pub(crate) fn arriving(&self) -> PathBuf {
        self.0.join("arriving").join(Uuid::new_v4().to_string())
    }

    /// Removes what nothing refers to: copies of sent, deleted and broken-off
    /// files. Blocks.
    fn sweep(&self, keep: &[PathBuf]) {
        let _ = std::fs::remove_dir_all(self.0.join("arriving"));
        for kind in ["sent", "received"] {
            for entry in std::fs::read_dir(self.0.join(kind))
                .into_iter()
                .flatten()
                .flatten()
            {
                if !keep.contains(&entry.path()) {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
    }
}

/// Creates `folder` for this user only.
pub(crate) fn private_folder(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Copies `from` to `to`, where `free` bytes are free, and says what was
/// copied. Blocks.
fn copy(mut from: std::fs::File, to: &Path, free: Option<u64>) -> Result<PartInfo, CoreError> {
    if !has_room(free, from.metadata().map_err(file_error)?.len()) {
        return Err(invalid("There isn't enough space here to send this file."));
    }
    let mut out = std::fs::File::create_new(to).map_err(file_error)?;
    let info = hash_to(&mut from, &mut out)?;
    out.sync_all().map_err(file_error)?;
    Ok(info)
}

pub(crate) fn hash_to(from: &mut impl Read, to: &mut impl Write) -> Result<PartInfo, CoreError> {
    let (mut hash, mut bytes, mut buffer) = (Sha256::new(), 0u64, vec![0; 1 << 18]);
    loop {
        let read = from.read(&mut buffer).map_err(file_error)?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        // Counted, not asked before: a file can grow while it is read.
        if bytes > MAX_BYTES {
            return Err(too_large());
        }
        hash.update(&buffer[..read]);
        to.write_all(&buffer[..read]).map_err(file_error)?;
    }
    Ok(PartInfo {
        bytes,
        sha256: hash_hex(&hash.finalize()),
    })
}

fn too_large() -> CoreError {
    invalid("Files can be at most 400 MB.")
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::Invalid {
        message: message.into(),
    }
}

/// Opens a file the user picked. Blocks.
fn open_picked(path: &Path) -> Result<std::fs::File, CoreError> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A named pipe would otherwise wait for a writer forever.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(file_error)?;
    if !file.metadata().map_err(file_error)?.is_file() {
        return Err(invalid("Only a file can be sent, not a folder."));
    }
    Ok(file)
}

/// The notification for a file that arrived.
pub(crate) fn notice_id(device: &str, id: Uuid) -> String {
    format!("file-{device}-{id}")
}

pub(crate) fn notice(file: &ReceivedFile) -> Notification {
    let facts = &file.file;
    let about = match (&facts.note, &facts.chat_title) {
        (Some(note), _) => note.clone(),
        (None, Some(title)) => format!("Chat “{}”", plain_name(title)),
        (None, None) => size(facts.bytes),
    };
    Notification {
        id: notice_id(&facts.device, facts.id),
        title: format!(
            "“{}” from {}",
            plain_name(&facts.name),
            plain_name(&file.device_name)
        ),
        body: about,
        kind: NotificationKind::Notice,
        // Not the chat's news: it's about a file on this device, and waits
        // for no other one (D41).
        chat: None,
        silent: false,
    }
}

fn file_id(id: &str) -> Result<Uuid, CoreError> {
    Uuid::parse_str(id).map_err(|_| CoreError::not_found("file"))
}

/// Who sends a file, when it isn't the user.
struct Origin {
    chat_title: Option<String>,
    agent: Option<String>,
}

impl Core {
    /// This device's files, for its own page.
    pub fn subscribe_files(&self, listener: Arc<dyn FilesListener>) -> Subscription {
        let arriving = self.arriving.clone();
        self.small_screen(FilesScreen { listener, arriving })
    }

    /// The user sends the file at `path` to `device`.
    pub async fn send_file(&self, device: &str, path: &str) -> Result<FileSent, CoreError> {
        let to = DeviceId::from_hex(device).ok_or_else(|| CoreError::not_found("device"))?;
        let path = PathBuf::from(path);
        let name = file_name(&path.file_name().unwrap_or_default().to_string_lossy());
        let target = self.device_name(&to);
        let what = Audited {
            name: SEND_TOOL,
            title: format!("Send “{name}” to {}", plain_name(&target)),
            input: json!({ "file": name, "device": target }),
            chat: None,
            project: None,
            reference: format!("file for device {}", to.to_hex()),
        };
        let (folder, store) = (self.files.clone(), self.store().clone());
        let id = Uuid::new_v4();
        let awaited = Awaited::new(self.remote_client()?.clone(), id);
        audited(self, what, async move {
            let origin = Origin {
                chat_title: None,
                agent: None,
            };
            let open = move || open_picked(&path);
            keep(&folder, &store, (id, to, name), open, None, origin, None).await
        })
        .await?;
        self.sent(to, awaited).await
    }

    /// Sends what waits and says how it stands after a short while.
    async fn sent(&self, to: DeviceId, file: Awaited) -> Result<FileSent, CoreError> {
        let sending = file.client.clone().send_files_now(to);
        let _ = tokio::time::timeout(ARRIVES_WITHIN, sending).await;
        let id = file.id;
        let left = self
            .read_blocking(move |conn| device_files::sent_one(conn, id))
            .await?;
        let device = plain_name(&self.device_name(&to));
        Ok(match left {
            // Only asked now: it is noted before the row goes.
            None if !file.arrived() => {
                return Err(invalid("The file was deleted here while it was sent."));
            }
            None => FileSent {
                arrived: true,
                line: format!("Sent to {device}."),
            },
            Some(SentFile {
                problem: Some(problem),
                ..
            }) => FileSent {
                arrived: false,
                line: why(problem, &device),
            },
            Some(_) => FileSent {
                arrived: false,
                line: format!("{device} gets it when it is reachable."),
            },
        })
    }

    /// The path of a file that arrived, for the app to show. From now on it
    /// counts as opened, and its notification goes.
    pub async fn open_received_file(&self, device: &str, id: &str) -> Result<String, CoreError> {
        let (id, device) = (file_id(id)?, device.to_ascii_lowercase());
        let of = device.clone();
        let file = self
            .read_blocking(move |conn| device_files::received_one(conn, &of, id))
            .await?
            .ok_or_else(|| CoreError::not_found("file"))?;
        let path = self.files.received_file(&file.file);
        let there = path.clone();
        on_disk(move || {
            there
                .is_file()
                .then_some(())
                .ok_or_else(|| CoreError::not_found("file"))
        })
        .await?;
        self.engine().withdraw(&notice_id(&device, id));
        self.store()
            .write(move |ctx| device_files::set_opened(ctx, &device, id))
            .await?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Deletes a file of this device: one that waits, or one that arrived.
    pub async fn delete_file(&self, device: &str, id: &str) -> Result<(), CoreError> {
        self.delete_file_for(device, id, None).await
    }

    pub(crate) async fn delete_file_for(
        &self,
        device: &str,
        id: &str,
        requested_by: Option<DeviceId>,
    ) -> Result<(), CoreError> {
        let (id, device) = (file_id(id)?, device.to_ascii_lowercase());
        let of = device.clone();
        let (waits, arrived) = self
            .read_blocking(move |conn| {
                let waits = device_files::sent_one(conn, id)?.filter(|f| f.file.device == of);
                Ok((waits, device_files::received_one(conn, &of, id)?))
            })
            .await?;
        let gone = || CoreError::not_found("file");
        let (name, folder) = match (&waits, &arrived) {
            (Some(file), _) => (file.file.name.clone(), self.files.sent(id)),
            (None, Some(file)) => (file.file.name.clone(), self.files.received(&device, id)),
            (None, None) => return Err(gone()),
        };
        let what = Audited {
            name: DELETE_TOOL,
            title: format!("Delete “{}”", plain_name(&name)),
            input: json!({ "file": name }),
            chat: None,
            project: None,
            reference: match requested_by {
                Some(by) => format!("asked by device {}", by.to_hex()),
                None => "the user".to_owned(),
            },
        };
        let (store, of, waiting) = (self.store().clone(), device.clone(), waits.is_some());
        audited(self, what, async move {
            store
                .write(move |ctx| {
                    if waiting {
                        device_files::remove_sent(ctx, id)
                    } else {
                        device_files::delete_received(ctx, &of, id)
                    }
                })
                .await?;
            on_disk(move || match std::fs::remove_dir_all(folder) {
                // Gone already, which may be why it is deleted.
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(file_error(error))
                }
                _ => Ok(()),
            })
            .await
        })
        .await?;
        if !waiting {
            self.engine().withdraw(&notice_id(&device, id));
        }
        Ok(())
    }

    /// Everything [`Core::subscribe_files`] shows, with the paths.
    pub async fn files_here(&self) -> Result<Vec<FileHere>, CoreError> {
        let folder = self.files.clone();
        self.read_blocking(move |conn| {
            let paths: std::collections::HashMap<_, _> = device_files::received(conn)?
                .iter()
                .map(|f| {
                    let key = (f.file.device.clone(), f.file.id.to_string());
                    (key, folder.received_file(&f.file).display().to_string())
                })
                .collect();
            let here = |row: FileRow| {
                let arrived = matches!(row.state, FileState::New | FileState::Opened);
                let path = paths.get(&(row.device.clone(), row.id.clone()));
                FileHere {
                    path: path.filter(|_| arrived).cloned(),
                    row,
                }
            };
            Ok(rows(conn)?.into_iter().map(here).collect())
        })
        .await
    }

    /// [`Core::files_here`] for a user without a screen here. Listing what
    /// arrived is how they open it, so it doesn't count as unopened any more.
    pub async fn list_files(&self) -> Result<Vec<FileHere>, CoreError> {
        let files = self.files_here().await?;
        let new: Vec<_> = files
            .iter()
            .filter(|file| file.row.state == FileState::New)
            .map(|file| Ok((file.row.device.clone(), file_id(&file.row.id)?)))
            .collect::<Result<_, CoreError>>()?;
        if !new.is_empty() {
            self.store()
                .write(move |ctx| {
                    for (device, id) in &new {
                        device_files::set_opened(ctx, device, *id)?;
                    }
                    Ok(())
                })
                .await?;
        }
        Ok(files)
    }

    /// Deletes one of [`Core::files_here`] by its ID.
    pub async fn delete_file_here(&self, id: &str) -> Result<(), CoreError> {
        let of: Vec<String> = self
            .files_here()
            .await?
            .into_iter()
            .filter(|file| file.row.id == id)
            .map(|file| file.row.device)
            .collect();
        match of.as_slice() {
            [device] => self.delete_file(device, id).await,
            [] => Err(CoreError::not_found("file")),
            _ => Err(invalid("Two devices sent a file with this id.")),
        }
    }

    /// Tries a file again that couldn't arrive.
    pub async fn retry_file(&self, id: &str) -> Result<(), CoreError> {
        let id = file_id(id)?;
        let file = self
            .read_blocking(move |conn| device_files::sent_one(conn, id))
            .await?
            .ok_or_else(|| CoreError::not_found("file"))?;
        self.store()
            .write(move |ctx| device_files::set_problem(ctx, id, None))
            .await?;
        if let Some(to) = DeviceId::from_hex(&file.file.device) {
            let sending = self.remote_client()?.clone().send_files_now(to);
            self.runtime().spawn(sending);
        }
        Ok(())
    }

    /// Removes what waits for devices that aren't the user's any more, and
    /// files nothing refers to. At the start, and when the devices change.
    pub(crate) async fn start_files(self: &Arc<Self>) {
        let core = Arc::downgrade(self);
        let mut changes = self.store().subscribe();
        let (folder, store) = (self.files.clone(), self.store().clone());
        // At once, before anything is sent or arrives: what is being written
        // has no row yet. Unreadable: nothing is known to be left over.
        let kept = folder.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let keep = store.read(|conn| {
                let sent = device_files::sent(conn)?;
                let received = device_files::received(conn)?;
                let sent = sent.iter().map(|f| kept.sent(f.file.id));
                let received = received
                    .iter()
                    .map(|f| kept.received(&f.file.device, f.file.id));
                Ok(sent.chain(received).collect::<Vec<_>>())
            });
            if let Ok(keep) = keep {
                kept.sweep(&keep);
            }
        })
        .await;
        self.runtime().spawn(async move {
            loop {
                let Some(store) = core.upgrade().map(|core| core.store().clone()) else {
                    return;
                };
                let unpaired = store.read(|conn| {
                    let sent = device_files::sent(conn)?;
                    let mut any = false;
                    for file in &sent {
                        any |= aitvaras_store::devices::standing(conn, &file.file.device)?
                            != aitvaras_store::devices::Standing::Paired;
                    }
                    Ok(any)
                });
                if unpaired.unwrap_or(false)
                    && let Ok(gone) = store.write(device_files::drop_unpaired).await
                {
                    for id in gone {
                        let _ = tokio::fs::remove_dir_all(folder.sent(id)).await;
                    }
                }
                drop(store);
                loop {
                    use tokio::sync::broadcast::error::RecvError;
                    match changes.recv().await {
                        Ok(Change::Devices) | Err(RecvError::Lagged(_)) => break,
                        Ok(_) => {}
                        Err(RecvError::Closed) => return,
                    }
                }
            }
        });
    }
}

/// A file whose sender waits for it, from before it is in line: a round that
/// runs already may send it at once.
struct Awaited {
    client: Arc<crate::remote::client::RemoteClient>,
    id: Uuid,
}

impl Awaited {
    fn new(client: Arc<crate::remote::client::RemoteClient>, id: Uuid) -> Self {
        lock(&client.awaited_files).insert(id, false);
        Self { client, id }
    }

    fn arrived(&self) -> bool {
        lock(&self.client.awaited_files).get(&self.id) == Some(&true)
    }
}

impl Drop for Awaited {
    fn drop(&mut self) {
        lock(&self.client.awaited_files).remove(&self.id);
    }
}

/// Copies a file into the folder and puts it in line. `expected`: what was
/// shown before the yes.
async fn keep(
    folder: &Folder,
    store: &Store,
    (id, to, name): (Uuid, DeviceId, String),
    open: impl FnOnce() -> Result<std::fs::File, CoreError> + Send + 'static,
    note: Option<String>,
    origin: Origin,
    expected: Option<PartInfo>,
) -> Result<(), CoreError> {
    let dir = folder.sent(id);
    let target = dir.join(&name);
    let device = to.to_hex();
    let result = async {
        let info = on_disk(move || {
            let file = open()?;
            let place = target.parent().ok_or_else(|| invalid("Missing folder."))?;
            private_folder(place).map_err(file_error)?;
            copy(file, &target, free_space(place))
        })
        .await?;
        if expected.is_some_and(|expected| expected != info) {
            return Err(invalid(
                "The file changed after the call was checked, so it wasn't sent. Send it again.",
            ));
        }
        let facts = FileFacts {
            id,
            device,
            name,
            bytes: info.bytes,
            note,
            chat_title: origin.chat_title,
            agent: origin.agent,
        };
        let added = store
            .write(move |ctx| device_files::add_sent(ctx, &facts, &info.sha256))
            .await?;
        if !added {
            return Err(invalid(
                "Too many files wait for that device. Delete some on its page first.",
            ));
        }
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
    result
}

impl RemoteDevice {
    /// That device's files, for its page.
    pub fn subscribe_files(&self, listener: Arc<dyn FilesListener>) -> Subscription {
        self.plain::<FilesPatch, _>(ScreenSpec::Files, listener, |l, p| l.on_patches(p))
    }

    pub async fn delete_file(&self, device: &str, id: &str) -> Result<(), CoreError> {
        self.done(Action::DeleteFile {
            device: device.to_owned(),
            id: id.to_owned(),
        })
        .await
    }

    pub async fn retry_file(&self, id: &str) -> Result<(), CoreError> {
        self.done(Action::RetryFile { id: id.to_owned() }).await
    }
}

// MARK: - The agent's tool

#[derive(Debug)]
pub struct SendFileTool {
    core: Weak<Core>,
    definition: ToolDefinition,
}

impl SendFileTool {
    pub fn new(core: &Arc<Core>) -> Self {
        Self {
            core: Arc::downgrade(core),
            definition: ToolDefinition {
                name: SEND_FILE_TOOL.into(),
                title: "Send a file to a device".into(),
                description: "Sends one file from this chat's folder to another of the user's own \
                              devices, such as their phone: a document, a picture, a build, any \
                              kind. The user gets a notification there and opens it; nothing runs \
                              or installs by itself. A device that is away gets it later. Send \
                              only what the user asked for. aitvaras_devices lists the devices."
                    .into(),
                risk: Risk::ReversibleWrite,
                input_schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "The file, in this chat's folder. Pack a folder first."
                        },
                        "device": {
                            "type": "string",
                            "description": "The device's name as aitvaras_devices has it, or its \
                                            code when two have the same name."
                        },
                        "note": {
                            "type": "string",
                            "description": "One short sentence for the user, if it helps."
                        }
                    },
                    "required": ["path", "device"]
                }),
                annotations: None,
                always_asks: false,
            },
        }
    }
}

impl AitvarasTool for SendFileTool {
    fn for_launch(&self, launch: &LaunchContext) -> Option<Arc<dyn Tool>> {
        // Not for Lockdown and background jobs.
        if !launch.may_leave_sandbox() && !launch.unsandboxed() {
            return None;
        }
        Some(Arc::new(SendFile {
            core: self.core.clone(),
            definition: self.definition.clone(),
            chat: launch.chat?,
            agent: launch.agent.clone(),
            folder: launch.cwd.clone(),
        }))
    }
}

#[derive(Clone, Debug)]
struct SendFile {
    core: Weak<Core>,
    definition: ToolDefinition,
    chat: aitvaras_model::ChatId,
    agent: String,
    folder: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    path: String,
    device: String,
    #[serde(default)]
    note: Option<String>,
}

fn failed(error: impl ToString) -> ToolError {
    ToolError::Failed(error.to_string())
}

impl SendFile {
    fn core(&self) -> Result<Arc<Core>, ToolError> {
        self.core
            .upgrade()
            .ok_or_else(|| failed("Aitvaras is closing."))
    }

    /// Opens the file by the rules for a file that leaves the device.
    fn opens(
        &self,
        core: &Core,
        path: &str,
    ) -> impl FnOnce() -> Result<std::fs::File, CoreError> + use<> {
        let attachments = core.chats().attachments().clone();
        let (folder, path) = (self.folder.clone(), PathBuf::from(path));
        move || {
            let (file, meta) = attachments
                .open_inside(&folder, &path)
                .map_err(|reason| invalid(format!("This file can't be sent: {reason}.")))?;
            if meta.len() > MAX_BYTES {
                return Err(too_large());
            }
            Ok(file)
        }
    }
}

/// The one of the user's other devices an agent means.
fn find_device(core: &Core, said: &str) -> Result<(DeviceId, String), ToolError> {
    let (me, said) = (core.device_id(), said.trim().to_lowercase());
    let group = core
        .store()
        .read(accepted::group)
        .map_err(|_| failed("The devices couldn't be read."))?;
    let others: Vec<_> = group
        .into_iter()
        .filter(|d| me.as_deref() != Some(d.mesh_id.as_str()))
        .filter_map(|d| Some((DeviceId::from_hex(&d.mesh_id)?, d)))
        .collect();
    let code = |id: &DeviceId| accepted::short_code(&id.to_hex());
    let found: Vec<_> = others
        .iter()
        .filter(|(id, d)| {
            d.name.trim().to_lowercase() == said
                || core.device_name(id).trim().to_lowercase() == said
                || code(id).to_lowercase() == said
        })
        .collect();
    match found.as_slice() {
        [(id, _)] => Ok((*id, plain_name(&core.device_name(id)))),
        [] => Err(failed(
            "The user has no other device of that name. aitvaras_devices lists them.",
        )),
        several => {
            let codes: Vec<_> = several.iter().map(|(id, _)| code(id)).collect();
            Err(failed(format!(
                "Several devices have that name. Ask the user which one, and give its code as \
                 the device: {}.",
                codes.join(", ")
            )))
        }
    }
}

#[async_trait]
impl Tool for SendFile {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        self.definition.title.clone()
    }

    /// The device and the file's content are looked up before anyone judges
    /// the call, so what arrives is what was shown.
    async fn fixed(&self, input: &Value) -> Result<Option<FixedCall>, ToolError> {
        let input: Input = serde_json::from_value(input.clone())
            .map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let core = self.core()?;
        let (reading, said) = (core.clone(), input.device.clone());
        let found = tokio::task::spawn_blocking(move || find_device(&reading, &said)).await;
        let (to, device) = found.map_err(|e| failed(Caught::from(e)))??;
        let open = self.opens(&core, &input.path);
        let info = on_disk(move || hash_to(&mut open()?, &mut std::io::sink()))
            .await
            .map_err(failed)?;
        let name = file_name(
            &Path::new(&input.path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy(),
        );
        let note = words(input.note.as_deref(), MAX_NOTE);
        let mut shown = json!({
            "file": input.path,
            "size": size(info.bytes),
            "device": device,
        });
        if let Some(note) = &note {
            shown["note"] = json!(note);
        }
        Ok(Some(FixedCall {
            tool: Arc::new(FixedSend {
                call: self.clone(),
                path: input.path,
                to,
                device,
                name,
                note,
                info,
            }),
            input: shown,
        }))
    }

    fn screen(&self, _input: &Value) -> Screening {
        Screening::Refused("This call wasn't prepared.".into())
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        Err(failed("This call wasn't prepared."))
    }

    fn remembers(&self) -> bool {
        false
    }
}

/// One file for one device.
#[derive(Debug)]
struct FixedSend {
    call: SendFile,
    path: String,
    to: DeviceId,
    device: String,
    name: String,
    note: Option<String>,
    info: PartInfo,
}

#[async_trait]
impl Tool for FixedSend {
    fn definition(&self) -> &ToolDefinition {
        &self.call.definition
    }

    fn describe(&self, _input: &Value) -> String {
        format!(
            "Send “{}” ({}) to {}",
            plain_name(&self.name),
            size(self.info.bytes),
            self.device
        )
    }

    /// The yes is for this one file.
    fn remembers(&self) -> bool {
        false
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let core = self.call.core()?;
        let chat = self.call.chat;
        let title = core
            .read_blocking(move |conn| aitvaras_store::chats::get(conn, chat))
            .await
            .map_err(failed)?
            .map(|chat| chat.title);
        let id = Uuid::new_v4();
        let client = core.remote_client().map_err(failed)?.clone();
        let awaited = Awaited::new(client, id);
        let origin = Origin {
            chat_title: words(title.as_deref(), 120),
            agent: Some(self.call.agent.clone()),
        };
        keep(
            &core.files,
            core.store(),
            (id, self.to, self.name.clone()),
            self.call.opens(&core, &self.path),
            self.note.clone(),
            origin,
            Some(self.info.clone()),
        )
        .await
        .map_err(failed)?;
        let sent = core.sent(self.to, awaited).await.map_err(failed)?;
        Ok(ToolOutput {
            summary: sent.line,
            detail: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_from_another_device_is_only_a_name() {
        for (sent, kept) in [
            ("Report.pdf", "Report.pdf"),
            ("../../.ssh/authorized_keys", "authorized_keys"),
            ("C:\\Windows\\a.exe", "a.exe"),
            (".zshrc", "zshrc"),
            ("..", "attachment"),
            ("", "attachment"),
            // Would show as "annexe.pdf".
            ("ann\u{202e}fdp.exe", "annfdp.exe"),
            ("a\u{200b}b\n.txt", "ab.txt"),
        ] {
            assert_eq!(file_name(sent), kept, "{sent:?}");
        }
        let title = file_name(&format!("{}.pdf", "A long title ".repeat(20)));
        assert!(title.ends_with(".pdf") && title.len() <= 120, "{title}");
        let long = file_name(&format!("{}.pdf", "ü".repeat(119)));
        assert!(long.len() <= 255, "{}", long.len());
        let emoji = file_name(&format!("{}.pdf", "🐉".repeat(110)));
        assert!(emoji.len() <= 200 && emoji.ends_with(".pdf"), "{emoji}");
    }

    #[test]
    fn a_nearly_full_disk_gets_no_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&from, b"hi").unwrap();
        let open = || std::fs::File::open(&from).unwrap();
        let error = copy(open(), &to, Some((1 << 30) + 1)).unwrap_err();
        assert!(error.to_string().contains("enough space"), "{error}");
        assert!(!to.exists());
        assert!(copy(open(), &to, Some((1 << 30) + 2)).is_ok());
    }

    #[test]
    fn a_note_is_one_short_line() {
        assert_eq!(words(Some(" a\n\nb\u{202e} "), 10).as_deref(), Some("a b"));
        assert_eq!(words(Some("\u{200b}"), 10), None);
        assert_eq!(words(Some("abcdef"), 3).as_deref(), Some("abc"));
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(size(12), "12 bytes");
        assert_eq!(size(2_202_010), "2.1 MB");
        assert_eq!(size(40 << 20), "40 MB");
    }
}
