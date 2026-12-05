//! This device's addresses, labelled so the user can pick one without
//! looking anything up ("Reachable on", D9). VPN detection is a best guess
//! from the interface name and the address range; the UI says "likely".

use std::net::IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressKind {
    /// Likely a VPN: a tunnel interface, or the RFC 6598 shared address
    /// range that mesh VPNs commonly hand out.
    Vpn,
    /// A private address on the local network.
    Local,
    /// A public address, reachable from the internet if no firewall stops
    /// it.
    Public,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAddress {
    pub ip: IpAddr,
    pub interface: String,
    pub kind: AddressKind,
}

/// Every usable address of this device: no loopback, no link-local.
pub fn local_addresses() -> Vec<LocalAddress> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    ifaces
        .into_iter()
        .filter_map(|iface| {
            let ip = iface.ip();
            classify(&iface.name, ip).map(|kind| LocalAddress {
                ip,
                interface: iface.name,
                kind,
            })
        })
        .collect()
}

/// Generic tunnel interface names (macOS `utun`, Linux `tun`/`tap`/`wg`,
/// point-to-point and IPsec links).
const TUNNEL_INTERFACE_PREFIXES: &[&str] = &["utun", "tun", "tap", "wg", "ppp", "ipsec"];

pub(crate) fn classify(interface: &str, ip: IpAddr) -> Option<AddressKind> {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return None;
    }
    let link_local = match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    };
    if link_local {
        return None;
    }
    // 100.64.0.0/10, RFC 6598 shared address space.
    let shared =
        matches!(ip, IpAddr::V4(v4) if v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64);
    let name = interface.to_ascii_lowercase();
    if shared
        || TUNNEL_INTERFACE_PREFIXES
            .iter()
            .any(|p| name.starts_with(p))
    {
        return Some(AddressKind::Vpn);
    }
    let private = match ip {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
    };
    Some(if private {
        AddressKind::Local
    } else {
        AddressKind::Public
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(name: &str, ip: &str) -> Option<AddressKind> {
        classify(name, ip.parse().expect("ip"))
    }

    #[test]
    fn labels() {
        assert_eq!(kind("en0", "100.101.102.103"), Some(AddressKind::Vpn));
        assert_eq!(kind("utun4", "fd00::1"), Some(AddressKind::Vpn));
        assert_eq!(kind("wg0", "10.8.0.2"), Some(AddressKind::Vpn));
        assert_eq!(kind("en0", "192.168.1.20"), Some(AddressKind::Local));
        assert_eq!(kind("en0", "fd00::5"), Some(AddressKind::Local));
        assert_eq!(kind("en0", "192.0.2.7"), Some(AddressKind::Public));
        assert_eq!(kind("lo0", "127.0.0.1"), None);
        assert_eq!(kind("en0", "fe80::1"), None);
        assert_eq!(kind("utun4", "fe80::1"), None);
        assert_eq!(kind("en0", "169.254.3.4"), None);
        // 100.128.0.0 is outside 100.64.0.0/10.
        assert_eq!(kind("en0", "100.128.0.1"), Some(AddressKind::Public));
    }
}
