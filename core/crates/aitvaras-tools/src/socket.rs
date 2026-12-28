//! The gateway's socket and the helper's handshake.
//!
//! The socket sits in a directory only the user can open (0700), and the
//! socket itself is 0600; the gateway also checks each connection's peer
//! user. The helper's first line is [`HANDSHAKE`], a space and the token.
//! Anything else, a line that's too long or one that takes too long, and
//! the connection is closed without a byte sent back.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::net::UnixListener;
use tokio_util::sync::CancellationToken;

use crate::launch::MAX_TOKEN_LEN;

/// The helper's first line starts with this, then a space and the token.
pub const HANDSHAKE: &str = "aitvaras-mcp/1";

/// The file name of a socket that serves every launch.
pub const SOCKET_NAME: &str = "gateway.sock";

/// What every socket's file name in the gateway's directory ends with.
const SOCKET_SUFFIX: &str = ".sock";

/// How long a new connection may take to send its handshake.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

const MAX_LINE: usize = HANDSHAKE.len() + 1 + MAX_TOKEN_LEN + 1;

/// A bound socket and the user who may connect to it.
#[derive(Debug)]
pub struct BoundSocket {
    pub listener: UnixListener,
    pub path: PathBuf,
    /// The user that owns the directory; only this user's connections are
    /// served.
    pub uid: u32,
    /// The socket file's (device, inode).
    pub inode: (u64, u64),
}

/// A file's (device, inode).
pub fn file_id(path: &Path) -> io::Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}

/// Binds `<dir>/gateway.sock`. Creates `dir` with mode 0700, or refuses one
/// another user owns or others can open. A stale socket from an earlier run
/// is replaced, but not one a running gateway still answers on; any other
/// file there is left alone and binding fails.
pub fn bind(dir: &Path) -> io::Result<BoundSocket> {
    bind_as(dir, SOCKET_NAME)
}

/// [`bind`] with a socket name of its own: one launch's socket.
pub(crate) fn bind_launch(dir: &Path) -> io::Result<BoundSocket> {
    // Short: a Unix socket's path has about 100 bytes.
    let mut id = [0u8; 4];
    getrandom::fill(&mut id).map_err(io::Error::other)?;
    let id = u32::from_ne_bytes(id);
    bind_as(dir, &format!("{id:08x}{SOCKET_SUFFIX}"))
}

/// Gets `dir` ready for the launches' sockets: creates it, and removes the
/// sockets a crashed run left behind. Fails for what [`bind`] refuses.
pub fn prepare(dir: &Path) -> io::Result<()> {
    // One socket and back: what stops it would stop every launch's.
    let probe = bind_launch(dir)?;
    drop(probe.listener);
    fs::remove_file(&probe.path)?;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let socket = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(SOCKET_SUFFIX))
            && fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_socket());
        // Only one nobody answers on: another instance's stays.
        if socket && UnixStream::connect(&path).is_err() {
            let _ = fs::remove_file(&path);
        }
    }
    Ok(())
}

fn bind_as(dir: &Path, name: &str) -> io::Result<BoundSocket> {
    let path = dir.join(name);
    let address = SocketAddr::from_pathname(&path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("invalid gateway socket path: {error}"),
        )
    })?;
    match fs::DirBuilder::new()
        .mode(0o700)
        .recursive(false)
        .create(dir)
    {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(io::Error::other(
            "the gateway's directory is not a directory",
        ));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "the gateway's directory can be opened by other users",
        ));
    }
    // A directory another user owns with 0700 can't be written into, so
    // binding below fails there; the owner is this process's user.
    let uid = meta.uid();
    match fs::symlink_metadata(&path) {
        Ok(existing) if existing.file_type().is_socket() => {
            if UnixStream::connect_addr(&address).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "another gateway is serving this directory",
                ));
            }
            fs::remove_file(&path)?;
        }
        Ok(_) => {
            return Err(io::Error::other(
                "a file that isn't a socket is in the gateway's place",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind_addr(&address.into())?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let inode = file_id(&path)?;
    Ok(BoundSocket {
        listener,
        path,
        uid,
        inode,
    })
}

/// Reads the handshake line and returns the token, or `None` if the line is
/// malformed, too long or late. Reads byte by byte so nothing after the line
/// is consumed.
pub(crate) async fn read_handshake<S: AsyncRead + Unpin>(stream: &mut S) -> Option<String> {
    let read = async {
        let mut line = Vec::with_capacity(MAX_LINE);
        loop {
            let byte = stream.read_u8().await.ok()?;
            if byte == b'\n' {
                break;
            }
            if line.len() == MAX_LINE {
                return None;
            }
            line.push(byte);
        }
        let line = String::from_utf8(line).ok()?;
        let token = line.strip_prefix(HANDSHAKE)?.strip_prefix(' ')?;
        let valid = !token.is_empty()
            && token.len() <= MAX_TOKEN_LEN
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        valid.then(|| token.to_owned())
    };
    tokio::time::timeout(HANDSHAKE_TIMEOUT, read)
        .await
        .ok()
        .flatten()
}

/// A connection that says as soon as the other end has closed it.
pub(crate) struct Watched<S> {
    stream: S,
    gone: CancellationToken,
}

impl<S> Watched<S> {
    pub(crate) fn new(stream: S, gone: CancellationToken) -> Self {
        Self { stream, gone }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Watched<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let (before, room) = (buf.filled().len(), buf.remaining() > 0);
        let read = Pin::new(&mut self.stream).poll_read(cx, buf);
        let ended = match &read {
            Poll::Ready(Ok(())) => room && buf.filled().len() == before,
            Poll::Ready(Err(_)) => true,
            Poll::Pending => false,
        };
        if ended {
            self.gone.cancel();
        }
        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One byte, then what the case says.
    struct Ends(Vec<Option<io::Result<u8>>>);

    impl AsyncRead for Ends {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            match self.0.pop() {
                Some(Some(Ok(byte))) => buf.put_slice(&[byte]),
                Some(Some(Err(error))) => return Poll::Ready(Err(error)),
                Some(None) => {}
                None => return Poll::Pending,
            }
            Poll::Ready(Ok(()))
        }
    }

    /// A clean end and a broken connection both count as closed.
    #[tokio::test]
    async fn a_closed_connection_is_noticed_however_it_ends() {
        let reset = io::ErrorKind::ConnectionReset;
        for end in [None, Some(Err(reset.into()))] {
            let gone = CancellationToken::new();
            let mut stream = Watched::new(Ends(vec![end, Some(Ok(b'x'))]), gone.clone());
            assert_eq!(stream.read_u8().await.unwrap(), b'x');
            assert!(!gone.is_cancelled());
            assert!(stream.read_u8().await.is_err());
            assert!(gone.is_cancelled());
        }
    }
    use tokio::io::AsyncWriteExt;

    async fn handshake(bytes: &[u8]) -> Option<String> {
        let (mut client, mut server) = tokio::io::duplex(1024);
        client.write_all(bytes).await.unwrap();
        drop(client);
        read_handshake(&mut server).await
    }

    #[tokio::test]
    async fn reads_the_token_and_nothing_after_it() {
        let (mut client, mut server) = tokio::io::duplex(1024);
        client
            .write_all(b"aitvaras-mcp/1 abc_DEF-123\n{\"jsonrpc\"")
            .await
            .unwrap();
        assert_eq!(
            read_handshake(&mut server).await.as_deref(),
            Some("abc_DEF-123")
        );
        let mut rest = [0u8; 10];
        server.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"{\"jsonrpc\"");
    }

    #[tokio::test]
    async fn refuses_anything_else() {
        let long = format!("aitvaras-mcp/1 {}\n", "a".repeat(MAX_TOKEN_LEN + 1));
        for bad in [
            &b"aitvaras-mcp/1\n"[..],
            b"aitvaras-mcp/1 \n",
            b"aitvaras-mcp/2 abc\n",
            b"aitvaras-mcp/1 abc def\n",
            b"aitvaras-mcp/1 abc",
            b"{\"jsonrpc\":\"2.0\"}\n",
            b"aitvaras-mcp/1 \xff\n",
            long.as_bytes(),
        ] {
            assert_eq!(
                handshake(bad).await,
                None,
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_connection_times_out() {
        let (_client, mut server) = tokio::io::duplex(1024);
        assert_eq!(read_handshake(&mut server).await, None);
    }

    #[tokio::test]
    async fn binds_privately_and_replaces_a_stale_socket() {
        // sockaddr_un is much shorter than the filesystem's path limit.
        let base = tempfile::tempdir_in("/tmp").unwrap();
        let dir = base.path().join("gw");
        let first = bind(&dir).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&first.path), 0o600);
        // A running gateway keeps its socket.
        let refused = bind(&dir).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::AddrInUse);
        drop(first);
        // The file stays behind, as after a crash.
        assert!(bind(&dir).is_ok());
    }

    #[tokio::test]
    async fn preparing_removes_only_the_sockets_of_crashed_runs() {
        let base = tempfile::tempdir_in("/tmp").unwrap();
        let dir = base.path().join("gw");
        prepare(&dir).unwrap();
        let running = bind_launch(&dir).unwrap();
        let crashed = bind_launch(&dir).unwrap();
        drop(crashed.listener);
        fs::write(dir.join("note.sock"), b"not a socket").unwrap();
        prepare(&dir).unwrap();
        assert!(running.path.exists());
        assert!(!crashed.path.exists());
        assert!(dir.join("note.sock").exists());
    }

    #[tokio::test]
    async fn rejects_an_overlong_socket_path_before_creating_the_directory() {
        let base = tempfile::tempdir_in("/tmp").unwrap();
        let dir = base.path().join("x".repeat(120));
        let error = bind(&dir).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("invalid gateway socket path"));
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn refuses_an_open_directory_or_a_foreign_file() {
        let base = tempfile::tempdir_in("/tmp").unwrap();
        let open = base.path().join("open");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(bind(&open).is_err());

        let dir = base.path().join("gw");
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        fs::write(dir.join(SOCKET_NAME), b"not a socket").unwrap();
        assert!(bind(&dir).is_err());
        assert_eq!(fs::read(dir.join(SOCKET_NAME)).unwrap(), b"not a socket");
    }
}
