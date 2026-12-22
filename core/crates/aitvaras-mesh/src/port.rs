//! The UDP port this device answers on.

use std::io;
use std::net::SocketAddr;

use quinn::{Endpoint, ServerConfig};

/// Whether this device could answer at `addr`: no other program has the
/// port.
pub fn is_port_free(addr: SocketAddr) -> bool {
    bind(addr).is_ok()
}

#[cfg(not(target_vendor = "apple"))]
fn bind(addr: SocketAddr) -> io::Result<std::net::UdpSocket> {
    std::net::UdpSocket::bind(addr)
}

/// macOS gives a socket for every network (`[::]`) a port that another
/// program holds for IPv4 only (`0.0.0.0`), and IPv4 packets then go to that
/// program: nothing would reach this device over IPv4, nor any answer to it
/// (#416). Other systems refuse such a port. So the port is held for IPv4
/// first and this device's own socket bound beside it, which leaves no
/// moment in between: from then on another program's plain bind is refused.
/// One that sets `SO_REUSEADDR` or `SO_REUSEPORT` can still take the port
/// for a single address; macOS allows that, and nothing here can stop it.
#[cfg(target_vendor = "apple")]
fn bind(addr: SocketAddr) -> io::Result<std::net::UdpSocket> {
    use std::net::{Ipv4Addr, UdpSocket};

    /// Ports to try when the system picks one.
    const TRIES: usize = 16;

    if !(addr.is_ipv6() && addr.ip().is_unspecified()) {
        return UdpSocket::bind(addr);
    }
    let mut last = io::Error::from(io::ErrorKind::AddrInUse);
    for _ in 0..TRIES {
        let ipv4 = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, addr.port()))?;
        let port = ipv4.local_addr()?.port();
        match UdpSocket::bind(SocketAddr::new(addr.ip(), port)) {
            Ok(socket) => return Ok(socket),
            // Free for IPv4, taken for IPv6: another one, unless this port
            // was asked for.
            Err(e) if addr.port() == 0 && e.kind() == io::ErrorKind::AddrInUse => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// An endpoint at `addr`, answering with `server` if there is one.
#[cfg(not(target_vendor = "apple"))]
pub(crate) fn endpoint(server: Option<ServerConfig>, addr: SocketAddr) -> io::Result<Endpoint> {
    match server {
        Some(server) => Endpoint::server(server, addr),
        None => Endpoint::client(addr),
    }
}

/// An endpoint at `addr`, answering with `server` if there is one.
#[cfg(target_vendor = "apple")]
pub(crate) fn endpoint(server: Option<ServerConfig>, addr: SocketAddr) -> io::Result<Endpoint> {
    let runtime =
        quinn::default_runtime().ok_or_else(|| io::Error::other("no async runtime found"))?;
    let config = quinn::EndpointConfig::default();
    Endpoint::new(config, server, bind(addr)?, runtime)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::net::{Ipv4Addr, Ipv6Addr, UdpSocket};

    use super::*;

    fn all(port: u16) -> SocketAddr {
        (Ipv6Addr::UNSPECIFIED, port).into()
    }

    #[test]
    fn a_port_held_for_ipv4_is_taken() {
        let held = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("bind");
        let port = held.local_addr().expect("addr").port();
        assert!(!is_port_free(all(port)));
        drop(held);
        assert!(is_port_free(all(port)));
        // Once it's this device's, a plain bind for IPv4 is refused too.
        let ours = bind(all(port)).expect("free");
        assert!(UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).is_err());
        assert!(UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).is_err());
        drop(ours);
    }

    /// With this many of about 16,000 ports held, one of these would get a
    /// held one all but surely if nothing looked. Those held for IPv6 only
    /// are free for IPv4, so it has to try another one.
    #[test]
    fn the_system_never_picks_a_held_port() {
        let mut held: Vec<UdpSocket> = (0..100)
            .map(|_| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("bind"))
            .collect();
        // None where IPv6 is off.
        held.extend((0..100).filter_map(|_| UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)).ok()));
        let ports: HashSet<u16> = held
            .iter()
            .map(|s| s.local_addr().expect("addr").port())
            .collect();
        for _ in 0..1500 {
            let ours = bind(all(0)).expect("bind");
            let port = ours.local_addr().expect("addr").port();
            assert!(!ports.contains(&port), "{port} is held");
        }
    }
}
