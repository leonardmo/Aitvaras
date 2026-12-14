//! Pull a fresh snapshot at the point of use. No presence cache, mirror
//! forwarding, or op-log writes. Only the authenticated peer owns its rows.

use std::collections::HashSet;
use std::time::Duration;

use aitvaras_mesh::DeviceId;
use aitvaras_model::{ChatId, ProjectId, StorageMode};
use aitvaras_peer::PeerClient;
use aitvaras_store::{devices, ops};
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;

use super::Core;
use crate::CoreError;
use crate::remote::wire::{AppMessage, Reply};

const MAX_CHATS: usize = 64;
const DEADLINE: Duration = Duration::from_secs(2);

/// The project checkout is implicit. Each separate worktree belongs to
/// one chat. Never send absolute checkout paths to another device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActiveChat {
    pub chat: ChatId,
    pub title: String,
    pub worktree: bool,
    pub branch: Option<String>,
    pub files: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug)]
pub struct DeviceActivity {
    pub device: String,
    pub local: bool,
    pub rows: Vec<ActiveChat>,
    pub truncated: bool,
}

fn label(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect()
}

fn valid(rows: &[ActiveChat]) -> bool {
    let mut ids = HashSet::new();
    rows.len() <= MAX_CHATS
        && rows.iter().all(|row| {
            ids.insert(row.chat)
                && label(&row.title) == row.title
                && row.branch.as_ref().is_none_or(|b| label(b) == *b)
                && row.files.len() <= 64
                && row.files.iter().map(String::len).sum::<usize>() <= 4096
                && row.files.iter().all(|file| {
                    file.len() <= 1024
                        && !file.chars().any(char::is_control)
                        && file.split('/').all(|part| !matches!(part, "" | "." | ".."))
                })
        })
}

impl Core {
    async fn presence_storage(&self, project: ProjectId) -> Result<StorageMode, CoreError> {
        self.read_blocking(move |conn| ops::presence_storage(conn, project))
            .await?
            .ok_or_else(|| CoreError::not_found("project"))
    }

    async fn local_presence(
        &self,
        project: ProjectId,
    ) -> Result<(Vec<ActiveChat>, bool), CoreError> {
        let chats = self.chats().running_chats(project).await?;
        let truncated = chats.len() > MAX_CHATS;
        let rows = chats
            .into_iter()
            .take(MAX_CHATS)
            .map(|chat| ActiveChat {
                chat: chat.chat,
                title: label(&chat.title),
                worktree: chat.worktree.is_some(),
                branch: chat.branch.as_deref().map(label),
                files: chat.files,
                truncated: chat.truncated,
            })
            .collect();
        Ok((rows, truncated))
    }

    pub(crate) async fn serve_presence(
        &self,
        from: DeviceId,
        project: ProjectId,
    ) -> Result<Reply, CoreError> {
        let link = self.mesh_link()?;
        if !link.network.pinned().contains(&from)
            || matches!(
                self.presence_storage(project).await?,
                StorageMode::OneDevice { .. }
            )
        {
            return Err(CoreError::not_found("project"));
        }
        let (rows, truncated) = self.local_presence(project).await?;
        Ok(Reply::ProjectPresence {
            project,
            rows,
            truncated,
        })
    }

    /// Direct reads only. A timeout, old peer, disconnect or invalid reply
    /// leaves that device out instead of returning last turn's activity.
    pub async fn project_presence(
        &self,
        project: ProjectId,
    ) -> Result<Vec<DeviceActivity>, CoreError> {
        let storage = self.presence_storage(project).await?;
        let link = self.link.get();
        let device = link.map_or_else(
            || self.store.device_hex(),
            |l| l.network.local_id().to_hex(),
        );
        if let StorageMode::OneDevice { device: owner } = &storage
            && owner != &device
        {
            return Err(CoreError::not_found("project"));
        }
        let (rows, truncated) = self.local_presence(project).await?;
        let mut activity = vec![DeviceActivity {
            device,
            local: true,
            rows,
            truncated,
        }];
        let Some(link) = link else {
            return Ok(activity);
        };
        if matches!(storage, StorageMode::OneDevice { .. }) {
            return Ok(activity);
        }
        let mut requests = JoinSet::new();
        // A newly paired listener can receive calls before its background
        // device directory has refreshed. Use the mesh pins in both directions.
        let removed = self.read_blocking(devices::removed).await?;
        for peer in link.network.pinned() {
            if removed.contains(&peer.to_hex()) {
                continue;
            }
            let client = PeerClient::new(link.network.clone(), peer, DEADLINE);
            requests.spawn(async move {
                let body = serde_json::to_value(AppMessage::ProjectPresence { project }).ok()?;
                let answer = tokio::time::timeout(DEADLINE, client.app(body))
                    .await
                    .ok()?
                    .ok()?;
                Some((peer, serde_json::from_value::<Reply>(answer).ok()?))
            });
        }
        while let Some(answer) = requests.join_next().await {
            if let Ok(Some((
                peer,
                Reply::ProjectPresence {
                    project: returned,
                    rows,
                    truncated,
                },
            ))) = answer
                && returned == project
                && valid(&rows)
                && link.network.pinned().contains(&peer)
            {
                activity.push(DeviceActivity {
                    device: peer.to_hex(),
                    local: false,
                    rows,
                    truncated,
                });
            }
        }
        activity[1..].sort_by(|a, b| a.device.cmp(&b.device));
        Ok(activity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presence_rejects_malformed_or_oversized_peer_rows() {
        let mut row = ActiveChat {
            chat: ChatId::new(&aitvaras_model::RandomIds),
            title: "Example".into(),
            worktree: false,
            branch: None,
            files: vec!["src/lib.rs".into()],
            truncated: false,
        };
        assert!(valid(std::slice::from_ref(&row)));
        assert!(!valid(&[row.clone(), row.clone()]));
        for file in [
            "../other",
            "src/../other",
            "/root",
            "src/line\nbreak",
            "",
            "a//b",
        ] {
            row.files = vec![file.into()];
            assert!(!valid(std::slice::from_ref(&row)));
        }
        row.files = vec!["x".repeat(1025)];
        assert!(!valid(std::slice::from_ref(&row)));
        row.files.clear();
        row.title = "x\nforward".into();
        assert!(!valid(&[row]));
    }
}
