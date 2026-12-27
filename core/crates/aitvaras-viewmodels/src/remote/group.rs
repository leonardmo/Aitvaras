//! The user's devices as one group, for the app's Devices pages: whether
//! this one belongs to it or waits, which devices wait for the user's OK,
//! and whether a pairing link is out (D9). Small, so every change is a
//! `Reset` with the whole state.

use std::sync::Arc;

use aitvaras_store::accepted::{self, DeviceRole};
use aitvaras_store::{Change, Store, StoreError};
use serde::{Deserialize, Serialize};

use crate::access::{AccessAsk, AccessRow};
use crate::remote::Network;
use crate::remote::join::{GroupState, WaitingDevice, state_of, waiting_at};
use crate::subscription::Screen;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct GroupView {
    pub state: GroupState,
    /// Oldest first.
    pub waiting: Vec<WaitingDevice>,
    /// The link this device shows still works.
    pub pairing_open: bool,
    /// The devices that ask to use this one (D35), for the user here.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub asks: Vec<AccessRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GroupPatch {
    Reset { group: GroupView },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait GroupListener: Send + Sync {
    fn on_patches(&self, patches: Vec<GroupPatch>);
}

/// A pairing link to show, as a code to scan and to copy.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PairingOffer {
    /// Carries the one-time secret: shown, never stored or logged.
    pub link: String,
    /// When it stops working, in milliseconds since 1970.
    pub expires_ms: u64,
}

impl std::fmt::Debug for PairingOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingOffer")
            .field("expires_ms", &self.expires_ms)
            .finish_non_exhaustive()
    }
}

/// What the store doesn't say. `turn` counts up when this device's key may
/// have changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GroupRequest {
    pub(crate) pairing_open: bool,
    pub(crate) turn: u64,
}

pub(crate) struct GroupScreen {
    pub(crate) network: Arc<dyn Network>,
    pub(crate) role: DeviceRole,
    pub(crate) listener: Arc<dyn GroupListener>,
}

impl Screen for GroupScreen {
    type Request = GroupRequest;
    type State = GroupView;
    type Patch = GroupPatch;

    fn cares(&self, change: Change) -> bool {
        change == Change::Devices
    }

    fn update(
        &mut self,
        store: &Store,
        request: &GroupRequest,
        previous: Option<&GroupView>,
        _changes: &[Change],
    ) -> Result<(GroupView, Vec<GroupPatch>), StoreError> {
        let (me, role) = (self.network.local_id().to_hex(), self.role);
        let pairing_open = request.pairing_open;
        let now = store.now_ms();
        let group = store.read(move |conn| {
            let mut asks = crate::access::rows(conn, &me, None, now)?;
            asks.retain(|row| matches!(row.ask, Some(AccessAsk::Waits { .. })));
            let own = accepted::accepted(conn, &me)?
                .map(|d| d.name)
                .unwrap_or_default();
            Ok(GroupView {
                state: state_of(conn, &me)?,
                waiting: waiting_at(conn, &me, &own, role)?,
                pairing_open,
                asks,
            })
        })?;
        let patches = if previous == Some(&group) {
            Vec::new()
        } else {
            vec![GroupPatch::Reset {
                group: group.clone(),
            }]
        };
        Ok((group, patches))
    }

    fn deliver(&self, patches: Vec<GroupPatch>) {
        self.listener.on_patches(patches);
    }
}
