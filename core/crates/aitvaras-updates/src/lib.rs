//! What makes an update trustworthy, for every platform whose updates this
//! core checks itself (D32): the server and the Android app. The Mac's go
//! through Sparkle, with the same key.
//!
//! A release carries a manifest per product (version, and per target the
//! file's name and SHA-256) and an Ed25519 signature over
//! [`SIGNING_CONTEXT`] followed by the manifest's exact bytes, base64.
//! Everything fails closed: a wrong signature, another product's manifest, a
//! version that isn't newer, a missing target, a file with another checksum.
//! aws-lc-rs verifies; nothing here is custom crypto.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Prefixed to the manifest before signing, so a signature made for
/// anything else can never pass as an update signature.
pub const SIGNING_CONTEXT: &[u8] = b"aitvaras-update-manifest-v1\n";
/// The releases of the public repository (D32: no update server).
pub const RELEASES: &str = "https://github.com/leonardmo/Aitvaras/releases";

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("this build has no update key, so it can't verify updates")]
    NoKey,
    #[error("the update signature is not valid; nothing was installed")]
    BadSignature,
    #[error("the update manifest is malformed: {0}")]
    Manifest(String),
    #[error("the release is for {found:?}, not {wanted}")]
    WrongProduct { found: String, wanted: String },
    #[error("version {offered} is not newer than the running {running}; nothing was installed")]
    NotNewer { offered: String, running: String },
    #[error("the release has no build for {0}")]
    NoAsset(String),
    #[error("the downloaded archive doesn't match the signed checksum; nothing was installed")]
    ChecksumMismatch,
    #[error("the archive is malformed: {0}")]
    Archive(String),
    #[error("the new binary didn't start correctly: {0}")]
    NewBinary(String),
    #[error("download failed: {0}")]
    Download(String),
    #[error("{0} is larger than allowed")]
    TooLarge(&'static str),
    #[error("{0}")]
    Io(String),
}

impl From<std::io::Error> for UpdateError {
    fn from(e: std::io::Error) -> Self {
        UpdateError::Io(e.to_string())
    }
}

/// The Ed25519 public key updates must be signed with.
#[derive(Clone, PartialEq, Eq)]
pub struct UpdateKey([u8; 32]);

impl std::fmt::Debug for UpdateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UpdateKey(..)")
    }
}

impl UpdateKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        UpdateKey(bytes)
    }

    /// A base64 raw 32-byte key.
    pub fn from_base64(text: &str) -> Option<Self> {
        let bytes = STANDARD.decode(text.trim()).ok()?;
        Some(UpdateKey(bytes.try_into().ok()?))
    }

    /// Checks `signature` (base64) over the context and `manifest`.
    pub fn verify(&self, manifest: &[u8], signature: &[u8]) -> Result<(), UpdateError> {
        let text = std::str::from_utf8(signature).map_err(|_| UpdateError::BadSignature)?;
        let raw = STANDARD
            .decode(text.trim())
            .map_err(|_| UpdateError::BadSignature)?;
        let mut message = Vec::with_capacity(SIGNING_CONTEXT.len() + manifest.len());
        message.extend_from_slice(SIGNING_CONTEXT);
        message.extend_from_slice(manifest);
        aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ED25519, &self.0)
            .verify(&message, &raw)
            .map_err(|_| UpdateError::BadSignature)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub product: String,
    pub version: String,
    pub assets: Vec<Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    /// `<os>-<arch>` as Rust names them, such as `linux-x86_64`.
    pub target: String,
    /// A plain file name in the same release.
    pub file: String,
    /// Hex SHA-256 of the archive.
    pub sha256: String,
}

/// The target this binary runs on.
pub fn current_target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// A verified offer: newer than the running version, for this target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub asset: Asset,
}

/// Where releases come from.
#[derive(Clone, Debug)]
pub struct Feed {
    /// `<base>/latest/download/<file>` is the newest release's file and
    /// `<base>/download/v<version>/<file>` a given one's.
    pub base: String,
    /// Plain HTTP, for tests on loopback only.
    pub allow_http: bool,
}

impl Feed {
    pub fn github() -> Self {
        Feed {
            base: RELEASES.to_owned(),
            allow_http: false,
        }
    }

    /// The address of a file below the releases.
    pub fn url(&self, path: &str) -> Result<String, UpdateError> {
        let base = self.base.trim_end_matches('/');
        if !base.starts_with("https://") && !(self.allow_http && base.starts_with("http://")) {
            return Err(UpdateError::Download("updates only come over HTTPS".into()));
        }
        Ok(format!("{base}/{path}"))
    }
}

/// Checks a manifest and its signature against the running version.
/// `Ok(None)`: verified, but nothing newer.
pub fn verify_offer(
    key: &UpdateKey,
    manifest_bytes: &[u8],
    signature: &[u8],
    product: &str,
    running: &str,
    target: &str,
) -> Result<Option<Release>, UpdateError> {
    let manifest = verify_manifest(key, manifest_bytes, signature, product)?;
    let offered = semver::Version::parse(&manifest.version)
        .map_err(|e| UpdateError::Manifest(format!("version: {e}")))?;
    let current = semver::Version::parse(running)
        .map_err(|e| UpdateError::Manifest(format!("running version: {e}")))?;
    if offered <= current {
        return Ok(None);
    }
    asset_for(manifest, target).map(Some)
}

/// Checks the signature first, then whose manifest it is.
pub fn verify_manifest(
    key: &UpdateKey,
    manifest_bytes: &[u8],
    signature: &[u8],
    product: &str,
) -> Result<Manifest, UpdateError> {
    key.verify(manifest_bytes, signature)?;
    let manifest: Manifest =
        serde_json::from_slice(manifest_bytes).map_err(|e| UpdateError::Manifest(e.to_string()))?;
    if manifest.product != product {
        return Err(UpdateError::WrongProduct {
            found: manifest.product,
            wanted: product.to_owned(),
        });
    }
    Ok(manifest)
}

/// The signed file for `target`, if its name and checksum are well formed.
pub fn asset_for(manifest: Manifest, target: &str) -> Result<Release, UpdateError> {
    let asset = manifest
        .assets
        .into_iter()
        .find(|a| a.target == target)
        .ok_or_else(|| UpdateError::NoAsset(target.to_owned()))?;
    if !is_plain_file_name(&asset.file) {
        return Err(UpdateError::Manifest("asset file name".into()));
    }
    if asset.sha256.len() != 64 || !asset.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UpdateError::Manifest("asset checksum".into()));
    }
    Ok(Release {
        version: manifest.version,
        asset,
    })
}

pub fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// One program's manifest in a release.
#[derive(Clone, Copy, Debug)]
pub struct Product {
    /// Its name in the manifest. A manifest signed for another one is refused.
    pub name: &'static str,
    /// The manifest's file; its signature is the same with `.sig`.
    pub manifest: &'static str,
}

/// Fetches and verifies the newest release's manifest. `Ok(None)`: verified,
/// but nothing newer.
pub async fn check(
    client: &reqwest::Client,
    feed: &Feed,
    key: &UpdateKey,
    product: Product,
    running: &str,
) -> Result<Option<Release>, UpdateError> {
    let url = feed.url(&format!("latest/download/{}", product.manifest))?;
    let manifest = fetch_small(client, &url).await?;
    let signature = fetch_small(client, &format!("{url}.sig")).await?;
    verify_offer(
        key,
        &manifest,
        &signature,
        product.name,
        running,
        &current_target(),
    )
}

/// A client for `feed`, from a builder that already has what is particular to
/// the program: its name, how long it waits, on Android the certificates.
pub fn http_client(
    builder: reqwest::ClientBuilder,
    feed: &Feed,
) -> Result<reqwest::Client, UpdateError> {
    builder
        // Redirects (GitHub sends downloads to its file host) stay on HTTPS.
        .https_only(!feed.allow_http)
        .build()
        .map_err(|e| UpdateError::Download(e.to_string()))
}

/// A manifest or signature, which is small.
pub async fn fetch_small(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, UpdateError> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| UpdateError::Download(e.without_url().to_string()))?;
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| UpdateError::Download(e.without_url().to_string()))?
    {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(UpdateError::TooLarge("the manifest"));
        }
    }
    Ok(body)
}

/// Downloads `url` to a new private file at `path`, and fails unless its
/// SHA-256 is the signed one. The caller removes the file on an error.
pub async fn download_to(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
    expected_sha256: &str,
    max: u64,
) -> Result<(), UpdateError> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| UpdateError::Download(e.without_url().to_string()))?;
    let mut file = create_private(path)?;
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| UpdateError::Download(e.without_url().to_string()))?
    {
        total += chunk.len() as u64;
        if total > max {
            return Err(UpdateError::TooLarge("the download"));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)?;
    }
    file.sync_all()?;
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if !digest.eq_ignore_ascii_case(expected_sha256) {
        return Err(UpdateError::ChecksumMismatch);
    }
    Ok(())
}

/// A new file only this user can read; one that is there is removed.
pub fn create_private(path: &Path) -> Result<File, UpdateError> {
    let _ = std::fs::remove_file(path);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_file_names_only() {
        assert!(is_plain_file_name("aitvarasd-1.2.3-linux-x86_64.tar.gz"));
        for bad in ["", ".", "..", "../x", "a/b", "a\\b", "x?y=1", "%2e%2e"] {
            assert!(!is_plain_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn http_feeds_are_refused_unless_allowed() {
        let feed = Feed {
            base: "http://127.0.0.1:1".into(),
            allow_http: false,
        };
        assert!(feed.url("x").is_err());
        assert!(Feed::github().url("x").is_ok());
    }

    /// Also where a redirect would lead: the client refuses before it connects.
    #[tokio::test]
    async fn the_client_speaks_https_only() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        let client = http_client(reqwest::Client::builder(), &Feed::github()).unwrap();
        assert!(client.get(&url).send().await.unwrap_err().is_builder());
    }
}
