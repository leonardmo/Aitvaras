//! Ports of this device that one command gets (D31, `run_with_ports`).
//!
//! Seatbelt opens a port by its number, for whoever has it: the rule can't
//! say "only on loopback" or "only while the command's own server listens
//! there". So whoever starts such a command looks at who listens where
//! ([`listeners`]), before the start and for as long as it runs.
//!
//! macOS only. Elsewhere a policy with ports is refused ([`crate::wrap`]).

use std::net::IpAddr;

/// Whether this system can open single ports for one command.
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// A program that listens on a TCP port of this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    /// `None`: every address, or one this code can't read.
    pub address: Option<IpAddr>,
    pub port: u16,
    pub pid: u32,
}

impl Listener {
    /// Whether only programs on this device reach it.
    pub fn is_loopback(&self) -> bool {
        self.address.is_some_and(|ip| ip.is_loopback())
    }
}

/// The user's programs that listen on TCP here. Programs of others, such as
/// the system's, aren't in it: [`in_use`] finds those. An error when it can't
/// be read: nobody may take that for "nobody".
///
/// Through `lsof`, because `netstat`, which knows everyone's, answers an
/// empty list to a program that the system doesn't trust with it.
#[cfg(target_os = "macos")]
pub async fn listeners() -> std::io::Result<Vec<Listener>> {
    use std::io::Error;
    use std::process::Stdio;
    use std::time::Duration;

    // `lsof` says the same when it finds nobody and when it may not look. So
    // there is always one to find: a single one, as a new one each time could
    // get the very port that a command is about to use. Nobody answers there.
    static KNOWN: std::sync::OnceLock<(std::net::TcpListener, u16)> = std::sync::OnceLock::new();
    let port = match KNOWN.get() {
        Some((_, port)) => *port,
        None => {
            let known = std::net::TcpListener::bind("127.0.0.1:0")?;
            let port = known.local_addr()?.port();
            KNOWN.get_or_init(|| (known, port)).1
        }
    };
    let run = tokio::process::Command::new("/usr/sbin/lsof")
        .args(["-nPw", "-iTCP", "-sTCP:LISTEN", "-Fpn"])
        .env_clear()
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(5), run)
        .await
        .map_err(|_| Error::other("lsof didn't answer"))??;
    let all = parse(&String::from_utf8_lossy(&output.stdout));
    let own = std::process::id();
    if !all.iter().any(|l| l.port == port && l.pid == own) {
        return Err(Error::other("lsof doesn't show who listens"));
    }
    Ok(all)
}

#[cfg(not(target_os = "macos"))]
pub async fn listeners() -> std::io::Result<Vec<Listener>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// `lsof -Fpn`: a line `p<pid>`, then one `n<address>:<port>` for each of
/// that program's sockets.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse(text: &str) -> Vec<Listener> {
    let mut pid = 0;
    let mut all = Vec::new();
    for line in text.lines() {
        if let Some(id) = line.strip_prefix('p') {
            // 0 is nobody's, so an unreadable one belongs to no command.
            pid = id.parse().unwrap_or(0);
        } else if let Some((address, port)) = line
            .strip_prefix('n')
            .and_then(|name| name.rsplit_once(':'))
            && let Ok(port) = port.parse()
        {
            all.push(Listener {
                address: address.trim_matches(['[', ']']).parse().ok(),
                port,
                pid,
            });
        }
    }
    all
}

/// Whether any program, of any user, listens on `port` of this device.
/// Not while a command starts that is to listen there: it takes the port for
/// a moment.
pub fn in_use(port: u16) -> std::io::Result<bool> {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

    let mut addresses: Vec<IpAddr> = vec![
        Ipv4Addr::UNSPECIFIED.into(),
        Ipv4Addr::LOCALHOST.into(),
        Ipv6Addr::UNSPECIFIED.into(),
        Ipv6Addr::LOCALHOST.into(),
    ];
    // Without the ones that need an interface's name to be used.
    addresses.extend(
        if_addrs::get_if_addrs()?
            .iter()
            .map(|at| at.ip())
            .filter(|ip| !matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local())),
    );
    for address in addresses {
        let socket = match address {
            IpAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
            IpAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
        };
        // Then only a program at just this address is in the way, not a
        // connection that ended a moment ago.
        socket.set_reuseaddr(true)?;
        match socket.bind(SocketAddr::new(address, port)) {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => return Ok(true),
            // The address went away meanwhile, or IPv6 is off.
            Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable => {}
            other => other?,
        }
    }
    Ok(false)
}

/// Whether something answers on `port` at one of this device's own addresses
/// in a network, so for other devices too. Unlike [`listeners`] this can't be
/// dodged by a server that changes its process all the time, and it never
/// reaches one that is on loopback only.
pub async fn answers_the_network(port: u16) -> std::io::Result<bool> {
    use std::net::{SocketAddr, SocketAddrV6};
    use std::time::Duration;

    let mut tries = tokio::task::JoinSet::new();
    for at in if_addrs::get_if_addrs()? {
        let address = match at.ip() {
            ip if ip.is_loopback() => continue,
            // Such an address counts only with its interface.
            IpAddr::V6(ip) if ip.is_unicast_link_local() => {
                SocketAddrV6::new(ip, port, 0, at.index.unwrap_or(0)).into()
            }
            ip => SocketAddr::new(ip, port),
        };
        tries.spawn(async move {
            let connected = tokio::net::TcpStream::connect(address);
            let connected = tokio::time::timeout(Duration::from_millis(300), connected).await;
            matches!(connected, Ok(Ok(_)))
        });
    }
    while let Some(answered) = tries.join_next().await {
        if answered.unwrap_or(false) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listening_program_is_read_with_its_address() {
        let all = parse(
            "p42\nf3\nn127.0.0.1:3000\nf4\nn[::1]:3000\np7\nf1\nn*:3001\nn192.0.2.4:3002\n\
             pjunk\nn127.0.0.1:3003\nnodd\nn127.0.0.1:x\n",
        );
        let seen: Vec<_> = all
            .iter()
            .map(|l| (l.pid, l.port, l.is_loopback()))
            .collect();
        assert_eq!(
            seen,
            [
                (42, 3000, true),
                (42, 3000, true),
                (7, 3001, false),
                (7, 3002, false),
                (0, 3003, true)
            ]
        );
        assert!(parse("").is_empty());
    }

    /// The real list: a new listener is in it, with this process as its
    /// owner, and gone once it is closed.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_systems_list_names_this_process() {
        let open = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = open.local_addr().unwrap().port();
        let find = |all: Vec<Listener>| all.into_iter().find(|l| l.port == port);
        let found = find(listeners().await.unwrap()).unwrap();
        assert!(found.is_loopback());
        assert_eq!(found.pid, std::process::id());
        drop(open);
        assert_eq!(find(listeners().await.unwrap()), None);
    }

    #[tokio::test]
    async fn only_a_server_beyond_loopback_answers_the_network() {
        for (address, answers) in [("127.0.0.1:0", false), ("0.0.0.0:0", true)] {
            let open = std::net::TcpListener::bind(address).unwrap();
            let port = open.local_addr().unwrap().port();
            let own = if_addrs::get_if_addrs().unwrap();
            // A machine without a network has nobody to answer.
            let answers = answers && own.iter().any(|at| !at.is_loopback());
            assert_eq!(
                answers_the_network(port).await.unwrap(),
                answers,
                "{address}"
            );
        }
    }

    /// Whatever address a program listens at, its port is in use.
    #[tokio::test]
    async fn a_port_is_in_use_at_any_address() {
        let own = if_addrs::get_if_addrs().unwrap();
        let own = own
            .iter()
            .map(|at| at.ip())
            .find(|ip| ip.is_ipv4() && !ip.is_loopback());
        let mut places: Vec<IpAddr> = ["127.0.0.1", "0.0.0.0"].map(|a| a.parse().unwrap()).into();
        if cfg!(target_os = "macos") {
            places.extend(["::1", "::"].map(|a| a.parse::<IpAddr>().unwrap()));
        }
        places.extend(own);
        // Below the ports the system gives to others, who might get it next.
        let mut ports = (30_000 + (std::process::id() % 10_000) as u16..).step_by(7);
        for place in places {
            let port = ports.find(|port| !in_use(*port).unwrap()).unwrap();
            let open = std::net::TcpListener::bind((place, port)).unwrap();
            assert!(in_use(port).unwrap(), "{place}");
            // With a connection that ended a moment ago.
            if place.is_loopback() {
                drop(std::net::TcpStream::connect((place, port)).unwrap());
                drop(open.accept().unwrap());
            }
            drop(open);
            // A program another test starts at this moment may have got it along.
            let closed = (0..100).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(20));
                !in_use(port).unwrap()
            });
            assert!(closed, "{place}");
        }
    }
}
