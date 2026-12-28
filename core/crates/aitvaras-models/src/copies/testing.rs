//! Tests only: a release signing key of the test's own and releases signed
//! with it, in the form Anthropic publishes them.

use std::sync::Arc;

use pgp::composed::{
    ArmorOptions, DetachedSignature, KeyType, SecretKeyParamsBuilder, SignedSecretKey,
};
use pgp::crypto::hash::HashAlgorithm;
use pgp::types::Password;
use sha2::{Digest, Sha256};

use super::source::{ClaudeReleases, CodexReleases, Source};
use super::{ReleaseKey, Version};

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
    /// releases this key signs.
    pub fn sources(&self, address: &str) -> [Arc<dyn Source>; 2] {
        [
            Arc::new(ClaudeReleases::at(address.to_owned(), self.key())),
            Arc::new(CodexReleases),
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
        let checksum: String = Sha256::digest(program)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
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
    fn genuine(&self, _cli: super::Cli, _program: &std::path::Path) -> Result<(), String> {
        Ok(())
    }
}
