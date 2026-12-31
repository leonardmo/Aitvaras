//! Test-only: stands in for llama.cpp's `llama-server`. What it does is in
//! its model file: `GGUF <behaviour>`. Never shipped.

#![allow(clippy::print_stderr)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let after = |flag: &str| {
        let at = args.iter().position(|arg| arg == flag);
        at.and_then(|at| args.get(at + 1)).cloned()
    };
    let model = std::fs::read(after("--model").expect("a model")).expect("the model's file");
    let model = String::from_utf8_lossy(&model[..model.len().min(64)]).into_owned();
    let does = model.split_whitespace().nth(1).unwrap_or_default();
    let port = after("--port").expect("a port");
    let host = if does == "everywhere" {
        "0.0.0.0".to_owned()
    } else {
        after("--host").expect("a host")
    };
    match does {
        "no-load" => {
            // As the real one: the reason, then what follows from it.
            eprintln!("load: warning: an old file");
            eprintln!("load: error loading model: unknown model architecture: 'fake'");
            eprintln!("load: failed to load model");
            eprintln!("main: exiting due to model loading error");
            std::process::exit(1);
        }
        "never" => std::thread::sleep(Duration::from_secs(60)),
        _ => {}
    }
    let key = std::env::var("LLAMA_API_KEY").unwrap_or_default();
    // Other programs can read arguments (D31).
    assert!(!key.is_empty() && !args.iter().any(|arg| arg.contains(&key)));
    let listener = TcpListener::bind(format!("{host}:{port}")).expect("its port");
    // Ends by itself should a test ever leave it behind.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(120));
        std::process::exit(3);
    });
    for stream in listener.incoming().flatten() {
        let (key, args, does) = (key.clone(), args.clone(), does.to_owned());
        std::thread::spawn(move || {
            let _ = answer(stream, &key, &args, &does);
        });
    }
}

fn answer(mut stream: TcpStream, key: &str, args: &[String], does: &str) -> std::io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8];
        if stream.read(&mut byte)? == 0 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
    let header = format!("authorization: bearer {key}");
    let knows = head.lines().any(|line| line.eq_ignore_ascii_case(&header)) || does == "keyless";
    let (status, body) = match path.split_once('?').unwrap_or((&path, "")) {
        ("/health", _) => (200, "ok".to_owned()),
        _ if !knows => (401, "no".to_owned()),
        ("/crash", _) => {
            eprintln!("ggml: out of luck");
            std::process::exit(134);
        }
        ("/refuse", _) => {
            eprintln!("srv: error: the request is too long");
            (400, "no".to_owned())
        }
        ("/args", _) => (200, args.join("\n")),
        ("/pid", _) => (200, std::process::id().to_string()),
        ("/read", file) => (
            200,
            format!("{:?}", std::fs::read(file).map(|text| text.len())),
        ),
        ("/write", file) => (200, format!("{:?}", std::fs::write(file, "x"))),
        ("/connect", to) => (200, format!("{:?}", TcpStream::connect(to).map(|_| ()))),
        _ => (200, "{}".to_owned()),
    };
    let length = body.len();
    write!(
        stream,
        "HTTP/1.1 {status} X\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
    )
}
