//! Move only the files named by the transcript or queue. Paths are derived
//! locally from UUIDs and sanitized file names, never from a peer's manifest.

use std::collections::BTreeMap;

use aitvaras_agents::AttachmentRef;
use aitvaras_chat::attachments::{Attachments, MAX_FILE_BYTES, NATIVE, chat_dir, clean_name};
use serde::{Deserialize, Serialize};

use super::*;
use crate::remote::attachments::{download_file, file_error};

pub(super) const MAX_MANIFEST: u64 = 16 * 1024 * 1024;
const MAX_TOTAL: u64 = super::MAX_BUNDLE;

type References = BTreeMap<Uuid, AttachmentRef>;

#[derive(Deserialize, Serialize)]
struct Manifest {
    queue: Vec<Vec<AttachmentRef>>,
    /// Each original and (if present) scaled copy, in attachment ID order.
    files: Vec<PartInfo>,
}

fn add_ref(refs: &mut References, reference: AttachmentRef) -> Result<(), CoreError> {
    if reference.name != clean_name(&reference.name)
        || reference
            .sent
            .as_ref()
            .is_some_and(|sent| reference.name == "scaled" || sent.file != clean_name(&sent.file))
    {
        return Err(invalid("Invalid attachment name in the chat."));
    }
    if let Some(previous) = refs.get(&reference.id) {
        if previous != &reference {
            return Err(invalid("Conflicting references to one attachment."));
        }
    } else {
        refs.insert(reference.id, reference);
    }
    Ok(())
}

pub(super) fn references(rows: &[String]) -> Result<References, CoreError> {
    let mut refs = References::new();
    for row in rows {
        if let Row::User { attachments, .. } =
            serde_json::from_str::<Row>(row).map_err(|_| invalid("A broken transcript arrived."))?
        {
            for reference in attachments {
                add_ref(&mut refs, reference)?;
            }
        }
    }
    Ok(refs)
}

fn add_queue_refs(refs: &mut References, queue: &[Vec<AttachmentRef>]) -> Result<(), CoreError> {
    for reference in queue.iter().flatten() {
        // Queue deletion has exclusive ownership of these files. Only
        // repeated messages in the transcript (Retry) can share a file.
        if refs.contains_key(&reference.id) {
            return Err(invalid("A queued attachment already belongs to a message."));
        }
        add_ref(refs, reference.clone())?;
    }
    Ok(())
}

struct File {
    path: PathBuf,
    bytes: u64,
    max: u64,
}

fn files(store: &Attachments, chat: ChatId, refs: References) -> Result<Vec<File>, CoreError> {
    let mut files = Vec::new();
    let mut bytes_total = 0u64;
    for reference in refs.into_values() {
        for (scaled, bytes, max) in std::iter::once((false, reference.bytes, MAX_FILE_BYTES)).chain(
            reference
                .sent
                .as_ref()
                .map(|sent| (true, sent.bytes, NATIVE.max_bytes)),
        ) {
            bytes_total = bytes_total.saturating_add(bytes);
            if bytes > max || bytes_total > MAX_TOTAL {
                return Err(invalid("The chat's attachments are too large to move."));
            }
            let path = store
                .committed_path(chat, &reference, scaled)
                .ok_or_else(|| CoreError::not_found("attachment"))?;
            files.push(File { path, bytes, max });
        }
    }
    Ok(files)
}

pub(super) async fn offer(
    store: &Attachments,
    chat: ChatId,
    rows: &[String],
    queue: &[turns::Queued],
    parts: &mut HashMap<MovePart, Part>,
) -> Result<Option<PartInfo>, CoreError> {
    let mut refs = references(rows)?;
    let queue: Vec<_> = queue
        .iter()
        .map(|message| message.attachments.clone())
        .collect();
    add_queue_refs(&mut refs, &queue)?;
    if refs.is_empty() {
        return Ok(None);
    }
    let mut manifest = Manifest {
        queue,
        files: Vec::new(),
    };
    for (index, file) in files(store, chat, refs)?.into_iter().enumerate() {
        let info = file_info(&file.path, file.max).await?;
        if info.bytes != file.bytes {
            return Err(invalid("An attachment no longer matches the chat."));
        }
        parts.insert(
            MovePart::AttachmentFile(index as u32),
            Part::File(file.path, info.bytes),
        );
        manifest.files.push(info);
    }
    let data = serde_json::to_vec(&manifest).map_err(|e| invalid(e.to_string()))?;
    if data.len() as u64 > MAX_MANIFEST {
        return Err(invalid("The chat has too many attachments to move."));
    }
    let info = PartInfo {
        bytes: data.len() as u64,
        sha256: sha256_hex(&data),
    };
    parts.insert(MovePart::Attachments, Part::Bytes(Arc::new(data)));
    Ok(Some(info))
}

impl Mover {
    fn attachment_scratch(&self, id: Uuid) -> PathBuf {
        self.dir.join(id.to_string()).join("attachment-files")
    }

    fn attachment_manifest(&self, id: Uuid) -> PathBuf {
        self.dir
            .join(id.to_string())
            .join("attachment-manifest.json")
    }

    pub(super) async fn receive_attachments(
        &self,
        from: DeviceId,
        id: Uuid,
        offer: &MoveOffer,
        mut refs: References,
    ) -> Result<(), CoreError> {
        let Some(info) = &offer.attachments else {
            if refs.is_empty() {
                return Ok(());
            }
            return Err(invalid(
                "The source did not offer this chat's attachment files. Update it before moving the chat.",
            ));
        };
        let data = self
            .download(from, id, MovePart::Attachments, info, MAX_MANIFEST)
            .await?;
        let manifest: Manifest = serde_json::from_slice(&data)
            .map_err(|_| invalid("The attachment manifest was invalid."))?;
        let chat: ChatId = offer
            .chat
            .parse()
            .map_err(|_| CoreError::not_found("chat"))?;
        if manifest.queue.len() != offer.queue.len() {
            return Err(invalid("The attachment manifest does not match the queue."));
        }
        add_queue_refs(&mut refs, &manifest.queue)?;
        let folder = self.attachment_scratch(id);
        let files = files(&Attachments::new(folder), chat, refs)?;
        if files.is_empty() || files.len() != manifest.files.len() {
            return Err(invalid("The attachment manifest does not match the chat."));
        }
        for (index, (file, info)) in files.into_iter().zip(&manifest.files).enumerate() {
            if file.bytes != info.bytes {
                return Err(invalid("The attachment size does not match the chat."));
            }
            let part = MovePart::AttachmentFile(index as u32);
            download_file(&file.path, info, file.max, |offset| {
                self.fetch_part(from, id, part, offset)
            })
            .await?;
        }
        let path = self.attachment_manifest(id);
        tokio::task::spawn_blocking(move || aitvaras_peer::write_atomic(&path, &data))
            .await
            .map_err(|_| invalid("The Move was interrupted."))?
            .map_err(file_error)?;
        Ok(())
    }

    pub(super) async fn install_attachments(
        &self,
        id: Uuid,
        offer: &MoveOffer,
        recovered_as: Option<ChatId>,
    ) -> Result<Vec<Vec<AttachmentRef>>, CoreError> {
        let Some(info) = &offer.attachments else {
            return Ok(Vec::new());
        };
        let data = tokio::fs::read(self.attachment_manifest(id))
            .await
            .map_err(file_error)?;
        if data.len() as u64 != info.bytes || sha256_hex(&data) != info.sha256 {
            return Err(invalid(
                "The saved attachment manifest no longer matches the Move.",
            ));
        }
        let manifest: Manifest = serde_json::from_slice(&data)
            .map_err(|_| invalid("The attachment manifest was invalid."))?;
        let chat: ChatId = offer
            .chat
            .parse()
            .map_err(|_| CoreError::not_found("chat"))?;
        let core = self.core()?;
        let root = core.chats().attachments().root().to_owned();
        let source = chat_dir(&self.attachment_scratch(id), chat);
        let original = chat_dir(&root, chat);
        tokio::fs::create_dir_all(&root).await.map_err(file_error)?;
        if let Some(recovered_as) = recovered_as {
            // Keep the verified copy until ownership is durable, in case
            // startup removes the new ID's folder before a recovery retry.
            let destination = chat_dir(&root, recovered_as);
            tokio::task::spawn_blocking(move || {
                let source = if source.is_dir() { source } else { original };
                copy_folder(&source, &destination)
            })
            .await
            .map_err(|_| invalid("The Move was interrupted."))?
            .map_err(file_error)?;
        } else if tokio::fs::try_exists(&source).await.map_err(file_error)? {
            tokio::fs::rename(source, original)
                .await
                .map_err(file_error)?;
        } else if !tokio::fs::try_exists(&original).await.map_err(file_error)? {
            return Err(CoreError::not_found("attachment files"));
        }
        Ok(manifest.queue)
    }
}

fn copy_folder(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::fs::create_dir(destination)?;
    for entry in source.read_dir()? {
        let entry = entry?;
        let to = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_transcript_rows_can_share_an_attachment() {
        let reference = AttachmentRef {
            id: Uuid::new_v4(),
            name: "notes.txt".into(),
            media_type: "text/plain".into(),
            bytes: 7,
            width: None,
            height: None,
            sent: None,
        };
        let mut refs = References::new();
        add_ref(&mut refs, reference.clone()).expect("first transcript reference");
        add_ref(&mut refs, reference.clone()).expect("same reference in a historical Retry");
        assert!(add_queue_refs(&mut refs, &[vec![reference.clone()]]).is_err());
        assert!(
            add_queue_refs(
                &mut References::new(),
                &[vec![reference.clone()], vec![reference.clone()]]
            )
            .is_err()
        );
        assert!(
            add_queue_refs(
                &mut References::new(),
                &[vec![reference.clone(), reference]]
            )
            .is_err()
        );
    }
}
