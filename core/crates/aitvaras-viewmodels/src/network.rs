//! Where this device answers its others ("Reachable on" and "Port", D9):
//! two of its own settings, applied to the mesh here, and what its page
//! shows about them.

use std::net::IpAddr;

use aitvaras_mesh::{AddressKind, local_addresses};
use aitvaras_model::settings::id;
use aitvaras_store::{Store, StoreError, settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::remote::Network;

/// What an address is, so the user needn't look it up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum AddressLabel {
    LocalNetwork,
    LikelyVpn,
    Public,
    /// Chosen, but this device doesn't have it now (a VPN that is down).
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AddressRow {
    pub address: String,
    pub interface: String,
    pub label: AddressLabel,
    pub chosen: bool,
}

/// How this device can be reached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct NetworkView {
    /// The port it tells the others.
    pub port: u16,
    /// Every address it has, and the chosen ones it doesn't have now.
    pub addresses: Vec<AddressRow>,
    /// No address is chosen, so it answers on all of them.
    pub all_networks: bool,
    /// The address it was started with (`aitvarasd --listen`), which wins
    /// over the setting.
    pub fixed_address: Option<String>,
    /// Why the port of the setting isn't used.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub addresses: Vec<IpAddr>,
    /// 0: the one it has.
    pub port: u16,
}

pub(crate) fn wanted(store: &Store) -> Result<Wanted, StoreError> {
    store.read(|conn| {
        let addresses = settings::value(conn, id::NETWORK_ADDRESSES, None)?;
        let port = settings::value(conn, id::NETWORK_PORT, None)?;
        Ok(Wanted {
            addresses: addresses
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(|a| a.parse().ok())
                .collect(),
            port: port
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
                .unwrap_or(0),
        })
    })
}

/// Brings the mesh in line with the settings; what to tell the user when
/// the port can't be used (the one it has goes on).
pub(crate) fn apply(network: &dyn Network, wanted: &Wanted) -> Option<String> {
    network.set_reach(wanted.addresses.clone());
    if wanted.port == 0 {
        return None;
    }
    if network.has_fixed_port() {
        return Some("The port it was started with (--port) wins over this setting.".to_owned());
    }
    network.set_port(wanted.port).err().map(|_| {
        format!(
            "Port {} is used by something else, so the earlier one stays.",
            wanted.port
        )
    })
}

pub(crate) fn view(
    network: &dyn Network,
    wanted: &Wanted,
    problem: Option<String>,
) -> Option<NetworkView> {
    let port = network.port()?;
    let mut addresses: Vec<AddressRow> = local_addresses()
        .into_iter()
        .map(|a| AddressRow {
            address: a.ip.to_string(),
            interface: a.interface,
            label: match a.kind {
                AddressKind::Local => AddressLabel::LocalNetwork,
                AddressKind::Vpn => AddressLabel::LikelyVpn,
                AddressKind::Public => AddressLabel::Public,
            },
            chosen: wanted.addresses.contains(&a.ip),
        })
        .collect();
    for ip in &wanted.addresses {
        let address = ip.to_string();
        if !addresses.iter().any(|a| a.address == address) {
            addresses.push(AddressRow {
                address,
                interface: String::new(),
                label: AddressLabel::Missing,
                chosen: true,
            });
        }
    }
    Some(NetworkView {
        port,
        addresses,
        all_networks: wanted.addresses.is_empty(),
        fixed_address: network.bound_to().map(|ip| ip.to_string()),
        problem,
    })
}
