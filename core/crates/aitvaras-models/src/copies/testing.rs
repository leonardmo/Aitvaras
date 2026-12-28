//! Tests only: a release signing key of the test's own and releases signed
//! with it, in the form Anthropic publishes them.

use std::sync::Arc;

use pgp::composed::{
    ArmorOptions, DetachedSignature, KeyType, SecretKeyParamsBuilder, SignedSecretKey,
};
use pgp::crypto::hash::HashAlgorithm;
use pgp::types::Password;
use sha2::{Digest, Sha256};

use crate::installed::Sha256Hex;

use super::signature::BadSignature;
use super::sigstore::PackageSignature;
use super::source::{ClaudeReleases, Source};
use super::{CodexReleases, ReleaseKey, Version};

/// A target whose packages are signed, and one whose aren't.
pub const LINUX: &str = "x86_64-unknown-linux-musl";
pub const MAC: &str = "aarch64-apple-darwin";

/// Stands in for OpenAI's workflow, whose signatures no test can make: a
/// "signature" is the signer's name, the version and the hash. The real
/// check has its own tests, on real signatures.
#[derive(Clone, Copy, Debug)]
pub struct FakeWorkflow;

impl PackageSignature for FakeWorkflow {
    fn signed(&self, bundle: &[u8], version: &Version) -> Result<Sha256Hex, BadSignature> {
        let text = std::str::from_utf8(bundle).map_err(|_| BadSignature)?;
        let hash = text.strip_prefix(&format!("openai {version} "));
        hash.and_then(|hash| Sha256Hex::try_from(hash.to_owned()).ok())
            .ok_or(BadSignature)
    }
}

fn sha256(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Codex's package with these files, each runnable.
#[allow(clippy::expect_used)]
pub fn codex_package(files: &[(&str, &[u8])]) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    for (name, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        tar.append_data(&mut header, name, *bytes).expect("a file");
    }
    tar.into_inner()
        .and_then(flate2::write::GzEncoder::finish)
        .expect("an archive")
}

/// A Codex release as the files a server has, the newest one's list entry
/// included.
pub fn codex_release(version: &Version, target: &str, package: &[u8]) -> Vec<(String, Vec<u8>)> {
    let hash = sha256(package);
    let name = format!("codex-package-{target}.tar.gz");
    let list = serde_json::json!({
        "tag_name": format!("rust-v{version}"), "draft": false, "prerelease": false,
        "assets": [
            { "name": "codex-other.tar.gz", "size": 1, "digest": null },
            { "name": name, "size": package.len(), "digest": format!("sha256:{hash}") },
        ],
    })
    .to_string()
    .into_bytes();
    let file = format!("/files/rust-v{version}/{name}");
    let signature = format!("openai {version} {hash}");
    vec![
        ("/list/latest".to_owned(), list.clone()),
        (format!("/list/tags/rust-v{version}"), list),
        (format!("{file}.sigstore"), signature.into_bytes()),
        (file, package.to_vec()),
    ]
}

/// Signs like the release key does.
#[derive(Debug)]
pub struct Signer(SignedSecretKey);

impl Signer {
    #[allow(clippy::expect_used)]
    pub fn new() -> Self {
        let key = SecretKeyParamsBuilder::default()
            .key_type(KeyType::Ed25519Legacy)
            .can_certify(true)
            .can_sign(true)
            .primary_user_id("Releases <releases@example.org>".into())
            .build()
            .expect("a key's settings");
        Self(key.generate(&mut rand::rng()).expect("a key"))
    }

    pub fn key(&self) -> ReleaseKey {
        ReleaseKey::of(self.0.to_public_key())
    }

    /// Where each CLI's copies come from: Claude Code's from `address`, in
    /// releases this key signs, and Codex's Linux packages from there too.
    pub fn sources(&self, address: &str) -> [Arc<dyn Source>; 2] {
        [
            Arc::new(ClaudeReleases::at(address.to_owned(), self.key())),
            Arc::new(CodexReleases::at(address, LINUX, Arc::new(FakeWorkflow))),
        ]
    }

    /// A detached signature over `document`, armored.
    pub fn sign(&self, document: &[u8]) -> Vec<u8> {
        self.sign_as(document, false, HashAlgorithm::Sha512)
    }

    #[allow(clippy::expect_used)]
    pub(crate) fn sign_as(&self, document: &[u8], text: bool, hash: HashAlgorithm) -> Vec<u8> {
        let (mut rng, key, none) = (rand::rng(), &self.0.primary_key, Password::empty());
        let signed = if text {
            DetachedSignature::sign_text_data(&mut rng, key, &none, hash, document)
        } else {
            DetachedSignature::sign_binary_data(&mut rng, key, &none, hash, document)
        };
        signed
            .and_then(|signed| signed.to_armored_bytes(ArmorOptions::default()))
            .expect("a signature")
    }

    /// The manifest of `version` whose program for `platform` is `program`.
    pub fn manifest(version: &Version, platform: &str, program: &[u8]) -> Vec<u8> {
        let checksum = sha256(program);
        serde_json::json!({
            "version": version.as_str(),
            "platforms": { platform: {
                "binary": "claude", "checksum": checksum, "size": program.len(),
            }},
        })
        .to_string()
        .into_bytes()
    }

    /// A whole release as the files a server has: each path under the
    /// releases' address, and what is there. `latest` is left to the test.
    pub fn release(
        &self,
        version: &Version,
        platform: &str,
        program: &[u8],
    ) -> Vec<(String, Vec<u8>)> {
        let manifest = Self::manifest(version, platform, program);
        vec![
            (
                format!("/{version}/manifest.json.sig"),
                self.sign(&manifest),
            ),
            (format!("/{version}/manifest.json"), manifest),
            (format!("/{version}/{platform}/claude"), program.to_vec()),
        ]
    }
}

impl Default for Signer {
    fn default() -> Self {
        Self::new()
    }
}

/// A test every copy passes, and a code check that finds every program
/// genuine: for tests of what is around an update.
#[derive(Debug, Default)]
pub struct Passes;

#[async_trait::async_trait]
impl super::Trial for Passes {
    async fn starts(
        &self,
        _cli: super::Cli,
        _program: &std::path::Path,
        _version: &Version,
    ) -> Result<(), super::TrialFailed> {
        Ok(())
    }

    async fn all(
        &self,
        _cli: super::Cli,
        _program: &std::path::Path,
        _version: &Version,
        _step: &(dyn Fn(super::Step) + Send + Sync),
    ) -> Result<(), super::TrialFailed> {
        Ok(())
    }
}

impl super::code::CodeCheck for Passes {
    fn genuine(
        &self,
        _cli: super::Cli,
        _program: &std::path::Path,
        _identifier: Option<&str>,
    ) -> Result<(), String> {
        Ok(())
    }
}
