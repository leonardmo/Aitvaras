//! The usage limits of this device's agent CLIs, for the composer's usage
//! capsule (composer.md, "Usage capsule").

use std::sync::Arc;

use aitvaras_model::LimitWindow;
use aitvaras_store::{Change, Store, StoreError, usage};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::chats::ChatAgent;
use crate::subscription::Screen;

/// How much of one limit is used, as last reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    /// 0 to 100.
    pub used_percent: u8,
    /// Unix ms. Once it has passed, `used_percent` is out of date.
    pub resets_ms: Option<u64>,
    /// How long the window is; `None` when it isn't known (an agent that
    /// didn't say, or a device on an older version).
    #[serde(default)]
    pub length_ms: Option<u64>,
}

impl From<LimitWindow> for UsageWindow {
    fn from(window: LimitWindow) -> Self {
        UsageWindow {
            used_percent: window.used_percent,
            resets_ms: window.resets_at.map(|s| s.saturating_mul(1000)),
            length_ms: window.length.map(|s| s.saturating_mul(1000)),
        }
    }
}

/// One agent's limits. Agents that reported none are left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AgentUsage {
    pub agent: ChatAgent,
    /// The account they are for; `None` for the agent's first one.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub account: Option<String>,
    pub five_hour: Option<UsageWindow>,
    pub weekly: Option<UsageWindow>,
}

pub(crate) fn load(conn: &Connection) -> Result<Vec<AgentUsage>, StoreError> {
    let mut all = Vec::new();
    let first = [ChatAgent::ClaudeCode, ChatAgent::Codex]
        .into_iter()
        .map(|agent| (agent, None));
    let others = aitvaras_store::accounts::active(conn)?
        .into_iter()
        .filter_map(|account| {
            let backend = aitvaras_chat::Backend::parse(&account.id)?;
            backend.account()?;
            Some((ChatAgent::of(backend.kind), Some(account.id)))
        });
    for (agent, account) in first.chain(others) {
        let name = account
            .as_deref()
            .unwrap_or(aitvaras_chat::agent_name(agent.kind()));
        let limits = usage::limits(conn, name)?;
        if !limits.is_empty() {
            all.push(AgentUsage {
                agent,
                account,
                five_hour: limits.five_hour.map(Into::into),
                weekly: limits.weekly.map(Into::into),
            });
        }
    }
    Ok(all)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum UsagePatch {
    Reset { agents: Vec<AgentUsage> },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait UsageListener: Send + Sync {
    fn on_patches(&self, patches: Vec<UsagePatch>);
}

/// Small, so every change is a `Reset`.
pub(crate) struct UsageScreen {
    pub(crate) listener: Arc<dyn UsageListener>,
}

impl Screen for UsageScreen {
    type Request = ();
    type State = Vec<AgentUsage>;
    type Patch = UsagePatch;

    fn cares(&self, change: Change) -> bool {
        change == Change::Usage
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<AgentUsage>>,
        _changes: &[Change],
    ) -> Result<(Vec<AgentUsage>, Vec<UsagePatch>), StoreError> {
        let agents = store.read(load)?;
        let patches = if previous == Some(&agents) {
            Vec::new()
        } else {
            vec![UsagePatch::Reset {
                agents: agents.clone(),
            }]
        };
        Ok((agents, patches))
    }

    fn deliver(&self, patches: Vec<UsagePatch>) {
        self.listener.on_patches(patches);
    }
}
