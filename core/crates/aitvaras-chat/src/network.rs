//! Whether this device has a way to the internet, and which one (chat.md,
//! "After a network outage").

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};

/// The addresses this device would reach the internet from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Route {
    pub v4: Option<Ipv4Addr>,
    /// The network's half of the address. The other half changes by itself.
    pub v6: Option<[u16; 4]>,
}

impl Route {
    pub fn is_none(&self) -> bool {
        self.v4.is_none() && self.v6.is_none()
    }

    /// Whether connections made over `self` may be dead now. A second way
    /// that only comes along ends none.
    pub(crate) fn lost_in(&self, now: &Route) -> bool {
        (self.v4.is_some() && self.v4 != now.v4) || (self.v6.is_some() && self.v6 != now.v6)
    }
}

/// The device's network. Tests bring their own.
pub trait Network: Send + Sync {
    /// Empty without a way to the internet. Asked every few seconds while a
    /// turn runs, so it must return at once.
    fn route(&self) -> Route;
}

/// Asks the operating system's routing table, on a Mac as on Linux:
/// connecting a UDP socket picks the route and sends nothing. The addresses
/// of the interfaces wouldn't do: a VPN's or a container's stay when the way
/// out is gone.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemNetwork;

impl Network for SystemNetwork {
    fn route(&self) -> Route {
        // Addresses reserved for documentation: only the default route
        // leads there.
        let v4 = source(
            Ipv4Addr::UNSPECIFIED.into(),
            Ipv4Addr::new(192, 0, 2, 1).into(),
        );
        let v6 = source(
            Ipv6Addr::UNSPECIFIED.into(),
            Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).into(),
        );
        Route {
            v4: match v4 {
                Some(IpAddr::V4(ip)) => usable_v4(ip).then_some(ip),
                _ => None,
            },
            v6: match v6 {
                Some(IpAddr::V6(ip)) => global_v6(ip),
                _ => None,
            },
        }
    }
}

fn source(from: IpAddr, to: IpAddr) -> Option<IpAddr> {
    let socket = UdpSocket::bind((from, 0)).ok()?;
    socket.connect((to, 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

fn usable_v4(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified() && !ip.is_loopback() && !ip.is_link_local()
}

/// macOS keeps IPv6 default routes over tunnels that lead nowhere; their
/// addresses aren't global.
fn global_v6(ip: Ipv6Addr) -> Option<[u16; 4]> {
    let [a, b, c, d, ..] = ip.segments();
    (a & 0xe000 == 0x2000).then_some([a, b, c, d])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_way_that_goes_or_differs_counts_as_lost() {
        let v4 = |last| Some(Ipv4Addr::new(192, 0, 2, last));
        let v6 = Some([0x2001, 0xdb8, 0, 1]);
        let home = Route {
            v4: v4(5),
            v6: None,
        };
        assert!(!home.lost_in(&home));
        assert!(!home.lost_in(&Route { v4: v4(5), v6 }), "IPv6 came along");
        assert!(home.lost_in(&Route {
            v4: v4(6),
            v6: None
        }));
        assert!(home.lost_in(&Route::default()));
        assert!(Route { v4: v4(5), v6 }.lost_in(&home));
        assert!(Route::default().is_none() && !home.is_none());
    }

    #[test]
    fn addresses_that_lead_nowhere_are_no_way_out() {
        assert!(!usable_v4(Ipv4Addr::new(169, 254, 1, 1)));
        assert!(!usable_v4(Ipv4Addr::UNSPECIFIED));
        assert!(!usable_v4(Ipv4Addr::LOCALHOST));
        assert!(usable_v4(Ipv4Addr::new(192, 0, 2, 1)));
        let v6 = |a| Ipv6Addr::new(a, 0xdb8, 3, 4, 5, 6, 7, 8);
        assert_eq!(global_v6(v6(0x2001)), Some([0x2001, 0xdb8, 3, 4]));
        assert_eq!(global_v6(v6(0xfe80)), None);
        assert_eq!(global_v6(v6(0xfd00)), None);
    }

    /// With or without a network, asking works and gives the same twice.
    #[test]
    fn the_system_answers() {
        assert_eq!(SystemNetwork.route(), SystemNetwork.route());
    }
}
