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

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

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

/// Which hosts a launch may reach. An entry is a host name (`github.com`)
/// or a suffix (`*.anthropic.com`, which doesn't include `anthropic.com`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostList {
    entries: Vec<String>,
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

    pub fn entries(&self) -> &[String] {
        &self.entries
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
        self.entries
            .iter()
            .any(|entry| match entry.strip_prefix("*.") {
                Some(suffix) => host
                    .strip_suffix(suffix)
                    .is_some_and(|rest| rest.ends_with('.') && rest.len() > 1),
                None => &host == entry,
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
    pub fn start(hosts: HostList) -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let listener = TcpListener::from_std(listener)?;
        let refused = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn(serve(listener, Arc::new(hosts), refused.clone()));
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

async fn serve(listener: TcpListener, hosts: Arc<HostList>, refused: Arc<Mutex<Vec<String>>>) {
    let limit = Arc::new(Semaphore::new(MAX_TUNNELS));
    loop {
        let Ok((client, _)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let hosts = hosts.clone();
        let refused = refused.clone();
        tokio::spawn(async move {
            let _ = tunnel(client, &hosts, &refused).await;
            drop(permit);
        });
    }
}

async fn tunnel(
    mut client: TcpStream,
    hosts: &HostList,
    refused: &Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let (head, rest) = match tokio::time::timeout(TIMEOUT, read_head(&mut client)).await {
        Ok(Ok(parts)) => parts,
        _ => return Ok(()),
    };
    let target = parse_connect(&head);
    let Some((host, port)) = target
        .clone()
        .filter(|(host, port)| *port == HTTPS_PORT && hosts.allows(host))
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
             If the user should decide, ask to run the command outside the sandbox.\n"
        );
        let reply = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(reply.as_bytes()).await?;
        return Ok(());
    };
    let upstream =
        match tokio::time::timeout(TIMEOUT, TcpStream::connect((host.as_str(), port))).await {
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
        let proxy = Proxy::start(HostList::new(["allowed.invalid"])).unwrap();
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
        let proxy = Proxy::start(HostList::new(["allowed.invalid"])).unwrap();
        let reply = ask(&proxy, "CONNECT allowed.invalid:443 HTTP/1.1\r\n\r\n").await;
        assert!(reply.starts_with("HTTP/1.1 502"), "{reply}");
    }

    #[tokio::test]
    async fn garbage_and_oversized_heads_get_nothing() {
        let proxy = Proxy::start(HostList::new(["allowed.invalid"])).unwrap();
        let big = format!(
            "CONNECT allowed.invalid:443 HTTP/1.1\r\nX: {}\r\n\r\n",
            "a".repeat(MAX_HEAD)
        );
        assert_eq!(ask(&proxy, &big).await, "");
    }
}
