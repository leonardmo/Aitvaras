//! Attachments (chat.md, "Attachments"): files the user adds to a message.
//!
//! A file is first **staged**: copied into `<root>/staged/<id>/` while
//! the message is being written, so the original may move or change
//! afterwards. Sending **commits** it to the chat: the folder moves to
//! `<root>/<chat>/<id>/`, and an image gets the copy that goes to the
//! agent next to it (`scaled/`). The chat's agent may read its own folder
//! and nothing else of Aitvaras's state (`Policy::read_dirs`), so a file
//! the agent reads by path stays out of the project and its git history.
//!
//! - **What a file is** comes from its contents, never its name: PNG,
//!   JPEG, GIF and WebP images, PDFs, and other files. HEIC is refused
//!   with a hint; the apps convert it with the platform's decoder first.
//! - **Images** are scaled down to the model's native limits
//!   ([`NATIVE`]): what the provider would shrink them to anyway, with
//!   better resampling and a smaller upload. Never up. The copy is
//!   always re-encoded, which applies the camera's orientation and drops
//!   metadata such as a photo's location. The original stays, and the
//!   agent is told where, for detail.
//! - **Limits** are checked when a file is staged, so the message says
//!   which file and which limit before anything is sent.
//! - **Cleanup:** deleting a chat deletes its folder; staged files that
//!   were never sent are removed when discarded, and at startup unless a
//!   draft has them. Archived chats keep theirs, as they keep their
//!   transcript.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use aitvaras_agents::sandbox::{Host, open_for_attaching, open_inside};
use aitvaras_agents::{Attachment, AttachmentRef, SentCopy};
use aitvaras_model::ChatId;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, imageops::FilterType};
use uuid::Uuid;

/// The largest file that can be attached.
pub const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// The largest image file Aitvaras decodes to scale it.
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// The most pixels an image may have to be decoded (8000 × 8000).
pub const MAX_IMAGE_PIXELS: u64 = 64_000_000;

/// How large an image the agent gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageBudget {
    /// The longest side, in pixels.
    pub max_edge: u32,
    /// The most patches of `patch` × `patch` pixels (Claude's visual
    /// tokens).
    pub max_patches: u32,
    pub patch: u32,
    /// The largest encoded file: 5 MB in base64, the lowest per-image
    /// limit among Claude's platforms.
    pub max_bytes: u64,
}

/// Claude's native resolution from Claude 4.7 on: a long side of at most
/// 2576 px and 4784 visual tokens of 28 × 28 px. Codex gets the same,
/// which keeps a Retina screenshot near 5,000 tokens there instead of
/// about 9,000 at full size. Older Claude models shrink it further on
/// their side, at the same cost as if they had got the full size.
pub const NATIVE: ImageBudget = ImageBudget {
    max_edge: 2576,
    max_patches: 4784,
    patch: 28,
    max_bytes: 3_750_000,
};

/// Why a file can't be attached or sent.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AttachmentError {
    #[error("{name} is {size}; attachments can be at most {limit}")]
    TooLarge {
        name: String,
        size: String,
        limit: String,
    },
    #[error("{name} is a HEIC image; convert it to PNG or JPEG first")]
    Heic { name: String },
    #[error("{name} can't be read as an image")]
    BadImage { name: String },
    #[error("{name} can't be read: {reason}")]
    Unreadable { name: String, reason: String },
    #[error("that attachment is gone; attach the file again")]
    NotFound,
    #[error("attachments can't be stored: {0}")]
    Storage(String),
}

fn storage(error: std::io::Error) -> AttachmentError {
    AttachmentError::Storage(error.to_string())
}

/// A chat's attachment folder under `root`.
pub fn chat_dir(root: &Path, chat: ChatId) -> PathBuf {
    root.join(chat.to_string())
}

/// Every attachment of this device's chats, under one root folder in
/// Aitvaras's state. All methods do blocking file work; call them on the
/// blocking pool.
#[derive(Clone, Debug)]
pub struct Attachments {
    root: PathBuf,
    /// What no agent may read, so no attachment may bring in
    /// (`sandbox::open_for_attaching`).
    guard: Host,
}

impl Attachments {
    /// Without a guard: for the stored files only. It can't tell which
    /// files agents may not read, so [`Attachments::stage_file`] refuses
    /// every one.
    pub fn new(root: PathBuf) -> Self {
        let everything = Host {
            deny: vec![PathBuf::from("/")],
            ..Host::default()
        };
        Self::guarded(root, everything)
    }

    /// Refuses files from what `guard` denies agents, as the launcher's
    /// sandbox does.
    pub fn guarded(root: PathBuf, guard: Host) -> Self {
        Self { root, guard }
    }

    /// Opens a file of a chat's `folder` for another device (D51). The error
    /// is the reason.
    pub fn open_inside(
        &self,
        folder: &Path,
        path: &Path,
    ) -> Result<(std::fs::File, std::fs::Metadata), String> {
        open_inside(&self.guard, folder, path)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn staged_dir(&self, id: Uuid) -> PathBuf {
        self.root.join("staged").join(id.to_string())
    }

    fn committed_dir(&self, chat: ChatId, id: Uuid) -> PathBuf {
        chat_dir(&self.root, chat).join(id.to_string())
    }

    /// Stages a copy of the file at `path`, under its own name.
    pub fn stage_file(&self, path: &Path) -> Result<AttachmentRef, AttachmentError> {
        let name = clean_name(
            &path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        let (file, meta) = open_for_attaching(&self.guard, path).map_err(|reason| {
            AttachmentError::Unreadable {
                name: name.clone(),
                reason,
            }
        })?;
        check_size(&name, meta.len())?;
        self.stage(name, file)
    }

    /// Stages `data` as a file named `name`, such as a pasted screenshot.
    pub fn stage_data(&self, name: &str, data: &[u8]) -> Result<AttachmentRef, AttachmentError> {
        let name = clean_name(name);
        check_size(&name, data.len() as u64)?;
        self.stage(name, data)
    }

    /// Stages a file this store kept itself ([`Self::keep_outgoing`]).
    pub fn stage_kept(&self, path: &Path) -> Result<AttachmentRef, AttachmentError> {
        let name = path.file_name().ok_or(AttachmentError::NotFound)?;
        let file = std::fs::File::open(path).map_err(storage)?;
        self.stage(clean_name(&name.to_string_lossy()), file)
    }

    /// Stages a verified mesh download using the local attachment rules.
    pub fn stage_download(
        &self,
        name: &str,
        from: impl Read,
    ) -> Result<AttachmentRef, AttachmentError> {
        self.stage(clean_name(name), from)
    }

    pub fn staged(&self, id: Uuid) -> Result<PathBuf, AttachmentError> {
        only_file(&self.staged_dir(id))
    }

    pub fn outbox_dir(&self, delivery: Uuid) -> PathBuf {
        self.root.join("outbox").join(delivery.to_string())
    }

    pub fn outgoing(&self, delivery: Uuid, attachment: Uuid) -> Result<PathBuf, AttachmentError> {
        only_file(&self.outbox_dir(delivery).join(attachment.to_string()))
    }

    /// Keep a second name for the staged original until the database
    /// records the queue entry. The composer still has its copy on error.
    pub fn keep_outgoing(
        &self,
        delivery: Uuid,
        attachments: &[Uuid],
    ) -> Result<(), AttachmentError> {
        let outbox = self.outbox_dir(delivery);
        for id in attachments {
            let from = self.staged(*id)?;
            let dir = outbox.join(id.to_string());
            std::fs::create_dir_all(&dir).map_err(storage)?;
            let name = from.file_name().ok_or(AttachmentError::NotFound)?;
            std::fs::hard_link(&from, dir.join(name)).map_err(storage)?;
        }
        Ok(())
    }

    pub fn sweep_outbox(&self, keep: impl Fn(Uuid) -> bool) {
        remove_unless(&self.root.join("outbox"), keep);
    }

    /// The fixed layout used by both the agent and a chat Move.
    pub fn committed_path(
        &self,
        chat: ChatId,
        attachment: &AttachmentRef,
        scaled: bool,
    ) -> Option<PathBuf> {
        let dir = self.committed_dir(chat, attachment.id);
        if scaled {
            Some(
                dir.join("scaled")
                    .join(clean_name(&attachment.sent.as_ref()?.file)),
            )
        } else {
            Some(dir.join(clean_name(&attachment.name)))
        }
    }

    fn stage(&self, name: String, mut from: impl Read) -> Result<AttachmentRef, AttachmentError> {
        let id = Uuid::new_v4();
        let dir = self.staged_dir(id);
        std::fs::create_dir_all(&dir).map_err(storage)?;
        let target = dir.join(&name);
        let copied = (|| {
            let mut out = std::fs::File::create_new(&target)?;
            // At most one byte past the limit: a file that grew after its
            // size was checked is refused too.
            let copied = std::io::copy(&mut (&mut from).take(MAX_FILE_BYTES + 1), &mut out)?;
            out.flush()?;
            Ok::<u64, std::io::Error>(copied)
        })();
        let result = match copied {
            Ok(bytes) => check_size(&name, bytes).and_then(|()| describe(id, &name, &target)),
            Err(error) => Err(storage(error)),
        };
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        result
    }

    /// Removes a staged attachment the user took off the message.
    pub fn discard(&self, id: Uuid) -> Result<(), AttachmentError> {
        let dir = self.staged_dir(id);
        if !dir.is_dir() {
            return Err(AttachmentError::NotFound);
        }
        std::fs::remove_dir_all(dir).map_err(storage)
    }

    /// Moves staged attachments into `chat`'s folder, each image with the
    /// copy that goes to the agent, in the order given. Either all move or
    /// none: on an error the ones already moved go back to staged.
    pub fn commit(
        &self,
        chat: ChatId,
        ids: &[Uuid],
        budget: ImageBudget,
    ) -> Result<Vec<AttachmentRef>, AttachmentError> {
        let mut seen = Vec::new();
        for id in ids {
            if seen.contains(id) {
                return Err(AttachmentError::Storage(
                    "an attachment is listed twice".into(),
                ));
            }
            seen.push(*id);
            if !self.staged_dir(*id).is_dir() {
                return Err(AttachmentError::NotFound);
            }
        }
        let mut done: Vec<AttachmentRef> = Vec::new();
        for id in ids {
            match self.commit_one(chat, *id, budget) {
                Ok(attachment) => done.push(attachment),
                Err(error) => {
                    self.restore(chat, &done);
                    return Err(error);
                }
            }
        }
        Ok(done)
    }

    fn commit_one(
        &self,
        chat: ChatId,
        id: Uuid,
        budget: ImageBudget,
    ) -> Result<AttachmentRef, AttachmentError> {
        let staged = self.staged_dir(id);
        let file = only_file(&staged)?;
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut attachment = describe(id, &name, &file)?;
        let target = self.committed_dir(chat, id);
        std::fs::create_dir_all(chat_dir(&self.root, chat)).map_err(storage)?;
        std::fs::rename(&staged, &target).map_err(storage)?;
        if is_image(&attachment.media_type) {
            match scale(&target.join(&name), &target.join("scaled"), budget) {
                Ok(sent) => attachment.sent = Some(sent),
                Err(error) => {
                    let _ = std::fs::remove_dir_all(target.join("scaled"));
                    let _ = std::fs::rename(&target, &staged);
                    return Err(match error {
                        ScaleError::Image => AttachmentError::BadImage { name },
                        ScaleError::Storage(error) => storage(error),
                    });
                }
            }
        }
        Ok(attachment)
    }

    /// Moves committed attachments back to staged, such as when the turn
    /// they went with couldn't start, so the user can send them again.
    pub fn restore(&self, chat: ChatId, attachments: &[AttachmentRef]) {
        for attachment in attachments {
            let dir = self.committed_dir(chat, attachment.id);
            let _ = std::fs::remove_dir_all(dir.join("scaled"));
            let staged = self.staged_dir(attachment.id);
            if let Some(parent) = staged.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::rename(&dir, &staged);
        }
    }

    /// The file of a staged attachment, while it is staged.
    pub fn staged_file(&self, attachment: &AttachmentRef) -> Option<PathBuf> {
        let path = self
            .staged_dir(attachment.id)
            .join(clean_name(&attachment.name));
        path.is_file().then_some(path)
    }

    /// The original file of a sent attachment, while this device has it.
    pub fn original(&self, chat: ChatId, attachment: &AttachmentRef) -> Option<PathBuf> {
        let path = self
            .committed_dir(chat, attachment.id)
            .join(clean_name(&attachment.name));
        path.is_file().then_some(path)
    }

    /// What the agent gets for sent attachments: the scaled copy of an
    /// image, the file itself otherwise.
    pub fn for_agent(&self, chat: ChatId, attachments: &[AttachmentRef]) -> Vec<Attachment> {
        attachments
            .iter()
            .map(|attachment| {
                let dir = self.committed_dir(chat, attachment.id);
                let original = dir.join(clean_name(&attachment.name));
                let (path, media_type, resized) = match &attachment.sent {
                    Some(sent) => (
                        dir.join("scaled").join(clean_name(&sent.file)),
                        sent.media_type.clone(),
                        attachment
                            .width
                            .zip(attachment.height)
                            .is_some_and(|(w, h)| sent.width < w || sent.height < h),
                    ),
                    None => (original.clone(), attachment.media_type.clone(), false),
                };
                Attachment {
                    path,
                    media_type,
                    name: attachment.name.clone(),
                    original,
                    resized,
                }
            })
            .collect()
    }

    pub fn remove_committed(&self, chat: ChatId, attachments: &[AttachmentRef]) {
        for attachment in attachments {
            let _ = std::fs::remove_dir_all(self.committed_dir(chat, attachment.id));
        }
    }

    /// Deletes a chat's attachments, with the chat.
    pub fn remove_chat(&self, chat: ChatId) -> Result<(), AttachmentError> {
        match std::fs::remove_dir_all(chat_dir(&self.root, chat)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(storage(error)),
            _ => Ok(()),
        }
    }

    /// A staged attachment as it was when it was added, for a draft that
    /// is opened again.
    pub fn restage(&self, id: Uuid) -> Result<AttachmentRef, AttachmentError> {
        let path = self.staged(id)?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or(AttachmentError::NotFound)?;
        describe(id, &name, &path)
    }

    /// At startup: staged attachments no draft has (`drafted`), and the
    /// folders of chats that no longer exist here, are removed.
    pub fn sweep(&self, exists: impl Fn(ChatId) -> bool, drafted: impl Fn(Uuid) -> bool) {
        for folder in ["incoming", "cache"] {
            let _ = std::fs::remove_dir_all(self.root.join(folder));
        }
        remove_unless(&self.root.join("staged"), drafted);
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(chat) = name.to_str().and_then(|name| name.parse::<ChatId>().ok()) else {
                continue;
            };
            if !exists(chat) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Removes the folders in `dir` named by an ID that isn't kept.
fn remove_unless(dir: &Path, keep: impl Fn(Uuid) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<Uuid>().ok())
            && !keep(id)
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn check_size(name: &str, bytes: u64) -> Result<(), AttachmentError> {
    if bytes > MAX_FILE_BYTES {
        return Err(AttachmentError::TooLarge {
            name: name.to_owned(),
            size: megabytes(bytes),
            limit: megabytes(MAX_FILE_BYTES),
        });
    }
    Ok(())
}

fn megabytes(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

/// A file name that stays a name: no folders, no control characters, not
/// hidden, at most 120 characters.
pub fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .trim_start_matches('.')
        .chars()
        .take(120)
        .collect();
    if cleaned.is_empty() || cleaned == "scaled" {
        "attachment".to_owned()
    } else {
        cleaned
    }
}

/// The one file in a staged attachment's folder.
fn only_file(dir: &Path) -> Result<PathBuf, AttachmentError> {
    let entries = std::fs::read_dir(dir).map_err(|_| AttachmentError::NotFound)?;
    entries
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.is_file())
        .ok_or(AttachmentError::NotFound)
}

fn is_image(media_type: &str) -> bool {
    media_type.starts_with("image/")
}

/// What the file at `path` is, from its first bytes.
fn describe(id: Uuid, name: &str, path: &Path) -> Result<AttachmentRef, AttachmentError> {
    let unreadable = |error: std::io::Error| AttachmentError::Unreadable {
        name: name.to_owned(),
        reason: error.to_string(),
    };
    let bytes = std::fs::metadata(path).map_err(unreadable)?.len();
    let mut head = [0u8; 64];
    let read = std::fs::File::open(path)
        .and_then(|mut file| file.read(&mut head))
        .map_err(unreadable)?;
    let head = &head[..read];
    let mut attachment = AttachmentRef {
        id,
        name: name.to_owned(),
        media_type: media_type(head, name),
        bytes,
        width: None,
        height: None,
        sent: None,
    };
    if is_heic(head) {
        return Err(AttachmentError::Heic {
            name: name.to_owned(),
        });
    }
    if is_image(&attachment.media_type) {
        if bytes > MAX_IMAGE_BYTES {
            return Err(AttachmentError::TooLarge {
                name: name.to_owned(),
                size: megabytes(bytes),
                limit: format!("{} for an image", megabytes(MAX_IMAGE_BYTES)),
            });
        }
        let (width, height) = upright_size(path).ok_or_else(|| AttachmentError::BadImage {
            name: name.to_owned(),
        })?;
        if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
            return Err(AttachmentError::TooLarge {
                name: name.to_owned(),
                size: format!("{width} × {height} pixels"),
                limit: "64 megapixels".to_owned(),
            });
        }
        attachment.width = Some(width);
        attachment.height = Some(height);
    }
    Ok(attachment)
}

fn media_type(head: &[u8], name: &str) -> String {
    match image::guess_format(head) {
        Ok(ImageFormat::Png) => return "image/png".into(),
        Ok(ImageFormat::Jpeg) => return "image/jpeg".into(),
        Ok(ImageFormat::Gif) => return "image/gif".into(),
        Ok(ImageFormat::WebP) => return "image/webp".into(),
        _ => {}
    }
    if head.starts_with(b"%PDF-") {
        return "application/pdf".into();
    }
    let extension = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
    .into()
}

/// HEIC and HEIF: an ISO box `ftyp` with one of their brands.
fn is_heic(head: &[u8]) -> bool {
    head.len() >= 12
        && &head[4..8] == b"ftyp"
        && matches!(
            &head[8..12],
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1"
        )
}

fn reader(path: &Path) -> Option<ImageReader<std::io::BufReader<std::fs::File>>> {
    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(1024 * 1024 * 1024);
    reader.limits(limits);
    Some(reader)
}

/// An image's size as it should be shown: a camera's quarter turn swaps
/// the sides.
fn upright_size(path: &Path) -> Option<(u32, u32)> {
    let mut decoder = reader(path)?.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let turned = decoder.orientation().ok().is_some_and(|orientation| {
        use image::metadata::Orientation::*;
        matches!(
            orientation,
            Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH
        )
    });
    Some(if turned {
        (height, width)
    } else {
        (width, height)
    })
}

enum ScaleError {
    Image,
    Storage(std::io::Error),
}

/// The largest size within `budget` with the same proportions, never
/// larger than `width` × `height`.
pub fn fit(width: u32, height: u32, budget: ImageBudget) -> (u32, u32) {
    let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let patch = f64::from(budget.patch);
    let mut scale = 1f64
        .min(f64::from(budget.max_edge) / w.max(h))
        .min((f64::from(budget.max_patches) * patch * patch / (w * h)).sqrt());
    loop {
        let tw = ((w * scale).round() as u32).max(1);
        let th = ((h * scale).round() as u32).max(1);
        let patches = tw.div_ceil(budget.patch) * th.div_ceil(budget.patch);
        if (patches <= budget.max_patches && tw.max(th) <= budget.max_edge) || (tw == 1 && th == 1)
        {
            return (tw, th);
        }
        scale *= 0.995;
    }
}

/// Writes the copy of the image at `original` that goes to the agent into
/// `dir`: upright, within `budget`, without metadata. A JPEG stays JPEG;
/// anything else becomes PNG, or JPEG when the PNG would be too large.
fn scale(original: &Path, dir: &Path, budget: ImageBudget) -> Result<SentCopy, ScaleError> {
    let mut decoder = reader(original)
        .ok_or(ScaleError::Image)?
        .into_decoder()
        .map_err(|_| ScaleError::Image)?;
    let orientation = decoder.orientation().map_err(|_| ScaleError::Image)?;
    let was_jpeg = matches!(
        ImageReader::open(original)
            .ok()
            .and_then(|reader| reader.with_guessed_format().ok())
            .and_then(|reader| reader.format()),
        Some(ImageFormat::Jpeg)
    );
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| ScaleError::Image)?;
    image.apply_orientation(orientation);
    let (mut width, mut height) = fit(image.width(), image.height(), budget);
    let stem = original
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".into());
    loop {
        let sized = if (width, height) == (image.width(), image.height()) {
            image.clone()
        } else {
            image.resize_exact(width, height, FilterType::CatmullRom)
        };
        let mut attempts: Vec<(&str, &str, Option<u8>)> = Vec::new();
        if !was_jpeg {
            attempts.push(("png", "image/png", None));
        }
        attempts.push(("jpg", "image/jpeg", Some(90)));
        attempts.push(("jpg", "image/jpeg", Some(80)));
        for (extension, media_type, quality) in attempts {
            let bytes = encode(&sized, quality).ok_or(ScaleError::Image)?;
            if bytes.len() as u64 <= budget.max_bytes {
                std::fs::create_dir_all(dir).map_err(ScaleError::Storage)?;
                let file = format!("{}.{extension}", clean_name(&stem));
                std::fs::write(dir.join(&file), &bytes).map_err(ScaleError::Storage)?;
                return Ok(SentCopy {
                    file,
                    media_type: media_type.to_owned(),
                    width,
                    height,
                    bytes: bytes.len() as u64,
                });
            }
        }
        // Still too large: a smaller picture.
        if width <= 64 && height <= 64 {
            return Err(ScaleError::Image);
        }
        width = ((f64::from(width) * 0.85) as u32).max(1);
        height = ((f64::from(height) * 0.85) as u32).max(1);
    }
}

/// PNG with `None`, else JPEG at that quality (transparency over white).
fn encode(image: &DynamicImage, quality: Option<u8>) -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    match quality {
        None => image.write_to(&mut out, ImageFormat::Png).ok()?,
        Some(quality) => {
            let rgb = if image.color().has_alpha() {
                let rgba = image.to_rgba8();
                let mut flat = image::RgbImage::new(rgba.width(), rgba.height());
                for (from, to) in rgba.pixels().zip(flat.pixels_mut()) {
                    let alpha = u16::from(from[3]);
                    for c in 0..3 {
                        let value = (u16::from(from[c]) * alpha + 255 * (255 - alpha)) / 255;
                        to[c] = value as u8;
                    }
                }
                flat
            } else {
                image.to_rgb8()
            };
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
                .encode_image(&rgb)
                .ok()?;
        }
    }
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_never_scales_up() {
        assert_eq!(fit(800, 600, NATIVE), (800, 600));
        assert_eq!(fit(1, 1, NATIVE), (1, 1));
    }

    #[test]
    fn fit_reaches_the_cap_of_a_retina_screenshot() {
        let (w, h) = fit(3456, 2234, NATIVE);
        let patches = w.div_ceil(28) * h.div_ceil(28);
        assert!(patches <= 4784, "{w}×{h} is {patches} patches");
        assert!(patches > 4600, "{w}×{h} wastes the budget ({patches})");
        // Same proportions, within a pixel.
        let ratio = f64::from(w) / f64::from(h);
        assert!((ratio - 3456.0 / 2234.0).abs() < 0.002);
    }

    #[test]
    fn fit_limits_the_long_side_of_a_panorama() {
        let (w, h) = fit(12_000, 1_000, NATIVE);
        assert_eq!(w, 2576);
        assert_eq!(h, 215);
    }

    #[test]
    fn names_stay_names() {
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name("C:\\Users\\x\\shot.png"), "shot.png");
        assert_eq!(clean_name(".hidden"), "hidden");
        assert_eq!(clean_name("a\u{0}b\nc.txt"), "abc.txt");
        assert_eq!(clean_name(""), "attachment");
        assert_eq!(clean_name("scaled"), "attachment");
        assert_eq!(clean_name(&"x".repeat(300)).len(), 120);
    }

    #[test]
    fn heic_is_recognized_by_its_brand() {
        let mut head = vec![0, 0, 0, 24];
        head.extend_from_slice(b"ftypheic");
        head.extend_from_slice(&[0; 12]);
        assert!(is_heic(&head));
        let mut mp4 = vec![0, 0, 0, 24];
        mp4.extend_from_slice(b"ftypisom");
        mp4.extend_from_slice(&[0; 12]);
        assert!(!is_heic(&mp4));
    }
}
