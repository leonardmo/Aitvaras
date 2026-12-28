//! The check of a Codex release's Sigstore signature (#637, D37), by
//! `sigstore-verify`.
//!
//! OpenAI signs its Linux packages in its release workflow, without a key
//! of its own: Sigstore certifies which workflow of which repository, for
//! which tag, made the signature, and logs it in public. What counts here
//! is pinned to exactly that workflow and the version's own tag; the
//! certificate, its log entry and the signature are the library's to check.
//!
//! The files are in cosign's older format, which the library doesn't read.
//! [`converted`] only moves its fields to where the current format has
//! them: a field that is wrong or in another's place fails the check.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use sigstore_verify::trust_root::{SIGSTORE_PRODUCTION_TRUSTED_ROOT, TrustedRoot};
use sigstore_verify::types::{Artifact, Bundle, Sha256Hash};
use sigstore_verify::{IdentityMatcher, VerificationPolicy, Verifier};

use super::Version;
use super::signature::BadSignature;
use crate::installed::Sha256Hex;

/// The largest signature file that is looked at. A real one has 8.5 KB.
pub(super) const MAX_BUNDLE: usize = 32 * 1024;

const WORKFLOW: &str = "https://github.com/openai/codex/.github/workflows/rust-release.yml";
/// Who vouched for the workflow: GitHub Actions.
const ISSUER: &str = "https://token.actions.githubusercontent.com";

/// Reads who signed a package.
pub trait PackageSignature: std::fmt::Debug + Send + Sync {
    /// The SHA-256 of the file that `bundle` signs as `version`'s release.
    fn signed(&self, bundle: &[u8], version: &Version) -> Result<Sha256Hex, BadSignature>;
}

/// OpenAI's release workflow, certified by Sigstore.
#[derive(Clone, Copy, Debug)]
pub struct OpenAiWorkflow;

impl PackageSignature for OpenAiWorkflow {
    fn signed(&self, bundle: &[u8], version: &Version) -> Result<Sha256Hex, BadSignature> {
        let identity = format!("{WORKFLOW}@refs/tags/rust-v{version}");
        signed_by(bundle, &identity, ISSUER)
    }
}

fn signed_by(bundle: &[u8], identity: &str, issuer: &str) -> Result<Sha256Hex, BadSignature> {
    if bundle.len() > MAX_BUNDLE {
        return Err(BadSignature);
    }
    let (bundle, hash) = converted(bundle).ok_or(BadSignature)?;
    let root =
        TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT).map_err(|_| BadSignature)?;
    let verifier = Verifier::new(&root).map_err(|_| BadSignature)?;
    let policy = VerificationPolicy::new(IdentityMatcher::Uri(identity.to_owned()), issuer);
    let artifact = Sha256Hash::from_hex(hash.as_str()).map_err(|_| BadSignature)?;
    let checked = verifier
        .verify(Artifact::from_digest(artifact), &bundle, &policy)
        .map_err(|_| BadSignature)?;
    // Nothing the library could have left out.
    let all = checked.certificate_verified()
        && checked.sct_verified()
        && checked.tlog_verified()
        && checked.identity_policy_checked();
    all.then_some(hash).ok_or(BadSignature)
}

/// Cosign's older bundle, all of it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OldBundle {
    base64_signature: String,
    /// The certificate as PEM, in base64.
    cert: String,
    rekor_bundle: OldLog,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct OldLog {
    signed_entry_timestamp: String,
    payload: OldEntry,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OldEntry {
    /// The log's entry, in base64: which hash was signed, by which
    /// certificate, with which signature.
    body: String,
    #[serde(rename = "integratedTime")]
    integrated_time: i64,
    #[serde(rename = "logIndex")]
    log_index: i64,
    /// In hex.
    #[serde(rename = "logID")]
    log_id: String,
}

/// The part of the log's entry that names the signed file.
#[derive(Deserialize)]
struct Entry {
    spec: Spec,
}

#[derive(Deserialize)]
struct Spec {
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    hash: Hash,
}

#[derive(Deserialize)]
struct Hash {
    algorithm: String,
    value: String,
}

/// `old` in the current format, and the hash it claims was signed. Nothing
/// is checked yet.
fn converted(old: &[u8]) -> Option<(Bundle, Sha256Hex)> {
    let old: OldBundle = serde_json::from_slice(old).ok()?;
    let entry = old.rekor_bundle.payload;
    let named: Entry = serde_json::from_slice(&STANDARD.decode(&entry.body).ok()?).ok()?;
    let hash = named.spec.data.hash;
    if hash.algorithm != "sha256" {
        return None;
    }
    let hash = Sha256Hex::try_from(hash.value).ok()?;

    let pem = String::from_utf8(STANDARD.decode(&old.cert).ok()?).ok()?;
    let certificate: String = pem
        .trim()
        .strip_prefix("-----BEGIN CERTIFICATE-----")?
        .strip_suffix("-----END CERTIFICATE-----")?
        .split_whitespace()
        .collect();

    let bundle = serde_json::json!({
        "mediaType": "application/vnd.dev.sigstore.bundle+json;version=0.1",
        "verificationMaterial": {
            "x509CertificateChain": { "certificates": [{ "rawBytes": certificate }] },
            "tlogEntries": [{
                "logIndex": entry.log_index.to_string(),
                "logId": { "keyId": STANDARD.encode(bytes(&entry.log_id)?) },
                "kindVersion": { "kind": "hashedrekord", "version": "0.0.1" },
                "integratedTime": entry.integrated_time.to_string(),
                "inclusionPromise": {
                    "signedEntryTimestamp": old.rekor_bundle.signed_entry_timestamp,
                },
                "canonicalizedBody": entry.body,
            }],
        },
        "messageSignature": {
            "messageDigest": {
                "algorithm": "SHA2_256",
                "digest": STANDARD.encode(bytes(hash.as_str())?),
            },
            "signature": old.base64_signature,
        },
    });
    Some((Bundle::from_json(&bundle.to_string()).ok()?, hash))
}

/// The bytes `hex` stands for.
fn bytes(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// The signature files of Codex 0.180.0's arm64 Linux package, and of
    /// the program alone, as published.
    const PACKAGE: &[u8] = include_bytes!("fixtures/codex-package.sigstore");
    const PROGRAM: &[u8] = include_bytes!("fixtures/codex-program.sigstore");
    /// What GitHub's release list says the package's SHA-256 is.
    const HASH: &str = "bb96fb69894e0047233cb116a231cb14048c48245dd3a78cc4133925e5c580d8";

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn signed(bundle: &Value) -> Result<Sha256Hex, BadSignature> {
        OpenAiWorkflow.signed(bundle.to_string().as_bytes(), &version("0.180.0"))
    }

    fn package() -> Value {
        serde_json::from_slice(PACKAGE).unwrap()
    }

    fn program() -> Value {
        serde_json::from_slice(PROGRAM).unwrap()
    }

    #[test]
    fn a_real_package_is_openais_and_names_its_hash() {
        let hash = OpenAiWorkflow.signed(PACKAGE, &version("0.180.0"));
        assert_eq!(hash.unwrap().as_str(), HASH);
        assert!(signed(&program()).is_ok());
    }

    /// A good signature by anyone else: another version's release, another
    /// repository, another workflow, a branch, another issuer.
    #[test]
    fn another_identity_does_not_pass() {
        for other in ["0.181.0", "0.18.0", "0.180", "0.180.0.0"] {
            let checked = OpenAiWorkflow.signed(PACKAGE, &version(other));
            assert_eq!(checked, Err(BadSignature), "{other}");
        }
        let right = format!("{WORKFLOW}@refs/tags/rust-v0.180.0");
        assert!(signed_by(PACKAGE, &right, ISSUER).is_ok());
        for wrong in [
            right.replace("openai/codex/", "someone/codex/"),
            right.replace("openai/codex/", "openai/other/"),
            right.replace("rust-release.yml", "ci.yml"),
            right.replace("refs/tags/rust-v0.180.0", "refs/heads/main"),
            right.replace("https://github.com", "https://github.example"),
            format!("{right}1"),
            String::new(),
        ] {
            assert_eq!(
                signed_by(PACKAGE, &wrong, ISSUER),
                Err(BadSignature),
                "{wrong}"
            );
        }
        for wrong in ["https://accounts.example.org", "", "https://github.com"] {
            assert_eq!(
                signed_by(PACKAGE, &right, wrong),
                Err(BadSignature),
                "{wrong}"
            );
        }
    }

    /// Every field in turn: from another genuine signature of the same
    /// release, changed, in another field's place, or not there.
    #[test]
    fn a_forged_or_rearranged_field_does_not_pass() {
        const FIELDS: [&str; 7] = [
            "/base64Signature",
            "/cert",
            "/rekorBundle/SignedEntryTimestamp",
            "/rekorBundle/Payload/body",
            "/rekorBundle/Payload/integratedTime",
            "/rekorBundle/Payload/logIndex",
            "/rekorBundle/Payload/logID",
        ];
        let (real, other) = (package(), program());
        for field in FIELDS {
            let was = real.pointer(field).unwrap().clone();
            let mut wrong = vec![json!(""), json!(null), json!(0), json!("AAAA")];
            // The log is the same one for both files.
            if field != "/rekorBundle/Payload/logID" {
                wrong.push(other.pointer(field).unwrap().clone());
            }
            match &was {
                Value::String(text) => {
                    let middle = text.len() / 2;
                    let swapped = if &text[middle..=middle] == "A" {
                        "B"
                    } else {
                        "A"
                    };
                    let mut changed = text.clone();
                    changed.replace_range(middle..=middle, swapped);
                    wrong.push(json!(changed));
                    wrong.push(json!(text[..text.len() - 4]));
                }
                number => {
                    let number = number.as_i64().unwrap();
                    wrong.extend([json!(number + 1), json!(-number), json!(number.to_string())]);
                }
            }
            for another in FIELDS.iter().filter(|another| **another != field) {
                wrong.push(real.pointer(another).unwrap().clone());
            }
            for value in wrong.into_iter().filter(|value| *value != was) {
                let mut bundle = real.clone();
                *bundle.pointer_mut(field).unwrap() = value.clone();
                assert_eq!(signed(&bundle), Err(BadSignature), "{field}: {value}");
            }
        }
    }

    /// The log's entry names another hash than the one that was signed.
    #[test]
    fn a_forged_hash_does_not_pass() {
        let mut bundle = package();
        let body = bundle.pointer_mut("/rekorBundle/Payload/body").unwrap();
        let entry = STANDARD.decode(body.as_str().unwrap()).unwrap();
        let entry = String::from_utf8(entry).unwrap();
        assert!(entry.contains(HASH));
        let forged = entry.replace(HASH, &"0".repeat(64));
        *body = json!(STANDARD.encode(forged));
        assert_eq!(signed(&bundle), Err(BadSignature));
    }

    #[test]
    fn what_is_not_a_signature_file_does_not_pass() {
        let mut more = package();
        more["more"] = json!(1);
        assert_eq!(signed(&more), Err(BadSignature), "an unknown field");
        let padded = [PACKAGE, &vec![b' '; MAX_BUNDLE]].concat();
        for text in [&b""[..], b"{}", b"[]", b"null", &padded, &PACKAGE[..4000]] {
            let checked = OpenAiWorkflow.signed(text, &version("0.180.0"));
            assert_eq!(checked, Err(BadSignature));
        }
    }
}
