//! Where a server is. A private address says little: `192.168.1.20` is the
//! user's own machine at home and somebody else's in a café. So a server in
//! the network is known by hardware there, and one behind a VPN by this
//! device's own address in that VPN.
//!
//! On Linux that is the server's network card, or the router's for one behind
//! it. macOS shows other machines' cards only to programs it trusts, which a
//! self-signed build isn't, so there it is the network's own signature: the
//! card of its router. That tells networks apart, but not two machines that
//! had the same address in one.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use aitvaras_model::mcp::is_private;
use aitvaras_model::model_server::ServerAddress;
use async_trait::async_trait;
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

const CONNECT: Duration = Duration::from_secs(2);
const LOOKUP: Duration = Duration::from_secs(3);
const COMMAND: Duration = Duration::from_secs(2);
/// Addresses of one name that are tried.
const MAX_ADDRESSES: usize = 8;

/// Where a server is, seen from this device right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// On this device's loopback.
    Loopback,
    /// In a private network, with what tells it from the same address in
    /// another one; `None` when that can't be told.
    Private(Option<String>),
    /// On the internet.
    Public,
}

/// What confirming a server on loopback is stored as.
const LOOPBACK: &str = "loopback";

impl Place {
    /// What the user's confirmation is stored as; `None` where there is
    /// nothing to confirm.
    pub fn key(&self) -> Option<&str> {
        match self {
            Place::Loopback => Some(LOOPBACK),
            Place::Private(id) => id.as_deref(),
            Place::Public => None,
        }
    }
}

/// The network as this device sees it.
#[async_trait]
pub trait Network: Send + Sync + std::fmt::Debug {
    async fn addresses(&self, host: &str, port: u16) -> io::Result<Vec<IpAddr>>;

    /// Connects once and returns the address requests then go to (at the
    /// same port), which is `at` everywhere but in tests.
    async fn connect(&self, at: SocketAddr) -> io::Result<SocketAddr> {
        TcpStream::connect(at).await?;
        Ok(at)
    }

    /// What tells the private network `ip` is in from another one with the
    /// same addresses. Asked right after a connection to it.
    async fn identity(&self, ip: IpAddr) -> Option<String>;
}

/// A server that took a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reached {
    /// Requests go to exactly this address, so that a name can't lead
    /// somewhere else after it was checked.
    pub at: SocketAddr,
    pub place: Place,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unreachable {
    #[error("Nothing answers at this address.")]
    Down,
    #[error("A server on the internet needs https://.")]
    Unencrypted,
    #[error("This device doesn't ask model servers itself.")]
    NotHere,
}

/// Looks a server up and connects to it once.
pub async fn reach(network: &dyn Network, address: &ServerAddress) -> Result<Reached, Unreachable> {
    // The TLS library panics on Android until the app has handed it its
    // context. Nothing runs models there (#110), so nothing needs it to.
    if cfg!(target_os = "android") && address.encrypted() {
        return Err(Unreachable::NotHere);
    }
    let port = address.port();
    let found = match address.ip() {
        Some(ip) => vec![ip],
        None => tokio::time::timeout(LOOKUP, network.addresses(address.host(), port))
            .await
            .map_err(|_| Unreachable::Down)?
            .map_err(|_| Unreachable::Down)?
            .into_iter()
            .map(|ip| ip.to_canonical())
            .collect(),
    };
    // One public address among a name's makes the name a public one.
    let public = found.iter().any(|ip| !is_private(*ip));
    if public && !address.encrypted() {
        return Err(Unreachable::Unencrypted);
    }
    for ip in found.into_iter().take(MAX_ADDRESSES) {
        let at = SocketAddr::new(ip, port);
        let Ok(Ok(at)) = tokio::time::timeout(CONNECT, network.connect(at)).await else {
            continue;
        };
        let place = if public {
            Place::Public
        } else if ip.is_loopback() {
            Place::Loopback
        } else {
            Place::Private(network.identity(ip).await)
        };
        return Ok(Reached { at, place });
    }
    Err(Unreachable::Down)
}

/// This device's own network, from the system's routing and neighbor tables.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemNetwork;

#[async_trait]
impl Network for SystemNetwork {
    async fn addresses(&self, host: &str, port: u16) -> io::Result<Vec<IpAddr>> {
        Ok(tokio::net::lookup_host((host, port))
            .await?
            .map(|address| address.ip())
            .collect())
    }

    async fn identity(&self, ip: IpAddr) -> Option<String> {
        let interfaces = if_addrs::get_if_addrs().ok()?;
        if interfaces.iter().any(|interface| interface.ip() == ip) {
            // An address of this device's own.
            return Some("self".to_owned());
        }
        let hop = next_hop(ip).await?;
        let own = interfaces
            .iter()
            .find(|own| own.name == hop.interface && own.ip().is_ipv4() == ip.is_ipv4())?;
        if own.is_p2p() {
            return Some(format!("tunnel {}", own.ip()));
        }
        hardware(ip, &hop).await
    }
}

/// How packets for an address leave this device.
#[derive(Debug, PartialEq, Eq)]
struct Hop {
    interface: String,
    /// The router, if it isn't in this device's own network.
    gateway: Option<IpAddr>,
}

/// Runs one of the system's own network tools, by its full path.
async fn output(programs: &[&str], args: &[&str], input: &str) -> Option<String> {
    let program = programs.iter().find(|path| Path::new(path).exists())?;
    let run = async {
        let mut child = tokio::process::Command::new(program)
            .args(args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        // Dropped at once, so that the program sees its end.
        let _ = child.stdin.take()?.write_all(input.as_bytes()).await;
        child.wait_with_output().await.ok()
    };
    let output = tokio::time::timeout(COMMAND, run).await.ok()??;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(target_os = "macos")]
async fn next_hop(ip: IpAddr) -> Option<Hop> {
    let family = if ip.is_ipv6() { "-inet6" } else { "-inet" };
    let text = output(
        &["/sbin/route"],
        &["-n", "get", family, &ip.to_string()],
        "",
    )
    .await?;
    bsd_route(&text)
}

/// The router's card, as macOS keeps it for each network it is in.
#[cfg(target_os = "macos")]
async fn hardware(_: IpAddr, hop: &Hop) -> Option<String> {
    let networks = "show State:/Network/Service/[^/]+/IPv4 pattern\nquit\n";
    let text = output(&["/usr/sbin/scutil"], &[], networks).await?;
    Some(format!("network {}", mac_router(&text, &hop.interface)?))
}

#[cfg(not(target_os = "macos"))]
const IP: &[&str] = &["/usr/sbin/ip", "/sbin/ip", "/usr/bin/ip", "/bin/ip"];

#[cfg(not(target_os = "macos"))]
async fn next_hop(ip: IpAddr) -> Option<Hop> {
    linux_route(&output(IP, &["-j", "route", "get", &ip.to_string()], "").await?)
}

#[cfg(not(target_os = "macos"))]
async fn hardware(ip: IpAddr, hop: &Hop) -> Option<String> {
    let neighbor = hop.gateway.unwrap_or(ip).to_string();
    let args = ["-j", "neigh", "show", &neighbor, "dev", &hop.interface];
    let card = linux_neighbor(&output(IP, &args, "").await?)?;
    Some(match hop.gateway {
        Some(_) => format!("behind {card}"),
        None => format!("card {card}"),
    })
}

/// `route -n get`: `interface: en0`, and `gateway: 192.0.2.1` for an address
/// behind a router.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bsd_route(text: &str) -> Option<Hop> {
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(name))
            .map(str::trim)
    };
    let gateway = match field("gateway:") {
        // `fe80::1%en0`; anything else that isn't an address is unknown.
        Some(gateway) => Some(gateway.split('%').next()?.parse().ok()?),
        None => None,
    };
    Some(Hop {
        interface: field("interface:")?.to_owned(),
        gateway,
    })
}

/// `scutil`'s list of networks: the router's card of the one network this
/// interface is in, from
/// `NetworkSignature : IPv4.Router=192.0.2.1;IPv4.RouterHardwareAddress=0a:…`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_router(text: &str, interface: &str) -> Option<String> {
    let mut found = text
        .split("\n  State:/Network/Service/")
        .skip(1)
        .filter_map(|network| {
            // Deeper lines belong to a list inside.
            let field = |name: &str| {
                network.lines().find_map(|line| {
                    let line = line.strip_prefix("    ")?.strip_prefix(name)?;
                    line.strip_prefix(" : ")
                })
            };
            (field("InterfaceName") == Some(interface)).then(|| {
                field("NetworkSignature")?
                    .split(';')
                    .find_map(|part| part.strip_prefix("IPv4.RouterHardwareAddress="))
                    .and_then(card)
            })
        });
    let router = found.next()??;
    found
        .all(|other| other.as_ref() == Some(&router))
        .then_some(router)
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn linux_route(text: &str) -> Option<Hop> {
    let routes: Vec<Value> = serde_json::from_str(text).ok()?;
    let route = routes.first()?;
    let gateway = match route.get("gateway") {
        Some(gateway) => Some(gateway.as_str()?.parse().ok()?),
        // A next hop of the other family, which `card` couldn't look up.
        None if route.get("via").is_some() => return None,
        None => None,
    };
    Some(Hop {
        interface: route.get("dev")?.as_str()?.to_owned(),
        gateway,
    })
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn linux_neighbor(text: &str) -> Option<String> {
    let neighbors: Vec<Value> = serde_json::from_str(text).ok()?;
    card(neighbors.first()?.get("lladdr")?.as_str()?)
}

/// Cards a pair of routers shares (VRRP, HSRP, GLBP, FortiGate's HA): the
/// same ones in every network that has such a pair.
const SHARED: &[&[u8]] = &[
    &[0x00, 0x00, 0x5e, 0x00, 0x01],
    &[0x00, 0x00, 0x5e, 0x00, 0x02],
    &[0x00, 0x00, 0x0c, 0x07, 0xac],
    &[0x00, 0x00, 0x0c, 0x9f],
    &[0x00, 0x05, 0x73, 0xa0],
    &[0x00, 0x07, 0xb4],
    &[0x00, 0x09, 0x0f, 0x09],
];

/// The one network card named in an answer, written the same way each
/// time (`0a:1b:…`). `None` for none, several, or one that says nothing.
fn card(text: &str) -> Option<String> {
    let mut cards = text
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .filter_map(|word| {
            let parts: Vec<u8> = word
                .split(':')
                .map(|part| {
                    let hex = (1..=2).contains(&part.len());
                    hex.then(|| u8::from_str_radix(part, 16).ok()).flatten()
                })
                .collect::<Option<_>>()?;
            <[u8; 6]>::try_from(parts).ok()
        });
    let card = cards.next()?;
    let one = cards.all(|other| other == card);
    let shared = SHARED.iter().any(|shared| card.starts_with(shared));
    (one && !shared && card != [0; 6] && card != [0xff; 6])
        .then(|| card.map(|part| format!("{part:02x}")).join(":"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systems_answers_are_read() {
        let direct = "   route to: 192.168.1.20\ndestination: 192.168.1.20\n  interface: en0\n";
        let hop = |interface: &str, gateway: Option<&str>| Hop {
            interface: interface.into(),
            gateway: gateway.map(|ip| ip.parse().unwrap()),
        };
        assert_eq!(bsd_route(direct), Some(hop("en0", None)));
        let routed = "destination: default\n    gateway: 192.168.1.1\n  interface: en0\n";
        assert_eq!(bsd_route(routed), Some(hop("en0", Some("192.168.1.1"))));
        // A next hop that can't be read isn't a direct one.
        assert_eq!(bsd_route("gateway: link#4\ninterface: en0\n"), None);
        assert_eq!(bsd_route(""), None);

        let direct = r#"[{"dst":"192.168.1.20","dev":"eth0","prefsrc":"192.168.1.5"}]"#;
        assert_eq!(linux_route(direct), Some(hop("eth0", None)));
        let routed = r#"[{"dst":"10.0.5.2","gateway":"192.168.1.1","dev":"eth0"}]"#;
        assert_eq!(linux_route(routed), Some(hop("eth0", Some("192.168.1.1"))));
        let other =
            r#"[{"dst":"10.0.5.2","via":{"family":"inet6","host":"fe80::1"},"dev":"eth0"}]"#;
        assert_eq!(linux_route(other), None);
        assert_eq!(linux_route("[]"), None);
        let neighbor = r#"[{"dst":"192.168.1.20","lladdr":"0a:00:5e:00:53:01"}]"#;
        assert_eq!(
            linux_neighbor(neighbor).as_deref(),
            Some("0a:00:5e:00:53:01")
        );
        assert_eq!(linux_neighbor(r#"[{"state":["FAILED"]}]"#), None);
    }

    #[test]
    fn a_card_is_written_one_way() {
        let written = Some("0a:00:5e:00:53:01");
        assert_eq!(card("a:0:5e:0:53:1").as_deref(), written);
        assert_eq!(card("0A:00:5E:00:53:01").as_deref(), written);
        for nothing in [
            "",
            "(incomplete)",
            "0:0:0:0:0:0",
            "ff:ff:ff:ff:ff:ff",
            "a:0:5e:0:53",
            "a:0:5e:0:53:1 a:0:5e:0:53:2",
            // Router pairs use the same ones everywhere.
            "0:0:5e:0:1:1",
            "0:0:5e:0:2:1",
            "0:0:c:7:ac:1",
            "0:0:c:9f:f0:1",
            "0:7:b4:0:1:1",
            "0:5:73:a0:0:1",
            "0:9:f:9:0:1",
        ] {
            assert_eq!(card(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn macos_names_a_network_by_its_router() {
        let network = |interface: &str, card: &str| {
            format!(
                "  State:/Network/Service/A/IPv4 : <dictionary> {{\n    Addresses : <array> \
                 {{\n      0 : 192.168.1.5\n    }}\n    InterfaceName : {interface}\n    \
                 NetworkSignature : IPv4.Router=192.168.1.1;IPv4.RouterHardwareAddress={card}\n  \
                 }}\n"
            )
        };
        let list = |networks: &[String]| format!("<dictionary> {{\n{}}}\n", networks.concat());
        let (home, other) = ("0a:00:5e:00:53:01", "0a:00:5e:00:53:02");
        let two = list(&[network("en1", other), network("en0", home)]);
        assert_eq!(mac_router(&two, "en0").as_deref(), Some(home));
        assert_eq!(mac_router(&two, "en1").as_deref(), Some(other));
        assert_eq!(mac_router(&two, "en"), None);
        // Two networks on one interface: which one isn't known.
        let both = list(&[network("en0", home), network("en0", other)]);
        assert_eq!(mac_router(&both, "en0"), None);
        // Just joined, or without a router.
        let unsigned = "<dictionary> {\n  State:/Network/Service/A/IPv4 : <dictionary> {\n    \
                        InterfaceName : en0\n  }\n}\n";
        assert_eq!(mac_router(unsigned, "en0"), None);
        assert_eq!(mac_router("No such key\n", "en0"), None);
    }

    #[derive(Debug)]
    struct Names(Vec<IpAddr>);

    #[async_trait]
    impl Network for Names {
        async fn addresses(&self, _: &str, _: u16) -> io::Result<Vec<IpAddr>> {
            Ok(self.0.clone())
        }
        async fn identity(&self, _: IpAddr) -> Option<String> {
            None
        }
    }

    /// Attack: a name that leads to this device and to the internet.
    #[tokio::test]
    async fn a_name_with_a_public_address_is_public() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let here: IpAddr = "127.0.0.1".parse().unwrap();
        let names = Names(vec![here, "8.8.8.8".parse().unwrap()]);
        let plain = ServerAddress::parse(&format!("http://box.example:{port}")).unwrap();
        assert_eq!(reach(&names, &plain).await, Err(Unreachable::Unencrypted));
        let encrypted = ServerAddress::parse(&format!("https://box.example:{port}")).unwrap();
        let reached = reach(&names, &encrypted).await.unwrap();
        assert_eq!(reached.place, Place::Public);

        let reached = reach(&Names(vec![here]), &plain).await.unwrap();
        assert_eq!(reached.place, Place::Loopback);
        assert_eq!(reached.at, SocketAddr::new(here, port));
        assert_eq!(reach(&Names(vec![]), &plain).await, Err(Unreachable::Down));
    }
}
