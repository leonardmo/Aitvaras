//! Self-update from GitHub Releases (D32), for the archive install.
//!
//! A release carries `aitvarasd-update.json` (the manifest: version, and
//! per target the archive's file name and SHA-256) and
//! `aitvarasd-update.json.sig` (an Ed25519 signature over
//! [`SIGNING_CONTEXT`] followed by the exact manifest bytes, base64).
//!
//! Order of checks, each one failing closed:
//! 1. The signature verifies against the update key built into this binary
//!    (aws-lc-rs does the verification; nothing here is custom crypto).
//! 2. The manifest is for `aitvarasd`, for this target, and its version is
//!    newer than the running one: an older signed manifest (a downgrade or
//!    a replay) is refused.
//! 3. The archive's SHA-256 matches the signed manifest.
//! 4. Only the two expected entries (`bin/aitvarasd` and the sandbox
//!    helper `bin/aitvaras-sandbox`, regular files) are read from the
//!    archive and written to paths this code chooses, and the files below
//!    `lib/aitvarasd/pi-<version>/` (Pi, D32) into a new folder of their
//!    own. A path there that could lead out of it, a link or a second Pi
//!    refuses the whole archive; other entries are never written.
//! 5. Both new binaries must run and report the signed version.
//!
//! Only then the old binaries are copied to `.previous`, Pi's folder is put
//! in place under its version, which the running server doesn't look at, and
//! each binary is swapped with one `rename`, the helper first (it reads the
//! policies the server sends, and new fields have defaults); if the
//! server's swap fails, the old helper is put back. Leftover temporary
//! files, and the Pi of another version, are removed on the next start.
//!
//! An archive without Pi, or with one that can't be put in place or doesn't
//! start here, still updates: Pi only runs local models, and an update may
//! fix something that can't wait. So Pi is the last step that needs room. [`install_pi`] adds a Pi that is missing.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use aitvaras_agents::pi_release;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Prefixed to the manifest before signing, so a signature made for
/// anything else can never pass as an update signature.
pub const SIGNING_CONTEXT: &[u8] = b"aitvaras-update-manifest-v1\n";
pub const MANIFEST_NAME: &str = "aitvarasd-update.json";
pub const SIGNATURE_NAME: &str = "aitvarasd-update.json.sig";
/// The entry in the release archive that holds the binary.
pub const ARCHIVE_BINARY: &str = "bin/aitvarasd";
/// The entry that holds the sandbox helper agents run in (D31), installed
/// next to the binary, where the server looks for it.
pub const ARCHIVE_HELPER: &str = "bin/aitvaras-sandbox";
/// The helper's file name next to the binary.
pub const HELPER_NAME: &str = "aitvaras-sandbox";
/// The folder in the archive that holds Pi in one named after its version
/// ([`pi_release::folder_name`]).
pub const ARCHIVE_LIBRARY: &str = "lib/aitvarasd/";
/// Pi while it is unpacked, in the server's own library folder.
const STAGED_PI: &str = ".pi.update-new";
/// The releases of the public repository (D32: no update server).
pub const RELEASES: &str = "https://github.com/leonardmo/Aitvaras/releases";

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_BINARY_BYTES: u64 = 512 * 1024 * 1024;
/// What Pi may unpack to: about ten times what it has today, in files and
/// three times in bytes.
const MAX_PI_FILES: usize = 2_000;
const MAX_PI_BYTES: u64 = 384 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const VERSION_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// Temporary files of an update, next to the binary.
const NEW_SUFFIX: &str = ".update-new";
const DOWNLOAD_SUFFIX: &str = ".update-download";
const PREVIOUS_SUFFIX: &str = ".previous";

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("this build has no update key, so it can't verify updates")]
    NoKey,
    #[error("the update signature is not valid; nothing was installed")]
    BadSignature,
    #[error("the update manifest is malformed: {0}")]
    Manifest(String),
    #[error("the release is for {found:?}, not aitvarasd")]
    WrongProduct { found: String },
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

    /// The key built into this binary: the release workflow sets
    /// `AITVARASD_UPDATE_PUBLIC_KEY` at build time (#148). Local and CI
    /// builds have none and refuse to self-update.
    pub fn built_in() -> Option<Self> {
        option_env!("AITVARASD_UPDATE_PUBLIC_KEY").and_then(Self::from_base64)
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

    fn url(&self, path: &str) -> Result<String, UpdateError> {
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
    running: &str,
    target: &str,
) -> Result<Option<Release>, UpdateError> {
    let manifest = verify_manifest(key, manifest_bytes, signature)?;
    let offered = semver::Version::parse(&manifest.version)
        .map_err(|e| UpdateError::Manifest(format!("version: {e}")))?;
    let current = semver::Version::parse(running)
        .map_err(|e| UpdateError::Manifest(format!("running version: {e}")))?;
    if offered <= current {
        return Ok(None);
    }
    asset_for(manifest, target).map(Some)
}

fn verify_manifest(
    key: &UpdateKey,
    manifest_bytes: &[u8],
    signature: &[u8],
) -> Result<Manifest, UpdateError> {
    key.verify(manifest_bytes, signature)?;
    let manifest: Manifest =
        serde_json::from_slice(manifest_bytes).map_err(|e| UpdateError::Manifest(e.to_string()))?;
    if manifest.product != "aitvarasd" {
        return Err(UpdateError::WrongProduct {
            found: manifest.product,
        });
    }
    Ok(manifest)
}

fn asset_for(manifest: Manifest, target: &str) -> Result<Release, UpdateError> {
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

fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Fetches and verifies the newest release's manifest.
pub async fn check(
    client: &reqwest::Client,
    feed: &Feed,
    key: &UpdateKey,
    running: &str,
) -> Result<Option<Release>, UpdateError> {
    let manifest = fetch_small(
        client,
        &feed.url(&format!("latest/download/{MANIFEST_NAME}"))?,
    )
    .await?;
    let signature = fetch_small(
        client,
        &feed.url(&format!("latest/download/{SIGNATURE_NAME}"))?,
    )
    .await?;
    verify_offer(key, &manifest, &signature, running, &current_target())
}

pub fn http_client(feed: &Feed) -> Result<reqwest::Client, UpdateError> {
    reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        // Redirects (GitHub sends downloads to its file host) stay on HTTPS.
        .https_only(!feed.allow_http)
        .user_agent(format!("aitvarasd/{}", crate::VERSION))
        .build()
        .map_err(|e| UpdateError::Download(e.to_string()))
}

async fn fetch_small(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, UpdateError> {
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

/// Downloads, checks and installs `release` over the binary at `exe`.
/// On any error nothing is replaced and temporary files are removed.
pub async fn install(
    client: &reqwest::Client,
    feed: &Feed,
    release: &Release,
    exe: &Path,
) -> Result<Option<String>, UpdateError> {
    let download = sibling(exe, DOWNLOAD_SUFFIX);
    let result = async {
        let url = feed.url(&format!(
            "download/v{}/{}",
            release.version, release.asset.file
        ))?;
        download_to(client, &url, &download, &release.asset.sha256).await?;
        install_archive(&download, &release.version, exe)
    }
    .await;
    let _ = fs::remove_file(&download);
    result
}

async fn download_to(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
    expected_sha256: &str,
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
        if total > MAX_ARCHIVE_BYTES {
            return Err(UpdateError::TooLarge("the archive"));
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

/// Adds the Pi this version ships with, from the running version's own
/// signed release: a server updated by one from before Pi (0.2.0) has only
/// the two binaries. Every check of an update applies, except that the
/// version must be the running one.
pub async fn install_pi(
    client: &reqwest::Client,
    feed: &Feed,
    key: &UpdateKey,
    running: &str,
    exe: &Path,
) -> Result<(), UpdateError> {
    let file = |name: &str| feed.url(&format!("download/v{running}/{name}"));
    let manifest = fetch_small(client, &file(MANIFEST_NAME)?).await?;
    let signature = fetch_small(client, &file(SIGNATURE_NAME)?).await?;
    let manifest = verify_manifest(key, &manifest, &signature)?;
    if manifest.version != running {
        return Err(UpdateError::Manifest(format!(
            "it is for {}, not the running {running}",
            manifest.version
        )));
    }
    let release = asset_for(manifest, &current_target())?;
    let download = sibling(exe, DOWNLOAD_SUFFIX);
    let result = async {
        let url = file(&release.asset.file)?;
        download_to(client, &url, &download, &release.asset.sha256).await?;
        let (archive, exe) = (download.clone(), exe.to_owned());
        tokio::task::spawn_blocking(move || {
            let staged = extract_pi(&archive, &exe)?
                .filter(|pi| pi.name == pi_release::folder_name(pi_release::version()))
                .ok_or_else(|| {
                    UpdateError::Archive(format!("no Pi {} in it", pi_release::version()))
                })?;
            staged.put_in_place()
        })
        .await
        .map_err(|e| UpdateError::Io(e.to_string()))?
    }
    .await;
    let _ = fs::remove_file(&download);
    result
}

/// Pi, unpacked next to its place. Removed again unless it is put there.
#[derive(Debug)]
struct StagedPi {
    folder: PathBuf,
    /// Such as `pi-1.11.0`.
    name: String,
}

impl StagedPi {
    /// One that is there already stays: it was put there whole by the same
    /// rename, and a chat may be running it.
    fn put_in_place(self) -> Result<(), UpdateError> {
        let place = self.folder.with_file_name(&self.name);
        if !place.join("pi").is_file() {
            let _ = fs::remove_dir_all(&place);
            fs::rename(&self.folder, &place)?;
            if let Some(Ok(dir)) = place.parent().map(File::open) {
                let _ = dir.sync_all();
            }
        }
        Ok(())
    }
}

impl Drop for StagedPi {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// The folder and file of Pi an entry of the archive is, as
/// `("pi-1.11.0", "theme/dark.json")`. `None` for entries that aren't Pi's.
fn pi_entry(name: &str) -> Result<Option<(&str, &str)>, UpdateError> {
    let Some(rest) = name.strip_prefix(ARCHIVE_LIBRARY) else {
        return Ok(None);
    };
    let Some((folder, file)) = rest.split_once('/').filter(|(f, _)| f.starts_with("pi-")) else {
        return Ok(None);
    };
    let plain = |part: &str| {
        !part.is_empty() && part != "." && part != ".." && !part.contains(['\\', '\0'])
    };
    let version = &folder["pi-".len()..];
    if semver::Version::parse(version).is_err()
        || !is_plain_file_name(folder)
        || !file.trim_end_matches('/').split('/').all(plain) && !file.is_empty()
    {
        return Err(UpdateError::Archive("a path of Pi leads elsewhere".into()));
    }
    Ok(Some((folder, file)))
}

/// Unpacks the archive's Pi for the server at `exe`; `None` if it has none.
fn extract_pi(archive: &Path, exe: &Path) -> Result<Option<StagedPi>, UpdateError> {
    let library = pi_release::library(exe)
        .ok_or_else(|| UpdateError::Io("the server isn't in a folder of its own".into()))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?));
    let malformed = |e: std::io::Error| UpdateError::Archive(e.to_string());
    let mut staged: Option<StagedPi> = None;
    let (mut files, mut bytes) = (0, 0);
    for entry in tar.entries().map_err(malformed)? {
        let mut entry = entry.map_err(malformed)?;
        let path = entry.path().map_err(malformed)?.into_owned();
        let name = path.to_string_lossy();
        let name = name.strip_prefix("./").unwrap_or(&name);
        let Some((folder, file)) = pi_entry(name)? else {
            continue;
        };
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        if !kind.is_file() || file.is_empty() || file.ends_with('/') {
            return Err(UpdateError::Archive(format!(
                "{name} is not a regular file"
            )));
        }
        let into = match &staged {
            Some(pi) if pi.name != folder => {
                return Err(UpdateError::Archive("it holds two versions of Pi".into()));
            }
            Some(pi) => pi.folder.clone(),
            None => {
                let into = library.join(STAGED_PI);
                fs::create_dir_all(&library)?;
                let _ = fs::remove_dir_all(&into);
                fs::create_dir(&into)?;
                staged = Some(StagedPi {
                    folder: into.clone(),
                    name: folder.to_owned(),
                });
                into
            }
        };
        files += 1;
        if files > MAX_PI_FILES {
            return Err(UpdateError::TooLarge("Pi"));
        }
        let out = into.join(file);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        // Never over a file that is there: each name comes once.
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let mut target = options.open(&out).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => {
                UpdateError::Archive(format!("{name} appears twice"))
            }
            _ => e.into(),
        })?;
        let left = MAX_PI_BYTES - bytes;
        bytes += std::io::copy(&mut (&mut entry).take(left + 1), &mut target)?;
        if bytes > MAX_PI_BYTES {
            return Err(UpdateError::TooLarge("Pi"));
        }
        target.sync_all()?;
        if file == "pi" {
            set_executable(&out)?;
        }
    }
    if let Some(pi) = &staged
        && !pi.folder.join("pi").is_file()
    {
        return Err(UpdateError::Archive("Pi's program is missing".into()));
    }
    Ok(staged)
}

/// The sandbox helper's place next to the binary at `exe`.
pub fn helper_path(exe: &Path) -> PathBuf {
    exe.with_file_name(HELPER_NAME)
}

/// Installs from an archive whose checksum was already verified.
///
/// Returns why Pi was left out, if it couldn't be put in place.
pub fn install_archive(
    archive: &Path,
    version: &str,
    exe: &Path,
) -> Result<Option<String>, UpdateError> {
    let helper = helper_path(exe);
    let staged = sibling(exe, NEW_SUFFIX);
    let staged_helper = sibling(&helper, NEW_SUFFIX);
    let result = (|| {
        extract_entry(archive, ARCHIVE_BINARY, &staged)?;
        extract_entry(archive, ARCHIVE_HELPER, &staged_helper)?;
        check_new_binary(&staged, "version", version)?;
        check_new_binary(&staged_helper, "--version", version)?;
        let had_helper = helper.is_file();
        if had_helper {
            keep_previous(&helper)?;
        }
        keep_previous(exe)?;
        // Pi is the last that needs room: from here on files are only renamed.
        let pi = extract_pi(archive, exe).and_then(|pi| pi.map_or(Ok(()), StagedPi::put_in_place));
        let without_pi = match pi {
            // No room, say. The archive itself is as it should be.
            Err(UpdateError::Io(e)) => {
                tracing::warn!(error = %e, "updating without Pi");
                Some(e)
            }
            other => {
                other?;
                None
            }
        };
        swap(&staged_helper, &helper)?;
        if let Err(error) = swap(&staged, exe) {
            let previous = sibling(&helper, PREVIOUS_SUFFIX);
            let _ = if had_helper {
                fs::rename(&previous, &helper)
            } else {
                fs::remove_file(&helper)
            };
            return Err(error);
        }
        Ok(without_pi)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&staged);
        let _ = fs::remove_file(&staged_helper);
    }
    result
}

/// Writes the archive's `bin/aitvarasd` entry to `out` ([`extract_entry`]).
pub fn extract_binary(archive: &Path, out: &Path) -> Result<(), UpdateError> {
    extract_entry(archive, ARCHIVE_BINARY, out)
}

/// Writes the archive's entry `wanted` to `out`. Every other entry is
/// skipped unread; symlinks, hard links and devices are refused for that
/// name.
pub fn extract_entry(archive: &Path, wanted: &str, out: &Path) -> Result<(), UpdateError> {
    let file = File::open(archive)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let entries = tar
        .entries()
        .map_err(|e| UpdateError::Archive(e.to_string()))?;
    let mut found = false;
    for entry in entries {
        let mut entry = entry.map_err(|e| UpdateError::Archive(e.to_string()))?;
        let path = entry
            .path()
            .map_err(|e| UpdateError::Archive(e.to_string()))?
            .into_owned();
        // Compared as text: `./bin/aitvarasd` is fine, nothing else is.
        let name = path.to_string_lossy();
        let name = name.strip_prefix("./").unwrap_or(&name);
        if name != wanted {
            continue;
        }
        if found {
            return Err(UpdateError::Archive(format!("{wanted} appears twice")));
        }
        if !entry.header().entry_type().is_file() {
            return Err(UpdateError::Archive(format!(
                "{wanted} is not a regular file"
            )));
        }
        let size = entry
            .header()
            .size()
            .map_err(|e| UpdateError::Archive(e.to_string()))?;
        if size > MAX_BINARY_BYTES {
            return Err(UpdateError::TooLarge("the binary"));
        }
        let mut target = create_private(out)?;
        let copied = std::io::copy(&mut (&mut entry).take(MAX_BINARY_BYTES + 1), &mut target)?;
        if copied > MAX_BINARY_BYTES {
            return Err(UpdateError::TooLarge("the binary"));
        }
        target.sync_all()?;
        found = true;
    }
    if !found {
        return Err(UpdateError::Archive(format!("no {wanted} in it")));
    }
    set_executable(out)?;
    Ok(())
}

/// Runs `<new> <arg>` and expects exactly the signed version back, which
/// also catches a build for the wrong CPU.
fn check_new_binary(path: &Path, arg: &str, version: &str) -> Result<(), UpdateError> {
    let mut child = std::process::Command::new(path)
        .arg(arg)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| UpdateError::NewBinary(e.to_string()))?;
    let deadline = std::time::Instant::now() + VERSION_CHECK_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(UpdateError::NewBinary("it didn't answer in time".into()));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut out = String::new();
    if let Some(stdout) = child.stdout.take() {
        stdout.take(4096).read_to_string(&mut out)?;
    }
    if !status.success() || out.trim() != version {
        return Err(UpdateError::NewBinary(format!(
            "it reported {:?}, expected {version:?}",
            out.trim()
        )));
    }
    Ok(())
}

/// Copies a program to `.previous`, where a swap that fails gets it back.
fn keep_previous(program: &Path) -> Result<(), UpdateError> {
    let previous = sibling(program, PREVIOUS_SUFFIX);
    let _ = fs::remove_file(&previous);
    fs::copy(program, &previous)?;
    Ok(())
}

/// Renames the staged program over the installed one.
fn swap(staged: &Path, exe: &Path) -> Result<(), UpdateError> {
    fs::rename(staged, exe)?;
    if let Some(dir) = exe.parent()
        && let Ok(dir) = File::open(dir)
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Removes temporary files an interrupted update left next to `exe`, and
/// the Pi of any other version. Returns how many it removed.
pub fn clean_leftovers(exe: &Path) -> usize {
    let files = [
        sibling(exe, NEW_SUFFIX),
        sibling(exe, DOWNLOAD_SUFFIX),
        sibling(&helper_path(exe), NEW_SUFFIX),
    ];
    let own = pi_release::folder_name(pi_release::version());
    let old = pi_release::library(exe)
        .and_then(|library| fs::read_dir(library).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name == STAGED_PI || name.starts_with("pi-") && name != own.as_str()
        });
    files.iter().filter(|p| fs::remove_file(p).is_ok()).count()
        + old.filter(|e| fs::remove_dir_all(e.path()).is_ok()).count()
}

fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn create_private(path: &Path) -> Result<File, UpdateError> {
    let _ = fs::remove_file(path);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

fn set_executable(path: &Path) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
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
}
