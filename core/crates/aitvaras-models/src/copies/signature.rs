//! The check of a release's detached OpenPGP signature (#637, D37).
//!
//! Only what Anthropic's release signing uses is accepted: a version 4 RSA
//! key, and a version 4 signature over a binary document with SHA-256 or
//! SHA-512, made by the key whose fingerprint is built in. Everything else
//! is a failed check. The RSA verification itself is aws-lc's; this file
//! only takes the packets apart and builds the bytes that were signed
//! (RFC 4880, 5.2.4).

use aws_lc_rs::{digest, signature};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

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

const PUBLIC_KEY: u8 = 6;
const SIGNATURE: u8 = 2;
const RSA: u8 = 1;
const SHA256: u8 = 8;
const SHA512: u8 = 10;
const BINARY_DOCUMENT: u8 = 0;
const ISSUER_FINGERPRINT: u8 = 33;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the signature is not the release key's")]
pub struct BadSignature;

/// A release signing key.
#[derive(Clone, Debug)]
pub struct ReleaseKey {
    modulus: Vec<u8>,
    exponent: Vec<u8>,
    fingerprint: [u8; 20],
}

impl ReleaseKey {
    /// The built-in key for Claude Code. `None` only if the file in this
    /// build isn't the key with the documented fingerprint, which a test
    /// rules out.
    pub fn anthropic() -> Option<Self> {
        Self::parse(ANTHROPIC_KEY).filter(|key| key.fingerprint == ANTHROPIC_FINGERPRINT)
    }

    /// The first public key in armored `text`.
    pub fn parse(text: &str) -> Option<Self> {
        let raw = dearmor(text.as_bytes())?;
        let (tag, body, _) = packet(&raw)?;
        if tag != PUBLIC_KEY {
            return None;
        }
        // Version, creation time, algorithm, then the two numbers.
        let (&version, rest) = body.split_first()?;
        let (_, rest) = rest.split_at_checked(4)?;
        let (&algorithm, rest) = rest.split_first()?;
        if version != 4 || algorithm != RSA {
            return None;
        }
        let (modulus, rest) = number(rest)?;
        let (exponent, _) = number(rest)?;
        let length = u16::try_from(body.len()).ok()?;
        let mut hashed = digest::Context::new(&digest::SHA1_FOR_LEGACY_USE_ONLY);
        hashed.update(&[0x99]);
        hashed.update(&length.to_be_bytes());
        hashed.update(body);
        Some(Self {
            modulus: modulus.to_vec(),
            exponent: exponent.to_vec(),
            fingerprint: hashed.finish().as_ref().try_into().ok()?,
        })
    }

    pub fn fingerprint(&self) -> [u8; 20] {
        self.fingerprint
    }

    /// Whether armored `signature` is this key's signature over `document`.
    pub fn verify(&self, document: &[u8], signature: &[u8]) -> Result<(), BadSignature> {
        self.verified(document, signature).ok_or(BadSignature)
    }

    fn verified(&self, document: &[u8], signature: &[u8]) -> Option<()> {
        let raw = dearmor(signature)?;
        let (tag, body, rest) = packet(&raw)?;
        // One signature, nothing after it.
        if tag != SIGNATURE || !rest.is_empty() {
            return None;
        }
        let [version, class, key, hash, ..] = *body else {
            return None;
        };
        if version != 4 || class != BINARY_DOCUMENT || key != RSA {
            return None;
        }
        let algorithm = match hash {
            SHA256 => &signature::RSA_PKCS1_2048_8192_SHA256,
            SHA512 => &signature::RSA_PKCS1_2048_8192_SHA512,
            _ => return None,
        };
        let hashed_length = usize::from(u16::from_be_bytes([*body.get(4)?, *body.get(5)?]));
        // What the signature covers of itself: the header and the hashed
        // subpackets.
        let covered = body.get(..6 + hashed_length)?;
        if issuer(covered.get(6..)?)? != self.fingerprint {
            return None;
        }
        let rest = body.get(6 + hashed_length..)?;
        let unhashed = usize::from(u16::from_be_bytes([*rest.first()?, *rest.get(1)?]));
        // The first two bytes of the hash, then the signature's number.
        let rest = rest.get(2 + unhashed + 2..)?;
        let (value, rest) = number(rest)?;
        if !rest.is_empty() || value.len() > self.modulus.len() {
            return None;
        }
        // As long as the modulus, which is what PKCS#1 verification takes.
        let mut padded = vec![0; self.modulus.len() - value.len()];
        padded.extend_from_slice(value);

        let mut message = Vec::with_capacity(document.len() + covered.len() + 6);
        message.extend_from_slice(document);
        message.extend_from_slice(covered);
        message.extend_from_slice(&[4, 0xFF]);
        message.extend_from_slice(&u32::try_from(covered.len()).ok()?.to_be_bytes());
        signature::RsaPublicKeyComponents {
            n: self.modulus.as_slice(),
            e: self.exponent.as_slice(),
        }
        .verify(algorithm, &message, &padded)
        .ok()
    }
}

/// The key the signature says it is from, which is in the part it covers.
fn issuer(mut subpackets: &[u8]) -> Option<[u8; 20]> {
    while let Some((&first, rest)) = subpackets.split_first() {
        let (length, rest) = match first {
            0..192 => (usize::from(first), rest),
            192..255 => {
                let (&second, rest) = rest.split_first()?;
                (
                    ((usize::from(first) - 192) << 8) + usize::from(second) + 192,
                    rest,
                )
            }
            255 => {
                let (length, rest) = rest.split_at_checked(4)?;
                (
                    usize::try_from(u32::from_be_bytes(length.try_into().ok()?)).ok()?,
                    rest,
                )
            }
        };
        let (body, rest) = rest.split_at_checked(length)?;
        let (&kind, body) = body.split_first()?;
        // The top bit only says "critical".
        if kind & 0x7F == ISSUER_FINGERPRINT {
            let (&version, fingerprint) = body.split_first()?;
            return (version == 4)
                .then(|| fingerprint.try_into().ok())
                .flatten();
        }
        subpackets = rest;
    }
    None
}

/// A packet's tag and body, and what follows it.
fn packet(raw: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&first, rest) = raw.split_first()?;
    if first & 0x80 == 0 {
        return None;
    }
    let (tag, length, rest) = if first & 0x40 == 0 {
        // The old format: the low two bits say how long the length is.
        let size = match first & 3 {
            0 => 1,
            1 => 2,
            2 => 4,
            _ => return None,
        };
        let (length, rest) = rest.split_at_checked(size)?;
        let length = length
            .iter()
            .fold(0usize, |sum, &byte| (sum << 8) | usize::from(byte));
        ((first >> 2) & 0x0F, length, rest)
    } else {
        let (&one, rest) = rest.split_first()?;
        let (length, rest) = match one {
            0..192 => (usize::from(one), rest),
            192..224 => {
                let (&two, rest) = rest.split_first()?;
                (
                    ((usize::from(one) - 192) << 8) + usize::from(two) + 192,
                    rest,
                )
            }
            255 => {
                let (length, rest) = rest.split_at_checked(4)?;
                (
                    usize::try_from(u32::from_be_bytes(length.try_into().ok()?)).ok()?,
                    rest,
                )
            }
            // A body in pieces: nothing this short needs it.
            _ => return None,
        };
        (first & 0x3F, length, rest)
    };
    let (body, rest) = rest.split_at_checked(length)?;
    Some((tag, body, rest))
}

/// A number as OpenPGP writes it: its length in bits, then its bytes.
fn number(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    let (bits, rest) = raw.split_at_checked(2)?;
    let bits = usize::from(u16::from_be_bytes([bits[0], bits[1]]));
    rest.split_at_checked(bits.div_ceil(8))
}

/// The bytes inside an armored block.
fn dearmor(text: &[u8]) -> Option<Vec<u8>> {
    if text.len() > MAX_ARMOR {
        return None;
    }
    let text = std::str::from_utf8(text).ok()?;
    let mut lines = text.lines().map(str::trim_end);
    lines.find(|line| line.starts_with("-----BEGIN PGP "))?;
    // Headers end at the empty line.
    lines.find(|line| line.is_empty())?;
    let mut encoded = String::new();
    for line in lines {
        // The checksum line, or the end.
        if line.starts_with('=') || line.starts_with("-----END PGP ") {
            return STANDARD.decode(encoded).ok();
        }
        encoded.push_str(line);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &[u8] = include_bytes!("fixtures/manifest.json");
    const SIGNED: &[u8] = include_bytes!("fixtures/manifest.json.sig");

    fn key() -> ReleaseKey {
        ReleaseKey::anthropic().expect("the built-in key")
    }

    #[test]
    fn the_built_in_key_is_the_documented_one() {
        assert_eq!(key().fingerprint(), ANTHROPIC_FINGERPRINT);
        assert_eq!(key().modulus.len(), 512, "RSA 4096");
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
        let raw = dearmor(SIGNED).unwrap();
        for at in 0..raw.len() {
            let mut changed = raw.clone();
            changed[at] ^= 0x01;
            let armored = format!(
                "-----BEGIN PGP SIGNATURE-----\n\n{}\n-----END PGP SIGNATURE-----\n",
                STANDARD.encode(&changed)
            );
            // Not covered, by OpenPGP's design: the unhashed subpackets
            // (the key's short id, which nothing here reads), the two
            // bytes that repeat the start of the hash, and the low bits
            // of the number's length in bits.
            let uncovered = (40..52).contains(&at) || at == 53;
            assert_eq!(
                key().verify(MANIFEST, armored.as_bytes()).is_ok(),
                uncovered,
                "byte {at}"
            );
        }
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
        let raw = dearmor(SIGNED).unwrap();
        let twice = format!(
            "-----BEGIN PGP SIGNATURE-----\n\n{}\n-----END PGP SIGNATURE-----\n",
            STANDARD.encode([raw.clone(), raw].concat())
        );
        assert_eq!(key().verify(MANIFEST, twice.as_bytes()), Err(BadSignature));
    }

    /// A good signature by any other key is nobody's.
    #[test]
    fn another_keys_signature_does_not() {
        let mut other = key();
        other.fingerprint[0] ^= 1;
        assert_eq!(other.verify(MANIFEST, SIGNED), Err(BadSignature));
        let mut other = key();
        let last = other.modulus.len() - 2;
        other.modulus[last] ^= 2;
        assert_eq!(other.verify(MANIFEST, SIGNED), Err(BadSignature));
    }
}
