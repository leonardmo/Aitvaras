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
use crate::code::{CodeTool, SEND_CODE_TOOL};
use crate::error::CoreError;
use crate::remote::wire::{AppMessage, CodeAnswer, CodeOffer, MovePart, Reply};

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

/// The code this device lends to one device.
pub(super) enum Lending {
    Packing,
    /// Packed under this ID; its files go when it does.
    Ready {
        offer: CodeOffer,
        id: Uuid,
        _files: Cleanup,
    },
    Failed,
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

fn from_peer(error: CoreError) -> CloneError {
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
    /// permission taken back ends it.
    async fn may_have_code(&self, project: ProjectId, device: DeviceId) -> Result<bool, CoreError> {
        let device = device.to_hex();
        self.read(move |conn| {
            Ok(access::may_use(conn, &device)? || project_code::is_shared(conn, project, &device)?)
        })
        .await
    }

    /// Ends a download of code from here once `device` may no longer have
    /// it. Does nothing for the files of a Move.
    pub(super) async fn still_lent(&self, device: DeviceId, id: Uuid) -> Result<(), CoreError> {
        let lent = lock(&self.lent).iter().find_map(|((to, project), what)| {
            let packed = matches!(what, Lending::Ready { id: of, .. } if *of == id);
            (*to == device && packed).then_some(*project)
        });
        let Some(project) = lent else {
            return Ok(());
        };
        if self.may_have_code(project, device).await? {
            return Ok(());
        }
        lock(&self.lent).remove(&(device, project));
        lock(&self.outgoing).remove(&id);
        Err(crate::access::not_allowed())
    }

    /// Answers a device that asks for the project's code.
    pub(super) async fn code_wanted(
        self: &Arc<Self>,
        from: DeviceId,
        project: ProjectId,
    ) -> Result<CodeAnswer, CoreError> {
        // The same answer whether the project exists or not.
        if !self.may_have_code(project, from).await? {
            return Err(crate::access::not_allowed());
        }
        self.expire();
        let mut lent = lock(&self.lent);
        match lent.get(&(from, project)) {
            Some(Lending::Packing) => return Ok(CodeAnswer::Packing),
            Some(Lending::Ready { offer, .. }) => {
                return Ok(CodeAnswer::Ready {
                    offer: offer.clone(),
                });
            }
            Some(Lending::Failed) => {
                lent.remove(&(from, project));
                return Ok(CodeAnswer::None);
            }
            None => {}
        }
        if lent.len() >= MAX_INCOMING {
            return Ok(CodeAnswer::Packing);
        }
        lent.insert((from, project), Lending::Packing);
        drop(lent);
        let mover = Arc::clone(self);
        self.keep(tokio::spawn(async move {
            let made = aitvaras_contain::caught(mover.pack_code(from, project))
                .await
                .unwrap_or_else(|caught| Err(caught.into()));
            let lending = match made {
                Ok((offer, id, _files)) => Lending::Ready { offer, id, _files },
                Err(_) => Lending::Failed,
            };
            lock(&mover.lent).insert((from, project), lending);
        }));
        Ok(CodeAnswer::Packing)
    }

    /// Packs the branch the project's folder has checked out, through this
    /// device's policy.
    async fn pack_code(
        self: &Arc<Self>,
        to: DeviceId,
        project: ProjectId,
    ) -> Result<(CodeOffer, Uuid, Cleanup), CoreError> {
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
        Ok((offer, id, cleanup))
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
        git::apply(staging.path(), &id, &offer.branch, false)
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
