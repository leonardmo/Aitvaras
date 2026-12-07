//! `aitvaras-mcp --socket <path>`: the stdio MCP server every agent CLI
//! starts as `aitvaras`. It connects to the gateway, presents the launch's
//! token from `AITVARAS_MCP_TOKEN` (never from the command line) and then
//! passes bytes both ways until either side ends. It understands nothing
//! of MCP itself; the gateway does.
//!
//! Inside Aitvaras's sandbox no Unix socket is reachable (D31), so there
//! `AITVARAS_MCP_PROXY` names the launch's proxy and the helper asks it for
//! a tunnel to the gateway instead. Outside the sandbox (Full access) it is
//! empty and the helper connects to the socket itself.

use std::process::ExitCode;

use aitvaras_sandbox::proxy::GATEWAY_HOST;
use aitvaras_tools::socket::HANDSHAKE;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy};
use tokio::net::{TcpStream, UnixStream};

/// The variables the CLI passes on from its own environment
/// (`aitvaras_agents::launch::TOKEN_ENV` and `PROXY_ENV`).
const TOKEN_ENV: &str = "AITVARAS_MCP_TOKEN";
const PROXY_ENV: &str = "AITVARAS_MCP_PROXY";

/// The longest proxy reply head the helper reads.
const MAX_REPLY: usize = 1024;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let socket = match (args.next().as_deref(), args.next(), args.next()) {
        (Some("--socket"), Some(path), None) => path,
        _ => return fail("usage: aitvaras-mcp --socket <path>"),
    };
    let Ok(token) = std::env::var(TOKEN_ENV) else {
        return fail("no launch token: start me from an Aitvaras launch");
    };
    let proxy = std::env::var(PROXY_ENV).unwrap_or_default();
    if proxy.is_empty() {
        match UnixStream::connect(&socket).await {
            Ok(stream) => relay(stream, &token).await,
            Err(_) => fail("the Aitvaras gateway isn't running"),
        }
    } else {
        match through_proxy(&proxy).await {
            Ok(stream) => relay(stream, &token).await,
            Err(message) => fail(&message),
        }
    }
}

/// A tunnel to the gateway through the launch's proxy.
async fn through_proxy(proxy: &str) -> Result<TcpStream, String> {
    let mut stream = TcpStream::connect(proxy)
        .await
        .map_err(|_| "the sandbox's proxy isn't reachable".to_owned())?;
    let request =
        format!("CONNECT {GATEWAY_HOST}:443 HTTP/1.1\r\nHost: {GATEWAY_HOST}:443\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|_| "the sandbox's proxy closed the connection".to_owned())?;
    // Byte by byte up to the blank line, so nothing after it is consumed.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() == MAX_REPLY {
            return Err("the sandbox's proxy sent a reply that's too long".to_owned());
        }
        let byte = stream
            .read_u8()
            .await
            .map_err(|_| "the sandbox's proxy closed the connection".to_owned())?;
        head.push(byte);
    }
    let status = String::from_utf8_lossy(&head);
    let status = status.lines().next().unwrap_or_default();
    if status.split(' ').nth(1) == Some("200") {
        Ok(stream)
    } else if status.split(' ').nth(1) == Some("502") {
        Err("the Aitvaras gateway isn't running".to_owned())
    } else {
        Err(format!("the sandbox's proxy refused the gateway: {status}"))
    }
}

/// Presents the token, then passes bytes both ways.
async fn relay<S>(mut stream: S, token: &str) -> ExitCode
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let handshake = format!("{HANDSHAKE} {token}\n");
    if stream.write_all(handshake.as_bytes()).await.is_err() {
        return fail("the Aitvaras gateway closed the connection");
    }
    drop(handshake);
    let (mut from_gateway, mut to_gateway) = tokio::io::split(stream);
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let up = async {
        let _ = copy(&mut stdin, &mut to_gateway).await;
        let _ = to_gateway.shutdown().await;
    };
    let down = async {
        let _ = copy(&mut from_gateway, &mut stdout).await;
        let _ = stdout.flush().await;
    };
    // The CLI closing stdin or the gateway closing the socket ends the
    // launch's connection.
    tokio::select! {
        () = up => {}
        () = down => {}
    }
    // Exit now: returning would wait for the blocking stdin read, which
    // ends only when the CLI closes stdin, so a closed gateway connection
    // would leave the helper hanging.
    std::process::exit(0)
}

#[allow(clippy::print_stderr)]
fn fail(message: &str) -> ExitCode {
    eprintln!("aitvaras-mcp: {message}");
    ExitCode::FAILURE
}
