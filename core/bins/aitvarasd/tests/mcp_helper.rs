//! `aitvarasd mcp`: the server's MCP helper, which agents start in chats.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_aitvarasd");

#[test]
fn it_presents_the_launchs_token_and_relays() {
    let dir = tempfile::tempdir_in("/tmp").expect("dir");
    let socket = dir.path().join("launch.sock");
    let listener = UnixListener::bind(&socket).expect("bind");
    let mut child = Command::new(BIN)
        .args(["mcp", "--socket"])
        .arg(&socket)
        .env_remove("AITVARAS_MCP_PROXY")
        .env("AITVARAS_MCP_TOKEN", "launch-token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start");
    let (stream, _) = listener.accept().expect("accept");
    let mut lines = BufReader::new(stream.try_clone().expect("clone"));
    let mut line = String::new();
    lines.read_line(&mut line).expect("handshake");
    assert_eq!(line, "aitvaras-mcp/1 launch-token\n");

    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(b"from the agent\n").expect("write");
    line.clear();
    lines.read_line(&mut line).expect("relayed");
    assert_eq!(line, "from the agent\n");
    (&stream).write_all(b"from the gateway\n").expect("answer");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    line.clear();
    stdout.read_line(&mut line).expect("relayed");
    assert_eq!(line, "from the gateway\n");

    // The launch ends: so does the helper.
    drop((stream, lines));
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).expect("end");
    assert!(rest.is_empty());
    drop(stdin);
    child.wait().expect("exit");
}

#[test]
fn it_needs_a_token() {
    let output = Command::new(BIN)
        .args(["mcp", "--socket", "/nonexistent/launch.sock"])
        .env_remove("AITVARAS_MCP_TOKEN")
        .output()
        .expect("run");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no launch token"));
}
