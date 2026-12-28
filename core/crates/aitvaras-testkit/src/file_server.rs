//! A download server for tests: one file at every path, on a loopback port,
//! with the ways a download goes wrong.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// How one request is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// What was asked for, a range included.
    Whole,
    /// As [`Answer::Whole`], but the connection ends after these bytes.
    Cut(usize),
    /// As [`Answer::Cut`], but the connection stays open and says nothing.
    Hang(usize),
    /// Everything from the start, also when a range was asked for.
    NoRange,
    /// Goes on from the wrong byte.
    WrongRange,
    /// Doesn't say how long it is, and goes on after its end.
    Endless,
    Status(u16),
    Redirect(String),
}

#[derive(Debug, Default)]
struct State {
    file: Mutex<Vec<u8>>,
    at: Mutex<std::collections::HashMap<String, Vec<u8>>>,
    next: Mutex<VecDeque<Answer>>,
    requests: Mutex<Vec<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stops when dropped.
#[derive(Debug)]
pub struct FakeFileServer {
    address: String,
    state: Arc<State>,
    task: JoinHandle<()>,
}

impl FakeFileServer {
    pub async fn start(file: impl Into<Vec<u8>>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a loopback port");
        let address = format!("http://{}", listener.local_addr().expect("its address"));
        let state = Arc::new(State::default());
        *lock(&state.file) = file.into();
        let shared = state.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = shared.clone();
                tokio::spawn(async move {
                    let _ = serve(stream, &state).await;
                });
            }
        });
        FakeFileServer {
            address,
            state,
            task,
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn serve(&self, file: impl Into<Vec<u8>>) {
        *lock(&self.state.file) = file.into();
    }

    /// Another file at this path, as the request's first line names it
    /// (lower case, with its `/`).
    pub fn serve_at(&self, path: &str, file: impl Into<Vec<u8>>) {
        lock(&self.state.at).insert(path.to_ascii_lowercase(), file.into());
    }

    /// The next requests' answers; those after them get the whole file.
    pub fn next(&self, answers: impl IntoIterator<Item = Answer>) {
        lock(&self.state.next).extend(answers);
    }

    /// The requests so far: their first line, and the range if there was one.
    pub fn requests(&self) -> Vec<String> {
        lock(&self.state.requests).clone()
    }
}

impl Drop for FakeFileServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut stream: TcpStream, state: &State) -> std::io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8];
        if stream.read(&mut byte).await? == 0 || head.len() > 16_384 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
    let range = head
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .map(str::to_owned);
    let first = head.lines().next().unwrap_or_default();
    lock(&state.requests).push(match &range {
        Some(range) => format!("{first} {range}"),
        None => first.to_owned(),
    });
    let answer = lock(&state.next).pop_front().unwrap_or(Answer::Whole);
    let path = first.split(' ').nth(1).unwrap_or_default();
    let file = match lock(&state.at).get(path) {
        Some(file) => file.clone(),
        None => lock(&state.file).clone(),
    };
    let from: usize = range
        .as_deref()
        .and_then(|range| range.strip_suffix('-'))
        .and_then(|from| from.parse().ok())
        .filter(|_| answer != Answer::NoRange)
        .unwrap_or(0);
    let status = match &answer {
        Answer::Status(status) => {
            let text =
                format!("HTTP/1.1 {status} No\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            return stream.write_all(text.as_bytes()).await;
        }
        Answer::Redirect(to) => {
            let text = format!(
                "HTTP/1.1 302 Found\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            return stream.write_all(text.as_bytes()).await;
        }
        _ if range.is_some() && answer != Answer::NoRange => "206 Partial Content",
        _ => "200 OK",
    };
    let body = file.get(from..).unwrap_or_default();
    let said = if answer == Answer::WrongRange {
        0
    } else {
        from
    };
    let mut text = format!(
        "HTTP/1.1 {status}\r\ncontent-range: bytes {said}-{}/{}\r\nconnection: close\r\n",
        file.len().saturating_sub(1),
        file.len()
    );
    if answer != Answer::Endless {
        text.push_str(&format!("content-length: {}\r\n", body.len()));
    }
    text.push_str("\r\n");
    stream.write_all(text.as_bytes()).await?;
    match answer {
        Answer::Cut(bytes) | Answer::Hang(bytes) => {
            stream.write_all(&body[..bytes.min(body.len())]).await?;
            stream.flush().await?;
            if matches!(answer, Answer::Hang(_)) {
                // Until the client goes.
                let _ = stream.read(&mut [0u8]).await;
            }
        }
        Answer::Endless => {
            stream.write_all(body).await?;
            loop {
                stream.write_all(&[0u8; 4096]).await?;
            }
        }
        _ => stream.write_all(body).await?,
    }
    stream.shutdown().await
}
