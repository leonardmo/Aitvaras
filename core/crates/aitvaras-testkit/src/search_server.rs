//! A search service for tests: one canned answer to every request, on a
//! loopback port, and every request kept as it came.

use std::sync::{Arc, Mutex, PoisonError};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

#[derive(Debug, Default)]
struct State {
    /// The status, further header lines and the body.
    answer: Mutex<(u16, String, String)>,
    requests: Mutex<Vec<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stops when dropped.
#[derive(Debug)]
pub struct FakeSearchServer {
    address: String,
    state: Arc<State>,
    task: JoinHandle<()>,
}

impl FakeSearchServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a loopback port");
        let address = format!("http://{}", listener.local_addr().expect("its address"));
        let state = Arc::new(State::default());
        let shared = state.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let _ = serve(stream, &shared).await;
            }
        });
        FakeSearchServer {
            address,
            state,
            task,
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn answer(&self, status: u16, body: impl Into<String>) {
        *lock(&self.state.answer) = (status, String::new(), body.into());
    }

    pub fn redirect(&self, to: &str) {
        *lock(&self.state.answer) = (302, format!("location: {to}\r\n"), String::new());
    }

    /// Every request so far: its first line, headers and body.
    pub fn requests(&self) -> Vec<String> {
        lock(&self.state.requests).clone()
    }
}

impl Drop for FakeSearchServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut stream: TcpStream, state: &State) -> std::io::Result<()> {
    let mut request = Vec::new();
    let mut part = [0; 4096];
    loop {
        let read = stream.read(&mut part).await?;
        if read == 0 {
            break;
        }
        request.extend_from_slice(&part[..read]);
        let text = String::from_utf8_lossy(&request);
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let length = head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.trim().parse().ok())
            .unwrap_or(0);
        if body.len() >= length {
            break;
        }
    }
    lock(&state.requests).push(String::from_utf8_lossy(&request).into_owned());
    let (status, headers, body) = lock(&state.answer).clone();
    let answer = format!(
        "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n{body}",
        body.len()
    );
    stream.write_all(answer.as_bytes()).await?;
    stream.shutdown().await
}
