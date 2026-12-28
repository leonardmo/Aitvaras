//! The check of a release's detached OpenPGP signature (#637, D37), by
//! rPGP.
//!
//! The key is built in and compared with its documented fingerprint. On
//! top of the library's own checks, a signature has to be the only one in
//! its file, over a binary document, with SHA-256 or SHA-512.

use std::sync::Arc;

use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
use pgp::crypto::hash::HashAlgorithm;
use pgp::packet::SignatureType;
use pgp::types::KeyDetails;

/// Anthropic's key for Claude Code releases, as published at
/// `downloads.claude.ai/keys/claude-code.asc` and named in its setup
/// documentation.
const ANTHROPIC_KEY: &str = include_str!("anthropic-release-key.asc");
const ANTHROPIC_FINGERPRINT: [u8; 20] = [
    0x31, 0xDD, 0xDE, 0x24, 0xDD, 0xFA, 0xB6, 0x79, 0xF4, 0x2D, 0x7B, 0xD2, 0xBA, 0xA9, 0x29, 0xFF,
    0x1A, 0x7E, 0xCA, 0xCE,
];

/// The largest armored text that is looked at.
const MAX_ARMOR: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the signature is not the release key's")]
pub struct BadSignature;

/// A release signing key.
#[derive(Clone, Debug)]
pub struct ReleaseKey(Arc<SignedPublicKey>);

impl ReleaseKey {
    /// The built-in key for Claude Code. `None` only if the file in this
    /// build isn't the key with the documented fingerprint, which a test
    /// rules out.
    pub fn anthropic() -> Option<Self> {
        Self::parse(ANTHROPIC_KEY).filter(|key| key.fingerprint() == ANTHROPIC_FINGERPRINT)
    }

    /// The first public key in armored `text`.
    pub fn parse(text: &str) -> Option<Self> {
        let (key, _) = SignedPublicKey::from_armor_single(text.as_bytes()).ok()?;
        Some(Self(Arc::new(key)))
    }

    #[cfg(feature = "testing")]
    pub(crate) fn of(key: SignedPublicKey) -> Self {
        Self(Arc::new(key))
    }

    pub fn fingerprint(&self) -> Vec<u8> {
        self.0.fingerprint().as_bytes().to_vec()
    }

    /// Whether armored `signature` is this key's signature over `document`.
    pub fn verify(&self, document: &[u8], signature: &[u8]) -> Result<(), BadSignature> {
        if signature.len() > MAX_ARMOR {
            return Err(BadSignature);
        }
        let (mut all, _) =
            DetachedSignature::from_armor_many(signature).map_err(|_| BadSignature)?;
        // One signature, nothing after it.
        let (Some(Ok(signed)), None) = (all.next(), all.next()) else {
            return Err(BadSignature);
        };
        let binary = signed.signature.typ() == Some(SignatureType::Binary);
        let strong = matches!(
            signed.signature.hash_alg(),
            Some(HashAlgorithm::Sha256 | HashAlgorithm::Sha512)
        );
        if !binary || !strong {
            return Err(BadSignature);
        }
        signed
            .verify(self.0.as_ref(), document)
            .map_err(|_| BadSignature)
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    use super::*;
    use crate::copies::testing::Signer;

    const MANIFEST: &[u8] = include_bytes!("fixtures/manifest.json");
    const SIGNED: &[u8] = include_bytes!("fixtures/manifest.json.sig");

    fn key() -> ReleaseKey {
        ReleaseKey::anthropic().expect("the built-in key")
    }

    /// The bytes inside an armored block.
    fn dearmor(text: &[u8]) -> Vec<u8> {
        let text = std::str::from_utf8(text).unwrap();
        let inside = text.split_once("\n\n").unwrap().1;
        let encoded: String = inside
            .lines()
            .take_while(|line| !line.starts_with('=') && !line.starts_with('-'))
            .collect();
        STANDARD.decode(encoded).unwrap()
    }

    fn armored(raw: &[u8]) -> Vec<u8> {
        let raw = STANDARD.encode(raw);
        format!("-----BEGIN PGP SIGNATURE-----\n\n{raw}\n-----END PGP SIGNATURE-----\n").into()
    }

    #[test]
    fn the_built_in_key_is_the_documented_one() {
        assert_eq!(key().fingerprint(), ANTHROPIC_FINGERPRINT);
    }

    #[test]
    fn a_real_release_manifest_verifies() {
        assert_eq!(key().verify(MANIFEST, SIGNED), Ok(()));
    }

    #[test]
    fn a_changed_manifest_does_not() {
        let mut changed = MANIFEST.to_vec();
        let at = changed.iter().position(|&byte| byte == b'8').unwrap();
        changed[at] = b'9';
        assert_eq!(key().verify(&changed, SIGNED), Err(BadSignature));
        assert_eq!(key().verify(b"", SIGNED), Err(BadSignature));
        let mut longer = MANIFEST.to_vec();
        longer.push(b'\n');
        assert_eq!(key().verify(&longer, SIGNED), Err(BadSignature));
    }

    /// Flipping a bit in any byte the signature covers, or in the signature's
    /// number itself, fails the check.
    #[test]
    fn a_changed_signature_does_not() {
        let raw = dearmor(SIGNED);
        assert_eq!(key().verify(MANIFEST, &armored(&raw)), Ok(()));
        let held: Vec<usize> = (0..raw.len())
            .filter(|at| {
                let mut changed = raw.clone();
                changed[*at] ^= 0x01;
                key().verify(MANIFEST, &armored(&changed)).is_ok()
            })
            .collect();
        // Not covered, by OpenPGP's design: the unhashed subpackets (the
        // key's short id) and the low bits of the number's length in bits.
        assert!(
            held.iter().all(|at| (40..54).contains(at)),
            "still valid with a changed byte: {held:?}"
        );
    }

    #[test]
    fn what_is_not_a_signature_does_not() {
        for text in [
            &b""[..],
            b"-----BEGIN PGP SIGNATURE-----\n\n-----END PGP SIGNATURE-----\n",
            b"-----BEGIN PGP SIGNATURE-----\n\nAAAA\n-----END PGP SIGNATURE-----\n",
            b"not armored",
            ANTHROPIC_KEY.as_bytes(),
            &[0xFF; 100_000],
        ] {
            assert_eq!(key().verify(MANIFEST, text), Err(BadSignature));
        }
        // Two signatures in one block: only one was asked for.
        let raw = dearmor(SIGNED);
        let twice = armored(&[raw.clone(), raw].concat());
        assert_eq!(key().verify(MANIFEST, &twice), Err(BadSignature));
    }

    /// A good signature by any other key is nobody's.
    #[test]
    fn another_keys_signature_does_not() {
        let other = Signer::new();
        let signed = other.sign(MANIFEST);
        assert_eq!(other.key().verify(MANIFEST, &signed), Ok(()));
        assert_eq!(key().verify(MANIFEST, &signed), Err(BadSignature));
        assert_eq!(other.key().verify(MANIFEST, SIGNED), Err(BadSignature));
    }

    /// The right key's signature of another kind isn't a release's.
    #[test]
    fn a_text_signature_or_another_hash_does_not() {
        let signer = Signer::new();
        for (text, hash) in [
            (true, HashAlgorithm::Sha512),
            (false, HashAlgorithm::Sha384),
        ] {
            let signed = signer.sign_as(MANIFEST, text, hash);
            assert_eq!(signer.key().verify(MANIFEST, &signed), Err(BadSignature));
        }
    }
}
