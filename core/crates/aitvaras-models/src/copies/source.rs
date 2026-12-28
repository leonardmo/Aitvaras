//! Where each CLI's releases are and how they are known to be the maker's
//! (#637, D37). A CLI is one [`Source`]; everything around it (folders,
//! tests, "Go back") is the same for all.

use std::collections::HashMap;

use serde::Deserialize;

use super::signature::MAX_SIGNATURE;
use super::{ReleaseKey, UpdateError, Version};
use crate::installed::{DownloadError, Downloader, Sha256Hex};

/// A release's program for this device, as its verified release says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub url: String,
    pub size: u64,
    pub sha256: Sha256Hex,
}

/// One CLI's official releases.
#[async_trait::async_trait]
pub trait Source: Send + Sync {
    /// Why this device gets no own copy of the CLI.
    fn not_offered(&self) -> Option<String>;

    /// The newest version. It sends nothing but the request.
    async fn newest(&self, from: &Downloader) -> Result<Version, UpdateError>;

    /// `version`'s program for this device. `Ok` only when the maker's
    /// signature over it holds; `checking` is called before it is checked.
    async fn program(
        &self,
        from: &Downloader,
        version: &Version,
        checking: &(dyn Fn() + Send + Sync),
    ) -> Result<Program, UpdateError>;
}

/// No program is larger. Today's is about a third of this.
const MAX_PROGRAM: u64 = 1_000_000_000;
const MAX_VERSION: usize = 64;
/// Today's has 2 KB.
const MAX_MANIFEST: usize = 16 * 1024;

fn unreached(error: DownloadError) -> UpdateError {
    UpdateError::Source(error.to_string())
}

/// Codex: its downloads can't be checked here yet (agents.md).
#[derive(Clone, Copy, Debug)]
pub struct CodexReleases;

const CODEX_NOT_YET: &str = "Update Codex on this device yourself.";

#[async_trait::async_trait]
impl Source for CodexReleases {
    fn not_offered(&self) -> Option<String> {
        Some(CODEX_NOT_YET.to_owned())
    }

    async fn newest(&self, _: &Downloader) -> Result<Version, UpdateError> {
        Err(UpdateError::NotOffered(CODEX_NOT_YET.to_owned()))
    }

    async fn program(
        &self,
        _: &Downloader,
        _: &Version,
        _: &(dyn Fn() + Send + Sync),
    ) -> Result<Program, UpdateError> {
        Err(UpdateError::NotOffered(CODEX_NOT_YET.to_owned()))
    }
}

/// Anthropic's release folder for Claude Code.
const CLAUDE_RELEASES: &str = "https://downloads.claude.ai/claude-code-releases";
/// The program's name in a release.
const CLAUDE: &str = "claude";

/// Claude Code: a manifest per version, signed with Anthropic's release
/// key, names each platform's program with its size and SHA-256.
#[derive(Clone, Debug)]
pub struct ClaudeReleases {
    releases: String,
    key: ReleaseKey,
    platform: Option<&'static str>,
}

impl ClaudeReleases {
    /// `None` only if this build's release key isn't the documented one.
    pub fn official() -> Option<Self> {
        Some(Self::at(
            CLAUDE_RELEASES.to_owned(),
            ReleaseKey::anthropic()?,
        ))
    }

    pub fn at(releases: String, key: ReleaseKey) -> Self {
        Self {
            releases,
            key,
            platform: this_platform(),
        }
    }
}

/// The name Anthropic's manifest has for this build's platform.
pub fn this_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("linux", "x86_64") if cfg!(target_env = "musl") => Some("linux-x64-musl"),
        ("linux", "aarch64") if cfg!(target_env = "musl") => Some("linux-arm64-musl"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        _ => None,
    }
}

#[async_trait::async_trait]
impl Source for ClaudeReleases {
    fn not_offered(&self) -> Option<String> {
        self.platform
            .is_none()
            .then(|| "Claude Code has no download for this kind of device.".to_owned())
    }

    async fn newest(&self, from: &Downloader) -> Result<Version, UpdateError> {
        let text = from
            .small(&format!("{}/latest", self.releases), MAX_VERSION)
            .await
            .map_err(unreached)?;
        std::str::from_utf8(&text)
            .ok()
            .and_then(|text| Version::parse(text.trim()))
            .ok_or_else(|| UpdateError::Source("its newest version isn't a version".into()))
    }

    async fn program(
        &self,
        from: &Downloader,
        version: &Version,
        checking: &(dyn Fn() + Send + Sync),
    ) -> Result<Program, UpdateError> {
        let platform = self
            .platform
            .ok_or_else(|| UpdateError::NotOffered("No download for this device.".into()))?;
        let at = format!("{}/{version}/manifest.json", self.releases);
        let manifest = from.small(&at, MAX_MANIFEST).await.map_err(unreached)?;
        let signed = from
            .small(&format!("{at}.sig"), MAX_SIGNATURE)
            .await
            .map_err(unreached)?;
        checking();
        // Nothing of the manifest is read before its signature holds.
        self.key
            .verify(&manifest, &signed)
            .map_err(|_| UpdateError::NotGenuine("the manifest's signature".into()))?;
        Manifest::file(&manifest, version, platform, &self.releases)
    }
}

/// The part of Anthropic's release manifest that is used.
#[derive(Debug, Deserialize)]
struct Manifest {
    version: String,
    platforms: HashMap<String, ManifestFile>,
}

#[derive(Debug, Deserialize)]
struct ManifestFile {
    binary: String,
    checksum: String,
    size: u64,
}

impl Manifest {
    /// What a verified manifest says about this platform's program. It has
    /// to be about `version`: a signed manifest of an older release, served
    /// under the newer one's address, is refused.
    fn file(
        text: &[u8],
        version: &Version,
        platform: &str,
        releases: &str,
    ) -> Result<Program, UpdateError> {
        let wrong = |what: &str| UpdateError::NotGenuine(what.to_owned());
        let manifest: Manifest =
            serde_json::from_slice(text).map_err(|_| wrong("the manifest can't be read"))?;
        if manifest.version != version.as_str() {
            return Err(wrong("the manifest is for another version"));
        }
        let file = manifest
            .platforms
            .get(platform)
            .ok_or_else(|| wrong("the manifest has no program for this device"))?;
        if file.binary != CLAUDE || file.size == 0 || file.size > MAX_PROGRAM {
            return Err(wrong("the manifest names a program that can't be right"));
        }
        Ok(Program {
            url: format!("{releases}/{version}/{platform}/{CLAUDE}"),
            sha256: Sha256Hex::try_from(file.checksum.clone())
                .map_err(|_| wrong("the manifest's checksum isn't one"))?,
            size: file.size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real manifest, as far as it is used.
    #[test]
    fn a_real_manifest_names_this_devices_program() {
        let text = include_bytes!("fixtures/manifest.json");
        let version = Version::parse("2.1.358").unwrap();
        let file = Manifest::file(text, &version, "darwin-arm64", "https://releases.invalid")
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(file.size, 339_743_312);
        assert!(file.sha256.as_str().starts_with("82c0947e"));
        let other = Version::parse("2.1.359").unwrap();
        assert!(Manifest::file(text, &other, "darwin-arm64", "https://releases.invalid").is_err());
        assert!(Manifest::file(text, &version, "plan9-mips", "https://releases.invalid").is_err());
    }
}
