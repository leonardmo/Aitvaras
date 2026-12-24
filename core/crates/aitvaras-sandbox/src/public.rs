//! Which addresses are on the public internet. Whatever a name an agent
//! chose leads to is checked here before a connection: the user's device and
//! network are never a public site, whatever the name says (D31, D36).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// This device's own addresses, each with the length of its network's
/// prefix. They can be public ones, such as a server's or IPv6 at home.
pub fn own_networks() -> std::io::Result<Vec<(IpAddr, u8)>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(own) => (IpAddr::V4(own.ip), own.prefixlen),
            if_addrs::IfAddr::V6(own) => (IpAddr::V6(own.ip), own.prefixlen),
        })
        .collect())
}

/// Whether `ip` is this device or in a network it is on.
pub fn is_ours(ip: IpAddr, own: &[(IpAddr, u8)]) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => through_nat64(v6).map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    };
    own.iter().any(|&(own, prefix)| {
        // An IPv6 network is never smaller than /64, whatever a server that
        // hands out single addresses says.
        let prefix = if own.is_ipv6() {
            prefix.min(64)
        } else {
            prefix
        };
        // A tunnel that claims every address isn't a network of ours.
        ip == own || (prefix > 0 && same_network(ip, own, prefix))
    })
}

/// Networks without IPv4 reach it through this prefix (NAT64).
fn through_nat64(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let s = ip.segments();
    let ([a, b], [c, d]) = (s[6].to_be_bytes(), s[7].to_be_bytes());
    (s[..6] == [0x64, 0xff9b, 0, 0, 0, 0]).then(|| Ipv4Addr::new(a, b, c, d))
}

/// Whether both addresses are in one network of this prefix length.
fn same_network(a: IpAddr, b: IpAddr, prefix: u8) -> bool {
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let host = 32u32.saturating_sub(prefix.into());
            (a.to_bits() ^ b.to_bits()).checked_shr(host).unwrap_or(0) == 0
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let host = 128u32.saturating_sub(prefix.into());
            (a.to_bits() ^ b.to_bits()).checked_shr(host).unwrap_or(0) == 0
        }
        _ => false,
    }
}

/// Whether an address is on the public internet. Everything else is this
/// device, its network, or reserved.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        // Carrier and mesh networks.
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        // Benchmarks.
        || (a == 198 && (b == 18 || b == 19))
        // Multicast, reserved, broadcast.
        || a >= 224)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    if let Some(v4) = through_nat64(ip) {
        return is_public_v4(v4);
    }
    // Only global unicast, without what is reserved, documentation or a
    // tunnel (Teredo, 6to4) that could end anywhere.
    s[0] & 0xe000 == 0x2000
        && !(s[0] == 0x2001 && s[1] < 0x0200)
        && !(s[0] == 0x2001 && s[1] == 0x0db8)
        && s[0] != 0x2002
        && !(s[0] == 0x3fff && s[1] < 0x1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networks_end_where_their_prefix_says() {
        let same =
            |a: &str, b: &str, prefix| same_network(a.parse().unwrap(), b.parse().unwrap(), prefix);
        assert!(same("93.184.100.7", "93.184.100.200", 24));
        assert!(!same("93.184.100.7", "93.184.101.7", 24));
        assert!(!same("93.184.100.7", "93.184.100.8", 32));
        assert!(same("2606:2800::1", "2606:2800::ffff", 64));
        assert!(!same("2606:2800::1", "2606:2800:0:1::1", 64));
        assert!(!same("2606:2800::1", "2606:2800::2", 128));
        assert!(!same("93.184.100.7", "2606:2800::1", 0));
        assert!(!own_networks().unwrap().is_empty());
    }
}
