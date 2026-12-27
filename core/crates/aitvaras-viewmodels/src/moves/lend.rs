//! A project's code for a device that can't download it itself
//! (projects.md, "The code on each device").
//!
//! The device that needs it asks and fetches; nothing is ever sent to one
//! that didn't ask. What goes over is the current branch as committed: no
//! uncommitted work and no ignored files, so no `.env`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_chat::git::{self as chat_git, CloneError, Contents, RepoAddress, Staging};
use aitvaras_mesh::DeviceId;
use aitvaras_model::{ProjectId, StorageMode};
use aitvaras_store::{access, chats, ops, project_code};
use uuid::Uuid;

use super::{
    Cleanup, MAX_BUNDLE, MAX_INCOMING, Mover, Outgoing, Part, file_info, git, invalid, lock, short,
};
use crate::code::SEND_FILES_TOOL;
use crate::code::{CodeTool, SEND_CODE_TOOL};
use crate::error::CoreError;
use crate::remote::wire::{
    AppMessage, CodeAnswer, CodeOffer, FilesAnswer, FilesOffer, MovePart, Reply,
};

/// How often the asking device looks whether the code is packed.
const PACK_POLL: Duration = Duration::from_secs(1);
/// How long packing may take.
const PACK_WAIT: Duration = Duration::from_secs(30 * 60);

/// What a device said that was asked for a project's code.
pub(crate) enum Asked {
    Offer(CodeOffer),
    /// This one may have it, but there is none.
    Nothing,
    /// It doesn't give it to this one.
    Refused,
    /// It was online a moment ago.
    Unreachable,
}

/// What a device said that was asked for a project's files.
pub(crate) enum AskedFiles {
    Offer(FilesOffer),
    Nothing,
    /// It couldn't list them, and why, in its own words.
    Failed(String),
    Refused,
    Unreachable,
}

/// What of a project a device gets from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum What {
    /// A git project's branch as committed.
    Code,
    /// Every file, for the one device the project is to live on.
    Files,
}

#[derive(Clone)]
pub(super) enum Lent {
    Code(CodeOffer),
    Files(FilesOffer),
}

/// How it stands with what a device asked for.
enum Wanted {
    Packing,
    /// There is nothing, or it couldn't be packed and why.
    Nothing(Option<String>),
    Ready(Lent),
}

/// What this device lends to one device.
pub(super) enum Lending {
    Packing,
    /// Packed under this ID; its files go when it does.
    Ready {
        offer: Box<Lent>,
        id: Uuid,
        _files: Cleanup,
    },
    /// With the reason, where the asking device may hear it.
    Failed(Option<String>),
}

fn failed(error: git::GitError) -> CloneError {
    match error {
        git::GitError::Missing => CloneError::NoGit,
        git::GitError::Refused(why) => CloneError::Other(why),
        git::GitError::Failed { command, message } => {
            chat_git::GitError::Failed { command, message }.into()
        }
    }
}

pub(super) fn from_peer(error: CoreError) -> CloneError {
    match error {
        CoreError::Unreachable { .. } => CloneError::Unreachable,
        // Only this device's own disk fails so.
        CoreError::Storage { message } if message.contains("No space left") => CloneError::NoSpace,
        other => CloneError::Other(super::one_line(&other.to_string())),
    }
}

impl Mover {
    /// Whether `device` may get the project's code from here: it may use
    /// this device, or the user put the project on it. Read each time, so a
    /// permission taken back ends it. All files go only to the one device
    /// the project is to live on, and only while the project says so.
    async fn may_have(
        &self,
        project: ProjectId,
        device: DeviceId,
        what: What,
    ) -> Result<bool, CoreError> {
        let device = device.to_hex();
        self.read(move |conn| {
            if what == What::Files {
                let its = StorageMode::OneDevice {
                    device: device.clone(),
                };
                if !ops::project_is_live(conn, project)?
                    || ops::project_settings(conn, project)?.storage != its
                {
                    return Ok(false);
                }
            }
            if what == What::Files {
                // A yes to the code is none to every file: only what this
                // device's user said about the files counts.
                let said = project_code::files_go_to(conn, project)?;
                return Ok(access::may_use(conn, &device)? || said.as_ref() == Some(&device));
            }
            Ok(access::may_use(conn, &device)? || project_code::is_shared(conn, project, &device)?)
        })
        .await
    }

    /// Ends a download of code from here once `device` may no longer have
    /// it. Does nothing for the files of a Move.
    pub(super) async fn still_lent(&self, device: DeviceId, id: Uuid) -> Result<(), CoreError> {
        let lent = lock(&self.lent)
            .iter()
            .find_map(|((to, project, what), lending)| {
                let packed = matches!(lending, Lending::Ready { id: of, .. } if *of == id);
                (*to == device && packed).then_some((*project, *what))
            });
        let Some((project, what)) = lent else {
            return Ok(());
        };
        if self.may_have(project, device, what).await? {
            return Ok(());
        }
        lock(&self.lent).remove(&(device, project, what));
        lock(&self.outgoing).remove(&id);
        Err(crate::access::not_allowed())
    }

    /// Answers a device that asks for the project's code.
    pub(super) async fn code_wanted(
        self: &Arc<Self>,
        from: DeviceId,
        project: ProjectId,
    ) -> Result<CodeAnswer, CoreError> {
        Ok(match self.wanted(from, project, What::Code, false).await? {
            Wanted::Packing => CodeAnswer::Packing,
            Wanted::Ready(Lent::Code(offer)) => CodeAnswer::Ready { offer },
            _ => CodeAnswer::None,
        })
    }

    /// Answers the device a project is to live on, which asks for its files.
    pub(super) async fn files_wanted(
        self: &Arc<Self>,
        from: DeviceId,
        project: ProjectId,
        again: bool,
    ) -> Result<FilesAnswer, CoreError> {
        Ok(
            match self.wanted(from, project, What::Files, again).await? {
                Wanted::Packing => FilesAnswer::Packing,
                Wanted::Ready(Lent::Files(offer)) => FilesAnswer::Ready { offer },
                Wanted::Nothing(Some(problem)) => FilesAnswer::Failed { problem },
                _ => FilesAnswer::None,
            },
        )
    }

    async fn wanted(
        self: &Arc<Self>,
        from: DeviceId,
        project: ProjectId,
        what: What,
        again: bool,
    ) -> Result<Wanted, CoreError> {
        // The same answer whether the project exists or not.
        if !self.may_have(project, from, what).await? {
            return Err(crate::access::not_allowed());
        }
        self.expire();
        let key = (from, project, what);
        if again {
            // Never both locks at once.
            let listed = match lock(&self.lent).get(&key) {
                Some(Lending::Ready { id, .. }) => Some(Some(*id)),
                // What went wrong before may be mended.
                Some(Lending::Failed(_)) => Some(None),
                _ => None,
            };
            if let Some(id) = listed {
                if let Some(id) = id {
                    lock(&self.outgoing).remove(&id);
                }
                lock(&self.lent).remove(&key);
            }
        }
        let mut lent = lock(&self.lent);
        match lent.get(&key) {
            Some(Lending::Packing) => return Ok(Wanted::Packing),
            Some(Lending::Ready { offer, .. }) => return Ok(Wanted::Ready((**offer).clone())),
            Some(Lending::Failed(_)) => {
                let Some(Lending::Failed(why)) = lent.remove(&key) else {
                    return Ok(Wanted::Nothing(None));
                };
                return Ok(Wanted::Nothing(why));
            }
            None => {}
        }
        if lent.len() >= MAX_INCOMING {
            return Ok(Wanted::Packing);
        }
        lent.insert(key, Lending::Packing);
        drop(lent);
        let mover = Arc::clone(self);
        self.keep(tokio::spawn(async move {
            let made = aitvaras_contain::caught(async {
                match what {
                    What::Code => mover.pack_code(from, project).await,
                    What::Files => mover.pack_files(from, project).await,
                }
            })
            .await
            .unwrap_or_else(|caught| Err(caught.into()));
            let lending = match made {
                Ok((offer, id, _files)) => Lending::Ready {
                    offer: Box::new(offer),
                    id,
                    _files,
                },
                // Why every file couldn't be listed, which names the file.
                Err(CoreError::Invalid { message }) if what == What::Files => {
                    Lending::Failed(Some(message))
                }
                Err(_) => Lending::Failed(None),
            };
            lock(&mover.lent).insert(key, lending);
        }));
        Ok(Wanted::Packing)
    }

    /// Lists and hashes what is in the project's folder now, through this
    /// device's policy. A repository's branch comes as a bundle.
    async fn pack_files(
        self: &Arc<Self>,
        to: DeviceId,
        project: ProjectId,
    ) -> Result<(Lent, Uuid, Cleanup), CoreError> {
        let folder = self
            .read(move |conn| {
                if !ops::project_is_live(conn, project)? {
                    return Ok(None);
                }
                chats::folder(conn, project)
            })
            .await?
            .ok_or_else(|| invalid("This project's files aren't here."))?;
        let core = self.core()?;
        let id = self.store.ids().new_uuid();
        let scratch = self.dir.join(format!("code-{id}"));
        let cleanup = Cleanup(scratch.clone());
        let name = core.device_name(&to);
        let title = format!("Give {} the project's files", super::clean(&name));
        let (git, at) = (core.chats().git().clone(), scratch.join("code.bundle"));
        let work = async move {
            let folder = Path::new(&folder);
            let other = |error: CoreError| CloneError::Other(super::one_line(&error.to_string()));
            tokio::fs::create_dir_all(&scratch)
                .await
                .map_err(|error| CloneError::Other(error.to_string()))?;
            let code = if super::files::has_history(folder).await {
                let _locked = git.open(folder).await.map_err(CloneError::from)?;
                let (branch, tip) = git::pack_head(folder, &id, &at).await.map_err(failed)?;
                let bundle = file_info(&at, MAX_BUNDLE).await.map_err(other)?;
                let address = chat_git::origin(folder).await;
                Some((branch, tip, bundle, address))
            } else {
                None
            };
            let (list, parts) = super::files::pack(folder.to_path_buf(), &scratch)
                .await
                .map_err(other)?;
            Ok((list, parts, code))
        };
        let input = serde_json::json!({ "project": project, "to": to.to_hex(), "toName": name });
        let (list, mut parts, code) = core
            .run_code_tool(
                CodeTool::new(SEND_FILES_TOOL, title, work),
                input,
                project,
                Some(format!("request from device {}", short(&to))),
            )
            .await
            .map_err(|error| invalid(error.to_string()))?;
        let mut address = None;
        let code = code.map(|(branch, tip, bundle, origin)| {
            address = origin.map(|origin| origin.to_string());
            parts.insert(
                MovePart::Bundle,
                Part::File(
                    self.dir.join(format!("code-{id}/code.bundle")),
                    bundle.bytes,
                ),
            );
            CodeOffer {
                id: id.to_string(),
                branch,
                tip,
                bundle,
            }
        });
        lock(&self.outgoing).insert(
            id,
            Outgoing {
                to,
                parts,
                digest: None,
                done: None,
                expires: tokio::time::Instant::now() + self.timeout,
            },
        );
        let offer = FilesOffer {
            id: id.to_string(),
            list,
            code,
            address,
        };
        Ok((Lent::Files(offer), id, cleanup))
    }

    /// Asks `device` for all files of the project.
    pub(crate) async fn ask_for_files(&self, device: DeviceId, project: ProjectId) -> AskedFiles {
        let ends = tokio::time::Instant::now() + PACK_WAIT;
        let mut again = true;
        while tokio::time::Instant::now() < ends {
            let ask = AppMessage::FilesWanted { project, again };
            again = false;
            match self.call(device, &ask).await {
                Ok(Reply::Files {
                    answer: FilesAnswer::Ready { offer },
                }) => return AskedFiles::Offer(offer),
                Ok(Reply::Files {
                    answer: FilesAnswer::Packing,
                }) => tokio::time::sleep(PACK_POLL).await,
                Ok(Reply::Files {
                    answer: FilesAnswer::None,
                }) => return AskedFiles::Nothing,
                Ok(Reply::Files {
                    answer: FilesAnswer::Failed { problem },
                }) => return AskedFiles::Failed(problem),
                Err(CoreError::Unreachable { .. }) => return AskedFiles::Unreachable,
                _ => return AskedFiles::Refused,
            }
        }
        AskedFiles::Refused
    }

    /// Packs the branch the project's folder has checked out, through this
    /// device's policy.
    async fn pack_code(
        self: &Arc<Self>,
        to: DeviceId,
        project: ProjectId,
    ) -> Result<(Lent, Uuid, Cleanup), CoreError> {
        let (storage, folder) = self
            .read(move |conn| {
                if !ops::project_is_live(conn, project)? {
                    return Ok((StorageMode::LinkedFolder, None));
                }
                Ok((
                    ops::project_settings(conn, project)?.storage,
                    chats::folder(conn, project)?,
                ))
            })
            .await?;
        let folder = folder
            .filter(|_| storage == StorageMode::Git)
            .ok_or_else(|| invalid("This project's code isn't here."))?;
        if chat_git::contents(Path::new(&folder)) != Contents::Checkout {
            return Err(invalid("This project's code isn't here."));
        }
        let core = self.core()?;
        let id = self.store.ids().new_uuid();
        let scratch = self.dir.join(format!("code-{id}"));
        let cleanup = Cleanup(scratch.clone());
        let name = core.device_name(&to);
        let title = format!("Give {} the project's code", super::clean(&name));
        let bundle = scratch.join("code.bundle");
        let (git, at) = (core.chats().git().clone(), bundle.clone());
        let work = async move {
            let folder = Path::new(&folder);
            tokio::fs::create_dir_all(&scratch)
                .await
                .map_err(|error| CloneError::Other(error.to_string()))?;
            let _locked = git.open(folder).await.map_err(CloneError::from)?;
            git::pack_head(folder, &id, &at).await.map_err(failed)
        };
        let input = serde_json::json!({ "project": project, "to": to.to_hex(), "toName": name });
        let (branch, tip) = core
            .run_code_tool(
                CodeTool::new(SEND_CODE_TOOL, title, work),
                input,
                project,
                Some(format!("request from device {}", short(&to))),
            )
            .await
            .map_err(|error| invalid(error.to_string()))?;
        let info = file_info(&bundle, MAX_BUNDLE).await?;
        let parts = [(MovePart::Bundle, Part::File(bundle, info.bytes))].into();
        lock(&self.outgoing).insert(
            id,
            Outgoing {
                to,
                parts,
                digest: None,
                done: None,
                expires: tokio::time::Instant::now() + self.timeout,
            },
        );
        let offer = CodeOffer {
            id: id.to_string(),
            branch,
            tip,
            bundle: info,
        };
        Ok((Lent::Code(offer), id, cleanup))
    }

    /// Asks `device` for the project's code.
    pub(crate) async fn ask_for_code(&self, device: DeviceId, project: ProjectId) -> Asked {
        let ends = tokio::time::Instant::now() + PACK_WAIT;
        while tokio::time::Instant::now() < ends {
            match self.call(device, &AppMessage::CodeWanted { project }).await {
                Ok(Reply::Code {
                    answer: CodeAnswer::Ready { offer },
                }) => return Asked::Offer(offer),
                Ok(Reply::Code {
                    answer: CodeAnswer::Packing,
                }) => tokio::time::sleep(PACK_POLL).await,
                Ok(Reply::Code {
                    answer: CodeAnswer::None,
                }) => return Asked::Nothing,
                Err(CoreError::Unreachable { .. }) => return Asked::Unreachable,
                _ => return Asked::Refused,
            }
        }
        Asked::Refused
    }

    /// Fetches what `device` offered into `staging`, which then holds a
    /// repository with that branch checked out. Checked like a Move: the
    /// size and hash, exactly the offered ref, and every object.
    pub(crate) async fn fetch_code(
        &self,
        device: DeviceId,
        offer: &CodeOffer,
        staging: &Staging,
        address: Option<&RepoAddress>,
    ) -> Result<(), CloneError> {
        self.fetch_branch(device, offer, staging, address, true)
            .await
    }

    /// The same; without `worktree` only the repository arrives, with the
    /// branch as the current one and no file checked out.
    pub(super) async fn fetch_branch(
        &self,
        device: DeviceId,
        offer: &CodeOffer,
        staging: &Staging,
        address: Option<&RepoAddress>,
        worktree: bool,
    ) -> Result<(), CloneError> {
        let id: Uuid = offer
            .id
            .parse()
            .map_err(|_| CloneError::Other("A broken offer arrived.".into()))?;
        // Named here: the other device's ID never becomes a path.
        let scratch = self
            .dir
            .join(format!("code-{}", self.store.ids().new_uuid()));
        let _cleanup = Cleanup(scratch.clone());
        let disk = |error: std::io::Error| match error.kind() {
            std::io::ErrorKind::StorageFull => CloneError::NoSpace,
            _ => CloneError::Other(format!("Can't keep the code: {error}")),
        };
        // At once: a download that is stopped leaves no folder behind.
        std::fs::create_dir_all(&scratch).map_err(disk)?;
        let bundle = scratch.join("code.bundle");
        let mut file = tokio::fs::File::create_new(&bundle).await.map_err(disk)?;
        self.download_into(
            device,
            id,
            MovePart::Bundle,
            &offer.bundle,
            MAX_BUNDLE,
            &mut file,
        )
        .await
        .map_err(from_peer)?;
        drop(file);
        git::receive_into(staging.path(), &id, &bundle, &offer.tip)
            .await
            .map_err(failed)?;
        git::apply_as(staging.path(), &id, &offer.branch, false, worktree)
            .await
            .map_err(failed)?;
        if let Some(address) = address {
            staging.set_origin(address).await?;
        }
        Ok(())
    }

    /// Code that arrived or was packed when the app ended.
    pub(crate) fn sweep_code(&self) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("code-") {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}
