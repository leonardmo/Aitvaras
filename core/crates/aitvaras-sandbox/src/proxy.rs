//! The sandbox's only network: an HTTPS `CONNECT` proxy on loopback, one
//! per launch, that opens tunnels to the hosts on its list and nothing
//! else.
//!
//! A sandboxed process can reach only this proxy (Seatbelt allows
//! `localhost:<port>`, Landlock the port), and the launch's environment
//! points `HTTPS_PROXY` at it. The CLI reaches its provider this way, and
//! its commands reach what the mode allows (D31). The proxy sees host names
//! only: traffic stays end-to-end TLS, and names resolve here, outside the
//! sandbox, so no DNS leaves it.
//!
//! It is also the sandbox's only way to Aitvaras's MCP gateway: a tunnel to
//! [`GATEWAY_HOST`] goes to the gateway's Unix socket, so no sandbox has to
//! allow a Unix socket (on Linux only Landlock ABI 9 could limit those to
//! one path). The gateway still wants the launch's token first.
//!
//! For a launch on a local model it also passes requests for [`MODEL_PATH`]
//! on its own port to whatever answers for that model ([`Answers`]), which
//! wants a token of its own.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};

use crate::public::{is_ours, is_public, own_networks};

/// The longest request head the proxy reads.
const MAX_HEAD: usize = 8 * 1024;
/// How long a client may take to send its request, and the proxy to reach
/// the host.
const TIMEOUT: Duration = Duration::from_secs(15);
/// Tunnels open at once per launch.
const MAX_TUNNELS: usize = 256;
/// The only port tunnels go to.
const HTTPS_PORT: u16 = 443;
/// How many refused hosts are remembered for the activity view.
const MAX_REFUSED: usize = 32;

/// The name a tunnel asks for to reach the MCP gateway (port 443). It
/// never resolves: `.invalid` is reserved, and the proxy answers it itself.
pub const GATEWAY_HOST: &str = "gateway.aitvaras.invalid";

/// Requests that start here are for the launch's model, not for a host.
pub const MODEL_PATH: &str = "/v1/";

/// What answers for a launch's model: an HTTP server for one connection.
/// Anything in the sandbox can connect, so it has to check who asks.
pub trait Answers: std::fmt::Debug + Send + Sync {
    /// Handles `stream`, of which `start` was already read, until it ends.
    /// Dropped with the proxy.
    fn answer(&self, stream: TcpStream, start: Vec<u8>)
    -> Pin<Box<dyn Future<Output = ()> + Send>>;

    /// When the model's server last answered while a request to the model was
    /// open. `None`: nobody looked.
    fn last_sign(&self) -> Option<tokio::time::Instant> {
        None
    }
}

/// Which hosts a launch may reach. An entry is a host name (`github.com`)
/// or a suffix (`*.anthropic.com`, which doesn't include `anthropic.com`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostList {
    entries: Vec<String>,
    /// Exact names the user or an agent chose. Unlike the fixed entries
    /// they are reached only at public addresses.
    chosen: Vec<String>,
}

impl HostList {
    pub fn new<I, S>(entries: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut list = Self::default();
        for entry in entries {
            list.add(entry.as_ref());
        }
        list
    }

    pub fn add(&mut self, entry: &str) {
        let entry = entry.trim().trim_end_matches('.').to_ascii_lowercase();
        if !entry.is_empty() && !self.entries.contains(&entry) {
            self.entries.push(entry);
        }
    }

    /// Adds one exact name that isn't from Aitvaras's own lists. A tunnel
    /// to it opens only if none of its addresses is on this device or its
    /// network.
    pub fn add_chosen(&mut self, host: &str) {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if !host.is_empty() && !host.contains('*') && !self.chosen.contains(&host) {
            self.chosen.push(host);
        }
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Whether it has hosts from [`HostList::add_chosen`].
    pub fn has_chosen(&self) -> bool {
        !self.chosen.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.chosen.is_empty()
    }

    pub fn allows(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty()
            || !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        {
            return false;
        }
        self.is_fixed(&host) || self.chosen.contains(&host)
    }

    fn is_fixed(&self, host: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| match entry.strip_prefix("*.") {
                Some(suffix) => host
                    .strip_suffix(suffix)
                    .is_some_and(|rest| rest.ends_with('.') && rest.len() > 1),
                None => host == entry,
            })
    }
}

/// A running proxy. It stops when dropped.
#[derive(Debug)]
pub struct Proxy {
    port: u16,
    task: JoinHandle<()>,
    refused: Arc<Mutex<Vec<String>>>,
}

impl Proxy {
    /// Starts a proxy on a free loopback port. Call inside a Tokio runtime.
    /// `gateway` is the MCP gateway's socket, reached as [`GATEWAY_HOST`].
    pub fn start(hosts: HostList, gateway: Option<PathBuf>) -> std::io::Result<Self> {
        Self::with_model(hosts, gateway, None)
    }

    /// The same, with the launch's model.
    pub fn with_model(
        hosts: HostList,
        gateway: Option<PathBuf>,
        model: Option<Arc<dyn Answers>>,
    ) -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let listener = TcpListener::from_std(listener)?;
        let refused = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn(serve(
            listener,
            Arc::new(Targets {
                hosts,
                gateway,
                model,
            }),
            refused.clone(),
        ));
        Ok(Self {
            port,
            task,
            refused,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The URL for `HTTPS_PROXY` and friends.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Ends it and every connection through it, before it is dropped.
    pub fn stop(&self) {
        self.task.abort();
    }

    /// Hosts the proxy refused, most recent last.
    pub fn refused(&self) -> Vec<String> {
        self.refused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Where tunnels may go.
#[derive(Debug)]
struct Targets {
    hosts: HostList,
    gateway: Option<PathBuf>,
    model: Option<Arc<dyn Answers>>,
}

async fn serve(listener: TcpListener, targets: Arc<Targets>, refused: Arc<Mutex<Vec<String>>>) {
    let limit = Arc::new(Semaphore::new(MAX_TUNNELS));
    // They end with the proxy: a process that outlives its launch or its
    // command keeps no tunnel.
    let mut tunnels = JoinSet::new();
    loop {
        while tunnels.try_join_next().is_some() {}
        let Ok((client, _)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let targets = targets.clone();
        let refused = refused.clone();
        tunnels.spawn(async move {
            let _ = tunnel(client, &targets, &refused).await;
            drop(permit);
        });
    }
}

async fn tunnel(
    mut client: TcpStream,
    targets: &Targets,
    refused: &Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let (head, rest) = match tokio::time::timeout(TIMEOUT, read_head(&mut client)).await {
        Ok(Ok(parts)) => parts,
        _ => return Ok(()),
    };
    let path = head.split(' ').nth(1);
    if let Some(model) = &targets.model
        && path.is_some_and(|path| path.starts_with(MODEL_PATH))
    {
        let start = [head.as_bytes(), &rest].concat();
        model.answer(client, start).await;
        return Ok(());
    }
    let target = parse_connect(&head);
    if let (Some((host, HTTPS_PORT)), Some(gateway)) = (&target, &targets.gateway)
        && host == GATEWAY_HOST
    {
        return to_gateway(client, gateway, &rest).await;
    }
    let Some((host, port)) = target
        .clone()
        .filter(|(host, port)| *port == HTTPS_PORT && targets.hosts.allows(host))
    else {
        let what = target.map_or_else(
            || "this request".to_owned(),
            |(host, port)| format!("{host}:{port}"),
        );
        {
            let mut list = refused
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            list.push(what.clone());
            let excess = list.len().saturating_sub(MAX_REFUSED);
            list.drain(..excess);
        }
        let body = format!(
            "Blocked by Aitvaras's sandbox: {what} isn't reachable in this chat's mode. \
             If a command needs it, use Aitvaras's tool run_with_hosts where this chat has it.\n"
        );
        let reply = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(reply.as_bytes()).await?;
        return Ok(());
    };
    let upstream = match tokio::time::timeout(TIMEOUT, connect(&targets.hosts, &host, port)).await {
        Ok(Ok(stream)) => stream,
        _ => {
            client
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                )
                .await?;
            return Ok(());
        }
    };
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    let mut upstream = upstream;
    if !rest.is_empty() {
        upstream.write_all(&rest).await?;
    }
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

/// Connects to a host the list allows: a chosen one only at public
/// addresses.
async fn connect(hosts: &HostList, host: &str, port: u16) -> std::io::Result<TcpStream> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if hosts.is_fixed(&host) {
        return TcpStream::connect((host.as_str(), port)).await;
    }
    let found = tokio::net::lookup_host((host.as_str(), port)).await?;
    // Connects to what was checked, not to the name again.
    TcpStream::connect(&public_only(found.collect(), &own_networks()?)?[..]).await
}

/// The addresses of a chosen name, if all of them are public. One private
/// address among public ones is refused too.
fn public_only(found: Vec<SocketAddr>, own: &[(IpAddr, u8)]) -> std::io::Result<Vec<SocketAddr>> {
    let private = |address: &SocketAddr| !is_public(address.ip()) || is_ours(address.ip(), own);
    if found.is_empty() || found.iter().any(private) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(found)
}

/// A tunnel to the MCP gateway's socket.
async fn to_gateway(
    mut client: TcpStream,
    gateway: &std::path::Path,
    rest: &[u8],
) -> std::io::Result<()> {
    let Ok(Ok(mut upstream)) = tokio::time::timeout(TIMEOUT, UnixStream::connect(gateway)).await
    else {
        client
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            )
            .await?;
        return Ok(());
    };
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    if !rest.is_empty() {
        upstream.write_all(rest).await?;
    }
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

/// The request head up to the blank line, and any bytes after it.
async fn read_head(client: &mut TcpStream) -> std::io::Result<(String, Vec<u8>)> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let read = client.read(&mut chunk).await?;
        if read == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            if end > MAX_HEAD {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            let rest = buffer.split_off(end + 4);
            let head = String::from_utf8(buffer).map_err(|_| std::io::ErrorKind::InvalidData)?;
            return Ok((head, rest));
        }
        if buffer.len() > MAX_HEAD {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
}

/// `CONNECT host:port HTTP/1.x` → host and port. Anything else (plain HTTP
/// through the proxy, IPv6 literals, missing port) is `None`.
pub fn parse_connect(head: &str) -> Option<(String, u16)> {
    let line = head.lines().next()?;
    let mut parts = line.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if method != "CONNECT" || !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return None;
    }
    let (host, port) = target.rsplit_once(':')?;
    if host.is_empty() || host.contains(['[', ']', '@', '/']) {
        return None;
    }
    Some((host.to_ascii_lowercase(), port.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_match_exactly_or_as_a_suffix() {
        let list = HostList::new(["github.com", "*.anthropic.com"]);
        assert!(list.allows("github.com"));
        assert!(list.allows("GitHub.com."));
        assert!(list.allows("api.anthropic.com"));
        assert!(!list.allows("anthropic.com"));
        assert!(!list.allows("evilanthropic.com"));
        assert!(!list.allows("api.github.com"));
        assert!(!list.allows("github.com.evil.example"));
        assert!(!list.allows("github.com\0"));
        assert!(!list.allows(""));
    }

    #[test]
    fn a_chosen_host_is_one_exact_name() {
        let mut list = HostList::new(["github.com"]);
        list.add_chosen("Files.Example.org.");
        list.add_chosen("*.example.net");
        assert!(list.allows("files.example.org"));
        assert!(!list.allows("example.org"));
        assert!(!list.allows("a.files.example.org"));
        assert!(!list.allows("a.example.net"));
        assert!(!list.is_fixed("files.example.org"));
        assert!(list.is_fixed("github.com"));
    }

    /// Attack: a chosen name whose owner points it at this device or its
    /// network, alone or next to a public address.
    #[test]
    fn a_chosen_host_never_leads_inside() {
        let own = [("93.184.100.7".parse().unwrap(), 24)];
        let check = |found: &[&str]| {
            let found = found.iter().map(|a| a.parse().unwrap()).collect();
            public_only(found, &own).is_ok()
        };
        assert!(check(&["93.184.215.14:443"]));
        for private in [
            "127.0.0.1:443",
            "10.0.0.1:443",
            "169.254.169.254:443",
            "[::1]:443",
            "[::ffff:127.0.0.1]:443",
            "93.184.100.9:443",
        ] {
            assert!(!check(&[private]), "{private}");
            assert!(!check(&["93.184.215.14:443", private]), "{private}");
        }
        assert!(!check(&[]));
    }

    /// The same with a real name: `localhost` resolves everywhere, and
    /// something listens there.
    #[tokio::test]
    async fn a_chosen_name_of_this_device_opens_no_tunnel() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut chosen = HostList::default();
        chosen.add_chosen("localhost");
        let refused = connect(&chosen, "localhost", port).await.unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
        // A name from Aitvaras's own list isn't checked.
        let fixed = HostList::new(["localhost"]);
        assert!(connect(&fixed, "LOCALHOST.", port).await.is_ok());

        let mut hosts = HostList::default();
        hosts.add_chosen("localhost");
        let proxy = Proxy::start(hosts, None).unwrap();
        let reply = ask(&proxy, "CONNECT localhost:443 HTTP/1.1\r\n\r\n").await;
        assert!(reply.starts_with("HTTP/1.1 502"), "{reply}");
    }

    /// Attack: a process that outlives its command keeps its tunnel open.
    #[tokio::test]
    async fn a_tunnel_ends_with_its_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("gw.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let proxy = Proxy::start(HostList::default(), Some(socket)).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", proxy.port()))
            .await
            .unwrap();
        stream
            .write_all(format!("CONNECT {GATEWAY_HOST}:443 HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let _upstream = listener.accept().await.unwrap();
        let mut reply = [0u8; 39];
        stream.read_exact(&mut reply).await.unwrap();
        drop(proxy);
        let end = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut reply)).await;
        assert!(matches!(end, Ok(Ok(0) | Err(_))), "{end:?}");
    }

    #[test]
    fn only_connect_requests_parse() {
        assert_eq!(
            parse_connect("CONNECT api.github.com:443 HTTP/1.1\r\nHost: x\r\n\r\n"),
            Some(("api.github.com".into(), 443))
        );
        assert_eq!(
            parse_connect("GET http://github.com/ HTTP/1.1\r\n\r\n"),
            None
        );
        assert_eq!(parse_connect("CONNECT [::1]:443 HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect("CONNECT github.com HTTP/1.1\r\n\r\n"), None);
        assert_eq!(
            parse_connect("CONNECT a@b.invalid:443 HTTP/1.1\r\n\r\n"),
            None
        );
    }

    async fn ask(proxy: &Proxy, request: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", proxy.port()))
            .await
            .unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut reply)).await;
        String::from_utf8_lossy(&reply).into_owned()
    }

    #[tokio::test]
    async fn a_host_off_the_list_is_refused_and_remembered() {
        let proxy = Proxy::start(HostList::new(["allowed.invalid"]), None).unwrap();
        let reply = ask(&proxy, "CONNECT example.invalid:443 HTTP/1.1\r\n\r\n").await;
        assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
        assert!(reply.contains("Blocked by Aitvaras's sandbox"));
        let reply = ask(&proxy, "CONNECT allowed.invalid:22 HTTP/1.1\r\n\r\n").await;
        assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
        let reply = ask(&proxy, "GET http://allowed.invalid/ HTTP/1.1\r\n\r\n").await;
        assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
        assert_eq!(
            proxy.refused(),
            vec!["example.invalid:443", "allowed.invalid:22", "this request"]
        );
    }

    #[tokio::test]
    async fn an_allowed_host_that_doesnt_resolve_is_a_bad_gateway() {
        let proxy = Proxy::start(HostList::new(["allowed.invalid"]), None).unwrap();
        let reply = ask(&proxy, "CONNECT allowed.invalid:443 HTTP/1.1\r\n\r\n").await;
        assert!(reply.starts_with("HTTP/1.1 502"), "{reply}");
    }

    #[tokio::test]
    async fn the_gateway_name_reaches_the_gateways_socket_only() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("gw.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let gateway = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut line = [0u8; 5];
            stream.read_exact(&mut line).await.unwrap();
            stream.write_all(b"pong\n").await.unwrap();
            line
        });
        let proxy = Proxy::start(HostList::new(["allowed.invalid"]), Some(socket.clone())).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", proxy.port()))
            .await
            .unwrap();
        // Bytes sent right after the head reach the gateway too.
        stream
            .write_all(format!("CONNECT {GATEWAY_HOST}:443 HTTP/1.1\r\n\r\nping\n").as_bytes())
            .await
            .unwrap();
        let mut reply = vec![0u8; "HTTP/1.1 200 Connection Established\r\n\r\npong\n".len()];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(
            String::from_utf8_lossy(&reply),
            "HTTP/1.1 200 Connection Established\r\n\r\npong\n"
        );
        assert_eq!(&gateway.await.unwrap(), b"ping\n");

        // Another port, or a proxy without a gateway, gets nothing there.
        let reply = ask(
            &proxy,
            &format!("CONNECT {GATEWAY_HOST}:80 HTTP/1.1\r\n\r\n"),
        )
        .await;
        assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
        let without = Proxy::start(HostList::new(["allowed.invalid"]), None).unwrap();
        let reply = ask(
            &without,
            &format!("CONNECT {GATEWAY_HOST}:443 HTTP/1.1\r\n\r\n"),
        )
        .await;
        assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
    }

    #[tokio::test]
    async fn a_gateway_that_isnt_running_is_a_bad_gateway() {
        let dir = tempfile::tempdir().unwrap();
        let proxy = Proxy::start(HostList::default(), Some(dir.path().join("gone.sock"))).unwrap();
        let reply = ask(
            &proxy,
            &format!("CONNECT {GATEWAY_HOST}:443 HTTP/1.1\r\n\r\n"),
        )
        .await;
        assert!(reply.starts_with("HTTP/1.1 502"), "{reply}");
    }

    #[tokio::test]
    async fn garbage_and_oversized_heads_get_nothing() {
        let proxy = Proxy::start(HostList::new(["allowed.invalid"]), None).unwrap();
        let big = format!(
            "CONNECT allowed.invalid:443 HTTP/1.1\r\nX: {}\r\n\r\n",
            "a".repeat(MAX_HEAD)
        );
        assert_eq!(ask(&proxy, &big).await, "");
    }
}
