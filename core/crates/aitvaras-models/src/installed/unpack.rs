//! Unpacks the engine's archive: one folder of plain files, and links
//! between them (the names of a shared library). Everything else stops it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::pin::is_plain;

/// The program in it that answers requests.
const PROGRAM: &str = "llama-server";
/// More than any release has (about 100 MB in 100 files).
const MAX_BYTES: u64 = 2_000_000_000;
const MAX_FILES: usize = 2_000;

fn bad(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

/// Unpacks `archive`, whose one folder is called `folder`, into the new
/// folder `into`, and returns the program. Blocks.
pub(super) fn unpack(archive: &Path, folder: &str, into: &Path) -> io::Result<PathBuf> {
    fs::create_dir(into)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?));
    let (mut files, mut bytes) = (0, 0);
    for entry in tar.entries()? {
        let mut entry = entry?;
        files += 1;
        if files > MAX_FILES {
            return Err(bad("too many files"));
        }
        let path = entry.path()?.into_owned();
        let path = path.to_str().ok_or_else(|| bad("a name isn't UTF-8"))?;
        let name = path
            .strip_prefix(folder)
            .and_then(|rest| rest.strip_prefix('/').or(rest.is_empty().then_some("")))
            .ok_or_else(|| bad(format!("{path:?} is outside its folder")))?;
        let kind = entry.header().entry_type();
        if kind.is_dir() && name.is_empty() {
            continue;
        }
        if !is_plain(name) {
            return Err(bad(format!("{path:?} is not a plain name")));
        }
        let to = into.join(name);
        if kind.is_symlink() {
            let target = entry.link_name()?.ok_or_else(|| bad("a link to nothing"))?;
            let target = target.to_str().filter(|target| is_plain(target));
            let target = target.ok_or_else(|| bad(format!("{path:?} leads elsewhere")))?;
            link(target, &to)?;
            continue;
        }
        if !kind.is_file() {
            return Err(bad(format!("{path:?} is not a file")));
        }
        let mode = if entry.header().mode()? & 0o111 == 0 {
            0o600
        } else {
            0o700
        };
        let mut options = OpenOptions::new();
        // A new file, so nothing is written through a link made before.
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode);
        let mut file = options.open(&to)?;
        bytes += io::copy(&mut (&mut entry).take(MAX_BYTES - bytes + 1), &mut file)?;
        if bytes > MAX_BYTES {
            return Err(bad("too large"));
        }
    }
    let program = into.join(PROGRAM);
    if !fs::symlink_metadata(&program).is_ok_and(|meta| meta.is_file()) {
        return Err(bad(format!("no {PROGRAM} in it")));
    }
    Ok(program)
}

#[cfg(unix)]
fn link(target: &str, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

#[cfg(not(unix))]
fn link(_target: &str, _at: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use tar::{Builder, EntryType, Header};

    /// Writes the names as they are; the `tar` crate would refuse some.
    fn archive(at: &Path, entries: &[(&str, EntryType, &str)]) {
        let gz = GzEncoder::new(File::create(at).unwrap(), Compression::fast());
        let mut tar = Builder::new(gz);
        for (name, kind, content) in entries {
            let mut header = Header::new_gnu();
            header.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*kind);
            header.set_mode(0o755);
            let mut data = content.as_bytes();
            if !kind.is_file() {
                header.as_gnu_mut().unwrap().linkname[..content.len()]
                    .copy_from_slice(content.as_bytes());
                data = b"";
            }
            header.set_size(data.len() as u64);
            header.set_cksum();
            tar.append(&header, data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    const SERVER: (&str, EntryType, &str) = ("llama-b1/llama-server", EntryType::Regular, "x");

    #[test]
    fn a_release_unpacks_with_its_links() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.tar.gz");
        let entries = [
            ("llama-b1/", EntryType::Directory, ""),
            SERVER,
            ("llama-b1/libllama.0.dylib", EntryType::Regular, "lib"),
            (
                "llama-b1/libllama.dylib",
                EntryType::Symlink,
                "libllama.0.dylib",
            ),
        ];
        archive(&file, &entries);
        let into = dir.path().join("run");
        let program = unpack(&file, "llama-b1", &into).unwrap();
        assert_eq!(program, into.join("llama-server"));
        assert_eq!(fs::read(into.join("libllama.dylib")).unwrap(), b"lib");
    }

    #[test]
    fn nothing_is_written_outside_the_folder() {
        use EntryType as T;
        let attacks: &[&[(&str, T, &str)]] = &[
            &[SERVER, ("llama-b1/../../out", T::Regular, "x")],
            &[SERVER, ("/tmp/aitvaras-out", T::Regular, "x")],
            &[SERVER, ("other/llama-server", T::Regular, "x")],
            &[SERVER, ("llama-b10/x", T::Regular, "x")],
            &[SERVER, ("llama-b1/sub/x", T::Regular, "x")],
            &[SERVER, ("llama-b1/x", T::Symlink, "../../out")],
            &[SERVER, ("llama-b1/x", T::Symlink, "/etc/hosts")],
            &[SERVER, ("llama-b1/x", T::Symlink, "..")],
            &[SERVER, ("llama-b1/x", T::Link, "/etc/hosts")],
            &[SERVER, ("llama-b1/x", T::Fifo, "")],
            // A link, then a file through it.
            &[
                SERVER,
                ("llama-b1/x", T::Symlink, "y"),
                ("llama-b1/x", T::Regular, "x"),
            ],
            // No program, or only a link to one.
            &[("llama-b1/x", T::Regular, "x")],
            &[
                ("llama-b1/x", T::Regular, "x"),
                ("llama-b1/llama-server", T::Symlink, "x"),
            ],
        ];
        for (i, entries) in attacks.iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("a.tar.gz");
            archive(&file, entries);
            let into = dir.path().join("a/b/run");
            fs::create_dir_all(into.parent().unwrap()).unwrap();
            assert!(unpack(&file, "llama-b1", &into).is_err(), "attack {i}");
            assert!(!dir.path().join("a/out").exists() && !dir.path().join("out").exists());
        }
        assert!(!Path::new("/tmp/aitvaras-out").exists());
    }
}
