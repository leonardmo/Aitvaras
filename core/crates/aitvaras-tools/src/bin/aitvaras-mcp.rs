//! Entry point for the stdio gateway relay.

#![allow(clippy::print_stderr)]

use std::path::Path;
use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let socket = match (args.next().as_deref(), args.next(), args.next()) {
        (Some("--socket"), Some(path), None) => path,
        _ => {
            eprintln!("usage: aitvaras-mcp --socket <path>");
            return ExitCode::FAILURE;
        }
    };
    aitvaras_tools::helper::run(Path::new(&socket)).await
}
