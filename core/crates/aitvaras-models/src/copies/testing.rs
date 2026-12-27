//! Tests only: a release signing key of the test's own and releases signed
//! with it, in the form Anthropic publishes them.

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA512, RsaPublicKeyComponents};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

use super::{ReleaseKey, Version};

/// Signs like the release key does.
#[derive(Debug)]
pub struct Signer {
    pair: KeyPair,
    key: ReleaseKey,
}

fn number(bytes: &[u8]) -> Vec<u8> {
    let bytes = &bytes[bytes.iter().take_while(|byte| **byte == 0).count()..];
    let bits = bytes.len() * 8
        - bytes
            .first()
            .map_or(0, |first| first.leading_zeros() as usize);
    let mut out = (bits as u16).to_be_bytes().to_vec();
    out.extend_from_slice(bytes);
    out
}

fn armored(kind: &str, packet: &[u8]) -> String {
    format!(
        "-----BEGIN PGP {kind}-----\n\n{}\n-----END PGP {kind}-----\n",
        STANDARD.encode(packet)
    )
}

fn packet(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80 | (tag << 2) | 1];
    out.extend_from_slice(&(body.len() as u16).to_be_bytes());
    out.extend_from_slice(body);
    out
}

impl Signer {
    #[allow(clippy::expect_used)]
    pub fn new() -> Self {
        let pair = KeyPair::generate(KeySize::Rsa2048).expect("a key");
        let parts: RsaPublicKeyComponents<Vec<u8>> = pair.public_key().into();
        let mut body = vec![4, 0, 0, 0, 1, 1];
        body.extend(number(&parts.n));
        body.extend(number(&parts.e));
        let key = ReleaseKey::parse(&armored("PUBLIC KEY BLOCK", &packet(6, &body)))
            .expect("a key that reads");
        Self { pair, key }
    }

    pub fn key(&self) -> ReleaseKey {
        self.key.clone()
    }

    /// A detached signature over `document`, armored.
    #[allow(clippy::expect_used)]
    pub fn sign(&self, document: &[u8]) -> Vec<u8> {
        let mut covered = vec![4, 0, 1, 10, 0, 23, 22, 33, 4];
        covered.extend_from_slice(&self.key.fingerprint());
        let mut message = document.to_vec();
        message.extend_from_slice(&covered);
        message.extend_from_slice(&[4, 0xFF]);
        message.extend_from_slice(&(covered.len() as u32).to_be_bytes());
        let mut value = vec![0; self.pair.public_modulus_len()];
        self.pair
            .sign(
                &RSA_PKCS1_SHA512,
                &SystemRandom::new(),
                &message,
                &mut value,
            )
            .expect("a signature");
        let mut body = covered;
        // No unhashed subpackets, then the hint nothing checks.
        body.extend_from_slice(&[0, 0, 0, 0]);
        body.extend(number(&value));
        armored("SIGNATURE", &packet(2, &body)).into_bytes()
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
