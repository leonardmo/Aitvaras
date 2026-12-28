//! Codex's releases: OpenAI's, on GitHub (#637, D37).
//!
//! The whole package is taken, not the program alone: Codex looks for its
//! helpers (its search tool, its Linux sandbox) next to itself. GitHub's
//! release list names the package's size and SHA-256. On Linux OpenAI's
//! signature has to name the same SHA-256. For Macs OpenAI publishes no
//! such signature; there its Developer ID on each of its programs is the
//! maker's proof ([`super::code`]).

use std::sync::Arc;

use serde::Deserialize;

use super::sigstore::{MAX_BUNDLE, OpenAiWorkflow, PackageSignature};
use super::source::{Form, MAX_PROGRAM, Program, Source, unreached};
use super::{UpdateError, Version};
use crate::installed::{Downloader, Sha256Hex};

const LIST: &str = "https://api.github.com/repos/openai/codex/releases";
const FILES: &str = "https://github.com/openai/codex/releases/download";
/// A release's tag is this and its version.
const TAG: &str = "rust-v";
/// Today's list entry of one release has 350 KB.
const MAX_LIST: usize = 4 * 1024 * 1024;

/// Codex's releases.
#[derive(Clone, Debug)]
pub struct CodexReleases {
    list: String,
    files: String,
    target: Option<&'static str>,
    signature: Arc<dyn PackageSignature>,
}

impl CodexReleases {
    pub fn official() -> Self {
        Self {
            list: LIST.to_owned(),
            files: FILES.to_owned(),
            target: this_target(),
            signature: Arc::new(OpenAiWorkflow),
        }
    }

    /// Tests: both addresses, the target and who signs.
    #[cfg(feature = "testing")]
    pub fn at(address: &str, target: &'static str, signature: Arc<dyn PackageSignature>) -> Self {
        Self {
            list: format!("{address}/list"),
            files: format!("{address}/files"),
            target: Some(target),
            signature,
        }
    }

    async fn release(&self, from: &Downloader, which: &str) -> Result<Release, UpdateError> {
        let text = from
            .small(&format!("{}/{which}", self.list), MAX_LIST)
            .await
            .map_err(unreached)?;
        serde_json::from_slice(&text)
            .map_err(|_| UpdateError::Source("its release list can't be read".into()))
    }
}

/// The name OpenAI's packages have for this device; `None`: it has none.
fn this_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-musl"),
        ("linux", "x86_64") => Some("x86_64-unknown-linux-musl"),
        _ => None,
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    /// `sha256:<hex>`. GitHub leaves it empty on old releases.
    digest: Option<String>,
}

impl Release {
    fn version(&self) -> Option<Version> {
        if self.draft || self.prerelease {
            return None;
        }
        Version::parse(self.tag_name.strip_prefix(TAG)?)
    }
}

#[async_trait::async_trait]
impl Source for CodexReleases {
    fn not_offered(&self) -> Option<String> {
        self.target
            .is_none()
            .then(|| "Codex has no download for this kind of device.".to_owned())
    }

    async fn newest(&self, from: &Downloader) -> Result<Version, UpdateError> {
        self.release(from, "latest")
            .await?
            .version()
            .ok_or_else(|| UpdateError::Source("its newest version isn't a version".into()))
    }

    async fn program(
        &self,
        from: &Downloader,
        version: &Version,
        checking: &(dyn Fn() + Send + Sync),
    ) -> Result<Program, UpdateError> {
        let target = self
            .target
            .ok_or_else(|| UpdateError::NotOffered("No download for this device.".into()))?;
        let release = self.release(from, &format!("tags/{TAG}{version}")).await?;
        if release.version().as_ref() != Some(version) {
            return Err(UpdateError::NotGenuine(
                "the release list names another version".into(),
            ));
        }
        let name = format!("codex-package-{target}.tar.gz");
        let mut named = release.assets.iter().filter(|asset| asset.name == name);
        let (Some(asset), None) = (named.next(), named.next()) else {
            return Err(UpdateError::Source(
                "the release has no package for this device".into(),
            ));
        };
        let listed = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .and_then(|hex| Sha256Hex::try_from(hex.to_owned()).ok())
            .filter(|_| (1..=MAX_PROGRAM).contains(&asset.size))
            .ok_or_else(|| {
                UpdateError::Source("the release list doesn't describe the package".into())
            })?;
        // The address is made here, never taken from the list.
        let url = format!("{}/{TAG}{version}/{name}", self.files);
        if target.contains("linux") {
            let bundle = from
                .small(&format!("{url}.sigstore"), MAX_BUNDLE)
                .await
                .map_err(unreached)?;
            checking();
            let signed = self
                .signature
                .signed(&bundle, version)
                .map_err(|_| UpdateError::NotGenuine("the package's signature".into()))?;
            if signed != listed {
                return Err(UpdateError::NotGenuine(
                    "the signature is another file's".into(),
                ));
            }
        }
        Ok(Program {
            url,
            size: asset.size,
            sha256: listed,
            form: Form::Package,
        })
    }
}
