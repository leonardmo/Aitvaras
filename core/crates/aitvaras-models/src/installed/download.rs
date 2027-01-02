//! Downloads one file whose size and SHA-256 are known before. It gets its
//! name only once both are right, so a file with that name was whole. Until
//! then it is `<name>.part`, which the next try goes on from.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, RANGE};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::watch;

use super::pin::Sha256Hex;
use super::system::System;

const CONNECT: Duration = Duration::from_secs(20);
/// A server that says nothing for this long is given up on.
const SILENCE: Duration = Duration::from_secs(60);
/// Tries in a row that bring nothing new.
const TRIES: u32 = 4;
/// Written at once.
const CHUNK: usize = 1 << 20;
/// Left free on the disk, or the system gets into trouble.
pub const DISK_RESERVE: u64 = 2_000_000_000;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DownloadError {
    #[error("The download was interrupted. It goes on from where it stopped.")]
    Interrupted,
    #[error("The server refused the download ({0}).")]
    Refused(u16),
    #[error("The downloaded file isn't the one Aitvaras knows, so it was deleted.")]
    WrongFile,
    #[error("Not enough space on the disk.")]
    DiskFull {
        /// Bytes still to come, with the space to leave free.
        needs: u64,
        free: u64,
    },
    #[error("Paused.")]
    Paused,
    #[error("The file can't be saved: {0}")]
    Disk(String),
}

impl From<io::Error> for DownloadError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
                DownloadError::DiskFull { needs: 0, free: 0 }
            }
            _ => DownloadError::Disk(error.to_string()),
        }
    }
}

/// A file to download.
#[derive(Clone, Debug)]
pub struct Remote {
    pub url: String,
    pub size: u64,
    pub sha256: Sha256Hex,
}

#[derive(Clone, Debug)]
pub struct Downloader {
    client: reqwest::Client,
    github: String,
    hugging_face: String,
    /// Before the second try; each further one waits twice as long.
    wait: Duration,
}

impl Downloader {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            client: client(true)?,
            github: "https://github.com".into(),
            hugging_face: "https://huggingface.co".into(),
            wait: Duration::from_secs(2),
        })
    }

    /// Tests: everything comes from the server at `address`, without TLS.
    #[cfg(feature = "testing")]
    pub fn from_test_server(address: &str) -> Self {
        Self {
            client: client(false).expect("a client"),
            github: address.to_owned(),
            hugging_face: address.to_owned(),
            wait: Duration::from_millis(5),
        }
    }

    /// For the CLIs' own sources (#637). A redirect ends the download, but
    /// for the one GitHub makes from a release's file to its file server.
    pub fn for_copies() -> io::Result<Self> {
        Ok(Self {
            client: client_with(true, reqwest::redirect::Policy::custom(github_files))?,
            github: String::new(),
            hugging_face: String::new(),
            wait: Duration::from_secs(2),
        })
    }

    /// Tests: [`Downloader::for_copies`] without TLS.
    #[cfg(feature = "testing")]
    pub fn for_copies_in_tests() -> Self {
        Self {
            client: client_with(false, reqwest::redirect::Policy::custom(github_files))
                .expect("a client"),
            github: String::new(),
            hugging_face: String::new(),
            wait: Duration::from_millis(5),
        }
    }

    /// A short text at `url`, at most `max` bytes: a version number, a
    /// manifest, a signature. Longer, or not a plain 200, is refused.
    pub async fn small(&self, url: &str, max: usize) -> Result<Vec<u8>, DownloadError> {
        let mut answer = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|_| DownloadError::Interrupted)?;
        if answer.status() != StatusCode::OK {
            return Err(DownloadError::Refused(answer.status().as_u16()));
        }
        let mut text = Vec::new();
        loop {
            match tokio::time::timeout(SILENCE, answer.chunk()).await {
                Ok(Ok(Some(chunk))) if text.len() + chunk.len() <= max => {
                    text.extend_from_slice(&chunk);
                }
                Ok(Ok(Some(_))) => return Err(DownloadError::WrongFile),
                Ok(Ok(None)) => return Ok(text),
                Ok(Err(_)) | Err(_) => return Err(DownloadError::Interrupted),
            }
        }
    }

    pub(super) fn engine_url(&self, release: &super::EngineRelease, name: &str) -> String {
        let (base, repository, version) = (&self.github, &release.repository, &release.version);
        format!("{base}/{repository}/releases/download/{version}/{name}")
    }

    pub(super) fn model_url(&self, model: &super::ModelFile) -> String {
        let (base, repository) = (&self.hugging_face, &model.repository);
        format!(
            "{base}/{repository}/resolve/{}/{}",
            model.revision, model.file
        )
    }

    /// Downloads `remote` to `to`, going on from what an earlier try left.
    /// `done` tells the bytes that are there; `stop` turning true, or its
    /// sender going, pauses.
    pub async fn fetch(
        &self,
        remote: &Remote,
        to: &Path,
        system: &dyn System,
        done: &watch::Sender<u64>,
        mut stop: watch::Receiver<bool>,
    ) -> Result<(), DownloadError> {
        let part = part_of(to);
        let mut wait = self.wait;
        let mut tries = 0;
        loop {
            let before = size_of(&part).await?;
            if before > remote.size {
                tokio::fs::remove_file(&part).await?;
                continue;
            }
            if before == remote.size {
                break;
            }
            let needs = (remote.size - before).saturating_add(DISK_RESERVE);
            let folder = part.parent().unwrap_or(Path::new("/"));
            let free = system.free_disk(folder)?;
            if free < needs {
                return Err(DownloadError::DiskFull { needs, free });
            }
            match self.once(remote, &part, before, done, &mut stop).await {
                Ok(()) => {}
                Err(DownloadError::Interrupted) => {
                    if size_of(&part).await? > before {
                        (tries, wait) = (0, self.wait);
                    }
                    tries += 1;
                    if tries >= TRIES {
                        return Err(DownloadError::Interrupted);
                    }
                    tokio::select! {
                        _ = stop.wait_for(|stop| *stop) => return Err(DownloadError::Paused),
                        () = tokio::time::sleep(wait) => {}
                    }
                    wait *= 2;
                }
                Err(error) => return Err(error),
            }
        }
        done.send_replace(remote.size);
        // What is on the disk is what counts, not what came over the network.
        let (checked, wanted) = (part.clone(), remote.sha256.clone());
        let check = tokio::task::spawn_blocking(move || {
            std::fs::File::open(&checked)?.sync_all()?;
            Ok::<_, io::Error>(Sha256Hex::of_file(&checked)? == wanted)
        });
        // A large file takes a while. Given up, it is only read to its end.
        let right = tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => return Err(DownloadError::Paused),
            right = check => right,
        };
        let right = right.map_err(|error| DownloadError::Disk(error.to_string()))??;
        if !right {
            tokio::fs::remove_file(&part).await?;
            done.send_replace(0);
            return Err(DownloadError::WrongFile);
        }
        tokio::fs::rename(&part, to).await?;
        Ok(())
    }

    /// One request, for what comes after the `have` bytes in `part`.
    async fn once(
        &self,
        remote: &Remote,
        part: &Path,
        have: u64,
        done: &watch::Sender<u64>,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<(), DownloadError> {
        let mut request = self.client.get(&remote.url);
        if have > 0 {
            request = request.header(RANGE, format!("bytes={have}-"));
        }
        let answer = tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => return Err(DownloadError::Paused),
            answer = request.send() => answer,
        };
        let mut answer = answer.map_err(|error| {
            // Such as a redirect to an address without TLS.
            if error.is_redirect() || error.is_builder() {
                DownloadError::Refused(0)
            } else {
                DownloadError::Interrupted
            }
        })?;
        let status = answer.status();
        let mut have = have;
        match status {
            StatusCode::PARTIAL_CONTENT if have > 0 => {
                let range = answer.headers().get(CONTENT_RANGE);
                let right = range
                    .and_then(|range| range.to_str().ok())
                    .is_some_and(|range| range.starts_with(&format!("bytes {have}-")));
                if !right {
                    return Err(DownloadError::Refused(status.as_u16()));
                }
            }
            // All of it, from a server that can't go on from the middle.
            StatusCode::OK => have = 0,
            _ if status.is_server_error() || matches!(status.as_u16(), 408 | 425 | 429) => {
                return Err(DownloadError::Interrupted);
            }
            _ => return Err(DownloadError::Refused(status.as_u16())),
        }
        if answer
            .content_length()
            .is_some_and(|length| length != remote.size - have)
        {
            return Err(DownloadError::WrongFile);
        }
        let mut file = open(part).await?;
        file.set_len(have).await?;
        file.seek(io::SeekFrom::Start(have)).await?;
        done.send_replace(have);
        let mut waiting = Vec::with_capacity(CHUNK);
        loop {
            // Only waiting for the network is cut short, never a write.
            let chunk = tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => None,
                chunk = answer.chunk() => Some(chunk),
            };
            if let Some(Ok(Some(chunk))) = &chunk {
                have += chunk.len() as u64;
                if have > remote.size {
                    drop(file);
                    tokio::fs::remove_file(part).await?;
                    return Err(DownloadError::WrongFile);
                }
                waiting.extend_from_slice(chunk);
                if waiting.len() < CHUNK {
                    continue;
                }
            }
            file.write_all(&waiting).await?;
            file.flush().await?;
            waiting.clear();
            done.send_replace(have);
            match chunk {
                None => return Err(DownloadError::Paused),
                Some(Ok(Some(_))) => {}
                Some(Ok(None)) if have == remote.size => return Ok(()),
                Some(Ok(None) | Err(_)) => return Err(DownloadError::Interrupted),
            }
        }
    }
}

/// Follows a release's file on GitHub to GitHub's file server, once.
/// Any other redirect is the answer itself, which isn't a file.
fn github_files(attempt: reqwest::redirect::Attempt<'_>) -> reqwest::redirect::Action {
    let known = match attempt.previous() {
        [from] => is_github_file(from, attempt.url()),
        _ => false,
    };
    if known {
        attempt.follow()
    } else {
        attempt.stop()
    }
}

fn is_github_file(from: &reqwest::Url, to: &reqwest::Url) -> bool {
    let https = |url: &reqwest::Url| url.scheme() == "https" && url.port().is_none();
    https(from)
        && https(to)
        && from.host_str() == Some("github.com")
        && from.path().contains("/releases/download/")
        && to.host_str() == Some("release-assets.githubusercontent.com")
}

fn client(https_only: bool) -> io::Result<reqwest::Client> {
    // Both hosts send downloads on to their file servers.
    client_with(https_only, reqwest::redirect::Policy::limited(5))
}

fn client_with(
    https_only: bool,
    redirects: reqwest::redirect::Policy,
) -> io::Result<reqwest::Client> {
    client_builder()?
        .redirect(redirects)
        .https_only(https_only)
        .build()
        .map_err(io::Error::other)
}

/// What every download of an app shares: how long it waits, what it says
/// about itself, and on Android the system's certificates.
pub fn client_builder() -> io::Result<reqwest::ClientBuilder> {
    let client = reqwest::Client::builder()
        .connect_timeout(CONNECT)
        .read_timeout(SILENCE)
        .referer(false)
        .user_agent("aitvaras");
    #[cfg(target_os = "android")]
    let client = client.tls_certs_only(super::roots::of_the_system()?);
    Ok(client)
}

/// Where a file is while it isn't whole.
pub(super) fn part_of(to: &Path) -> PathBuf {
    let mut name = to.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

async fn size_of(path: &Path) -> io::Result<u64> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => Ok(meta.len()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error),
    }
}

async fn open(part: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).write(true).truncate(false);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(part).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_githubs_own_file_server_is_followed() {
        let url = |text: &str| reqwest::Url::parse(text).unwrap();
        let file = "https://github.com/openai/codex/releases/download/rust-v1.0.0/a.tar.gz";
        let server = "https://release-assets.githubusercontent.com/a?b=c";
        assert!(is_github_file(&url(file), &url(server)));
        for (from, to) in [
            (file, "https://example.org/a"),
            (file, "http://release-assets.githubusercontent.com/a"),
            (file, "https://release-assets.githubusercontent.com:8443/a"),
            (
                file,
                "https://release-assets.githubusercontent.com.example.org/a",
            ),
            (
                file,
                "https://github.com/someone/else/releases/download/1/a",
            ),
            ("https://github.com/openai/codex/login", server),
            ("https://downloads.claude.ai/a/releases/download/b", server),
            (server, server),
        ] {
            assert!(!is_github_file(&url(from), &url(to)), "{from} to {to}");
        }
    }

    #[test]
    fn a_disk_that_fills_up_meanwhile_is_a_full_disk() {
        let full = DownloadError::from(io::Error::from(io::ErrorKind::StorageFull));
        assert!(matches!(full, DownloadError::DiskFull { .. }));
    }
}
