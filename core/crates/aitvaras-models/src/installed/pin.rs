//! What may be downloaded: a file with its size and its SHA-256.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// A SHA-256 as 64 small hex digits. Nothing else can be one.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256Hex(String);

impl Sha256Hex {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The hash of what is on the disk. Blocks.
    pub fn of_file(path: &Path) -> std::io::Result<Self> {
        let mut hasher = Sha256::new();
        let mut file = std::fs::File::open(path)?;
        let mut buffer = vec![0u8; 1 << 20];
        loop {
            match file.read(&mut buffer)? {
                0 => break,
                read => hasher.update(&buffer[..read]),
            }
        }
        Ok(Self(
            hasher
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        ))
    }
}

impl TryFrom<String> for Sha256Hex {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if text.len() == 64 && text.bytes().all(hex) {
            Ok(Self(text))
        } else {
            Err("not a SHA-256")
        }
    }
}

impl From<Sha256Hex> for String {
    fn from(hash: Sha256Hex) -> Self {
        hash.0
    }
}

/// Usable as one part of a path and of an address: no separator, no `..`.
pub(crate) fn is_plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

/// The engine's release this version of Aitvaras was tested with.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineRelease {
    pub version: String,
    /// On GitHub, as `owner/name`.
    pub repository: String,
    pub files: BTreeMap<String, EngineFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineFile {
    pub name: String,
    pub size: u64,
    pub sha256: Sha256Hex,
}

impl EngineRelease {
    /// The one in `engine/release.json`; `None` if that is broken, so that
    /// nothing is installed then.
    pub fn shipped() -> Option<Self> {
        Self::parse(include_str!("../../engine/release.json"))
    }

    pub fn parse(json: &str) -> Option<Self> {
        let release: Self = serde_json::from_str(json).ok()?;
        let plain = is_plain(&release.version)
            && release.repository.split('/').count() == 2
            && release.repository.split('/').all(is_plain)
            && release.files.values().all(|file| is_plain(&file.name));
        plain.then_some(release)
    }

    /// The file for this device; `None` where the engine doesn't run.
    pub fn file(&self) -> Option<&EngineFile> {
        let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        self.files.get(&target)
    }
}

/// One model file at one fixed revision, with what is shown before it is
/// downloaded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    /// What the engine and chats call it. It names one file for good: a newer
    /// file of the same model gets another.
    pub id: String,
    /// What the user reads.
    pub name: String,
    /// On Hugging Face, as `owner/name`.
    pub repository: String,
    /// The full commit, never a branch, which could change.
    pub revision: String,
    pub file: String,
    pub size: u64,
    pub sha256: Sha256Hex,
    /// Its license's name, such as `Apache-2.0`.
    pub license: String,
    /// The memory it takes in bytes, with `context_tokens`.
    pub memory: u64,
    /// The context it runs with.
    pub context_tokens: u32,
}

impl ModelFile {
    /// Whether its names lead nowhere else and it is a fixed revision.
    pub fn is_valid(&self) -> bool {
        is_plain(&self.id)
            && self.repository.split('/').count() == 2
            && self.repository.split('/').all(is_plain)
            && self.revision.len() == 40
            && self.revision.bytes().all(|b| b.is_ascii_hexdigit())
            && self.file.split('/').all(is_plain)
            && self.size > 0
            && self.context_tokens > 0
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_pin_has_a_file_for_every_platform() {
        let release = EngineRelease::shipped().unwrap();
        for target in ["macos-aarch64", "linux-x86_64", "linux-aarch64"] {
            let file = &release.files[target];
            assert!(file.name.contains(&release.version) && file.size > 1_000_000);
        }
    }

    #[test]
    fn a_pin_without_a_hash_is_none() {
        let pin = include_str!("../../engine/release.json");
        assert!(EngineRelease::parse(pin).is_some());
        let hash = EngineRelease::shipped().unwrap().files["macos-aarch64"]
            .sha256
            .as_str()
            .to_owned();
        for broken in ["", "latest", &hash[1..], &hash.to_uppercase()] {
            assert!(EngineRelease::parse(&pin.replace(&hash, broken)).is_none());
        }
        assert!(EngineRelease::parse(&pin.replace("\"sha256\"", "\"sha\"")).is_none());
        assert!(EngineRelease::parse(&pin.replace("\"b13725\"", "\"../b1\"")).is_none());
        assert!(EngineRelease::parse(&pin.replace("llama-b13725-bin-m", "../m")).is_none());
    }
}
