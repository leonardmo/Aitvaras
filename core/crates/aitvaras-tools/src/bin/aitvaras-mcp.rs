//! `aitvaras-mcp --socket <path>`: the stdio MCP server every agent CLI
//! starts as `aitvaras`. It connects to the gateway's socket, presents the
//! launch's token from `AITVARAS_MCP_TOKEN` (never from the command line)
//! and then passes bytes both ways until either side ends. It understands
//! nothing of MCP itself; the gateway does.

use std::process::ExitCode;

use aitvaras_tools::socket::HANDSHAKE;
use tokio::io::{AsyncWriteExt, copy};
use tokio::net::UnixStream;

/// The variable the CLI passes on from its own environment
/// (`aitvaras_agents::launch::TOKEN_ENV`).
const TOKEN_ENV: &str = "AITVARAS_MCP_TOKEN";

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
    let mut stream = match UnixStream::connect(&socket).await {
        Ok(stream) => stream,
        Err(_) => return fail("the Aitvaras gateway isn't running"),
    };
    let handshake = format!("{HANDSHAKE} {token}\n");
    drop(token);
    if stream.write_all(handshake.as_bytes()).await.is_err() {
        return fail("the Aitvaras gateway closed the connection");
    }
    drop(handshake);
    let (mut from_gateway, mut to_gateway) = stream.into_split();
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
