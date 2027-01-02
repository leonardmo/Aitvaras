//! The agents' own SSH keys (D48, `docs/features/areas.md`, "The agents' own
//! keys").
//!
//! - [`certificate`]: what a yes is. The device the user is at builds it, its
//!   secure hardware signs it, and the device that asked checks it.
//! - [`agent`]: hands the login key to the one `ssh` Aitvaras started, and to
//!   nobody else, without a file.
//!
//! No cryptography of its own: OpenSSH's formats through the `ssh-key` crate.

pub mod agent;
pub mod certificate;

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
pub use ssh_key::Signature;
use ssh_key::public::KeyData;
pub use ssh_key::public::PublicKey;
use ssh_key::{Algorithm, EcdsaCurve};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("this isn't a key Aitvaras can use here")]
    Key,
    #[error("the approval doesn't fit what was asked for")]
    Mismatch,
    #[error("the approval isn't signed by one of the user's approval devices")]
    Signer,
    #[error("the clocks of the two devices differ by more than five minutes")]
    Clock,
    #[error("the command can't be approved by itself")]
    Command,
}

/// One server and the user there, as certificates and the server's own list
/// name it. It is made from what makes the server that one server, so an
/// entry with another server's name on it is another one.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ServerId(String);

const SERVER: &str = "aitvaras-";

impl ServerId {
    /// `keys` are the server's host keys, as `type base64`.
    pub fn new(user: &str, keys: &BTreeSet<String>) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"aitvaras/ssh-server/1\0");
        // JSON keeps the parts apart.
        hash.update(serde_json::json!([user, keys]).to_string());
        let hash = hash.finalize();
        let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        ServerId(format!("{SERVER}{hex}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ServerId {
    type Error = KeyError;

    fn try_from(text: String) -> Result<Self, KeyError> {
        let hex = text.strip_prefix(SERVER).ok_or(KeyError::Key)?;
        let fine = hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        fine.then_some(ServerId(text)).ok_or(KeyError::Key)
    }
}

impl From<ServerId> for String {
    fn from(id: ServerId) -> String {
        id.0
    }
}

impl fmt::Debug for ServerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The public half of a device's approval key: P-256, which both the Secure
/// Enclave and the Android Keystore make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approver(PublicKey);

impl Approver {
    /// From the point as both systems give it: 65 bytes, uncompressed.
    pub fn from_point(point: &[u8]) -> Result<Self, KeyError> {
        let key = p256::ecdsa::VerifyingKey::from_sec1_bytes(point).map_err(|_| KeyError::Key)?;
        let key = ssh_key::public::EcdsaPublicKey::from(&key);
        Ok(Approver(PublicKey::from(KeyData::Ecdsa(key))))
    }

    /// From `ecdsa-sha2-nistp256 AAAA…`.
    pub fn from_text(text: &str) -> Result<Self, KeyError> {
        let key = PublicKey::from_openssh(text).map_err(|_| KeyError::Key)?;
        let p256 = Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        };
        let plain = PublicKey::from(key.key_data().clone());
        (key.algorithm() == p256)
            .then_some(Approver(plain))
            .ok_or(KeyError::Key)
    }

    pub fn text(&self) -> String {
        self.0.to_openssh().unwrap_or_default()
    }

    /// Whether this key signed `message` (ECDSA with SHA-256, DER).
    pub fn signed(&self, message: &[u8], signature: &[u8]) -> bool {
        use p256::ecdsa::signature::Verifier;
        let KeyData::Ecdsa(key) = self.0.key_data() else {
            return false;
        };
        let key = p256::ecdsa::VerifyingKey::try_from(key);
        let signature = p256::ecdsa::Signature::from_der(signature);
        matches!((key, signature), (Ok(key), Ok(sig)) if key.verify(message, &sig).is_ok())
    }

    /// The line for `authorized_keys`: lets in certificates of this key for
    /// `server` only, without forwarding and terminal. `device` is its name.
    pub fn line(&self, server: &ServerId, device: &str) -> String {
        let name: String = device
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(40)
            .collect();
        format!(
            "restrict,cert-authority,principals=\"{}\" {} aitvaras-{}",
            server.as_str(),
            self.text(),
            name.trim_matches('-'),
        )
    }

    pub fn public(&self) -> PublicKey {
        self.0.clone()
    }

    pub(crate) fn key(&self) -> &KeyData {
        self.0.key_data()
    }
}

/// `command` as `ssh` has to send it, so that `/bin/sh` there gets exactly it
/// whatever the user's shell is.
pub fn for_server(command: &str) -> String {
    format!("exec /bin/sh -c {}", quoted(command))
}

/// `command` as one word for whatever shell the user has there: quotes and
/// backslashes stand outside of the quotes, which every shell reads alike.
fn quoted(command: &str) -> String {
    let mut out = String::with_capacity(command.len() + 16);
    let mut open = false;
    for c in command.chars() {
        let bare = matches!(c, '\'' | '\\');
        if bare == open {
            out.push('\'');
            open = !open;
        }
        if bare {
            out.push('\\');
        }
        out.push(c);
    }
    if open {
        out.push('\'');
    }
    if out.is_empty() { "''".into() } else { out }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Whatever the login shell there is, `sh` gets exactly the command.
    #[test]
    fn a_command_arrives_as_it_is_in_every_shell() {
        let commands = [
            "",
            "echo hi",
            r"printf '%s\n' 'a b' \\ \' \$x",
            "a'\\''b\\",
            "$(touch x) `y` !! {a,b} ~ * # \" ;& |\n\tnext",
            "''\\\\''",
        ];
        for shell in ["/bin/sh", "/bin/bash", "/bin/zsh", "/bin/dash"] {
            if !std::path::Path::new(shell).exists() {
                continue;
            }
            for command in commands {
                let out = std::process::Command::new(shell)
                    .args(["-c", &format!("printf %s {}", quoted(command))])
                    .output()
                    .unwrap();
                assert_eq!(String::from_utf8_lossy(&out.stdout), command, "{shell}");
            }
        }
    }
}
