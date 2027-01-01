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
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aitvaras_agents::pi_release;
pub use aitvaras_updates::{
    Asset, Feed, Manifest, RELEASES, Release, SIGNING_CONTEXT, UpdateError, UpdateKey,
    current_target,
};
use aitvaras_updates::{
    Product, asset_for, create_private, download_to, fetch_small, is_plain_file_name,
    verify_manifest,
};

pub const MANIFEST_NAME: &str = "aitvarasd-update.json";
pub const SIGNATURE_NAME: &str = "aitvarasd-update.json.sig";
const PRODUCT: Product = Product {
    name: "aitvarasd",
    manifest: MANIFEST_NAME,
};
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

/// The key built into this binary: the release workflow sets
/// `AITVARASD_UPDATE_PUBLIC_KEY` at build time (#148). Local and CI
/// builds have none and refuse to self-update.
pub fn built_in_key() -> Option<UpdateKey> {
    option_env!("AITVARASD_UPDATE_PUBLIC_KEY").and_then(UpdateKey::from_base64)
}

/// Checks a manifest and its signature against the running version.
/// `Ok(None)`: verified, but nothing newer.
pub fn verify_offer(
    key: &UpdateKey,
    manifest: &[u8],
    signature: &[u8],
    running: &str,
    target: &str,
) -> Result<Option<Release>, UpdateError> {
    aitvaras_updates::verify_offer(key, manifest, signature, PRODUCT.name, running, target)
}

/// Fetches and verifies the newest release's manifest.
pub async fn check(
    client: &reqwest::Client,
    feed: &Feed,
    key: &UpdateKey,
    running: &str,
) -> Result<Option<Release>, UpdateError> {
    aitvaras_updates::check(client, feed, key, PRODUCT, running).await
}

pub fn http_client(feed: &Feed) -> Result<reqwest::Client, UpdateError> {
    let builder = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .user_agent(format!("aitvarasd/{}", crate::VERSION));
    aitvaras_updates::http_client(builder, feed)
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
        download_to(
            client,
            &url,
            &download,
            &release.asset.sha256,
            MAX_ARCHIVE_BYTES,
        )
        .await?;
        install_archive(&download, &release.version, exe)
    }
    .await;
    let _ = fs::remove_file(&download);
    result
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
    let manifest = verify_manifest(key, &manifest, &signature, PRODUCT.name)?;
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
        download_to(
            client,
            &url,
            &download,
            &release.asset.sha256,
            MAX_ARCHIVE_BYTES,
        )
        .await?;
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

fn set_executable(path: &Path) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
