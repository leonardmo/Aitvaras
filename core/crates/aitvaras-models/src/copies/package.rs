//! Unpacks a CLI that comes as an archive of several files (#637). Its
//! hash was checked before, so this only makes sure that a mistake in it
//! can't reach outside its folder or fill the disk.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

/// Today's Codex has about a third of this.
const MAX_BYTES: u64 = 2_000_000_000;
const MAX_ENTRIES: usize = 1_000;

/// How Mac programs and libraries begin: for 32 and 64 bits, in either
/// byte order, and for several processors in one file.
const MACH_O: [[u8; 4]; 8] = [
    [0xFE, 0xED, 0xFA, 0xCE],
    [0xFE, 0xED, 0xFA, 0xCF],
    [0xCE, 0xFA, 0xED, 0xFE],
    [0xCF, 0xFA, 0xED, 0xFE],
    [0xCA, 0xFE, 0xBA, 0xBE],
    [0xCA, 0xFE, 0xBA, 0xBF],
    [0xBE, 0xBA, 0xFE, 0xCA],
    [0xBF, 0xBA, 0xFE, 0xCA],
];

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// Unpacks the `.tar.gz` at `archive` into the new folder `into`: ordinary
/// files and folders with plain names, nothing else. All of it is on the
/// disk afterwards, so that a power loss leaves no half program behind a
/// record that names it. Blocks.
pub(super) fn unpack(archive: &Path, into: &Path) -> io::Result<()> {
    unpack_within(archive, into, MAX_BYTES)
}

fn unpack_within(archive: &Path, into: &Path, max: u64) -> io::Result<()> {
    fs::create_dir(into)?;
    // Whatever the archive holds, no more than this is ever unpacked, with
    // room for the entries' headers.
    let headers = (MAX_ENTRIES as u64) * 4096;
    let tar = flate2::read::GzDecoder::new(File::open(archive)?).take(max + headers);
    let mut tar = tar::Archive::new(tar);
    let mut left = max;
    for (count, entry) in tar.entries()?.enumerate() {
        let mut entry = entry?;
        if count >= MAX_ENTRIES {
            return Err(bad("it has too many files"));
        }
        let name = entry.path()?.into_owned();
        let plain = name
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
        if !plain {
            return Err(bad("a file in it is outside its folder"));
        }
        let to = into.join(&name);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            fs::create_dir_all(&to)?;
            continue;
        }
        if !kind.is_file() {
            return Err(bad("something in it isn't a file"));
        }
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut options = OpenOptions::new();
        // A new file: nothing in the archive replaces another.
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            let runs = entry.header().mode()? & 0o111 != 0;
            let mode = if runs { 0o755 } else { 0o644 };
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode);
        }
        let size = entry.header().size()?;
        left = left
            .checked_sub(size)
            .ok_or_else(|| bad("it is too large"))?;
        let mut file = options.open(&to)?;
        if io::copy(&mut entry, &mut file)? != size {
            return Err(bad("a file in it isn't whole"));
        }
        file.sync_all()?;
    }
    sync_folders(into)
}

/// What in `folder` can be run: every file in its `programs` folders,
/// whatever it is, and every Mac program or library anywhere else, whatever
/// its name and whether or not it is marked as runnable. Blocks.
///
/// The `programs` folders are opened by these names, as the CLI does, never
/// compared with the names in the package: a Mac's disk takes `Bin` for
/// `bin`.
pub(super) fn code_in(folder: &Path, programs: &[&str]) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for name in programs {
        let programs = folder.join(name);
        if programs.exists() {
            files_in(&programs, &mut found)?;
        }
    }
    let mut all = Vec::new();
    files_in(folder, &mut all)?;
    for file in all {
        if is_mac_code(&file)? {
            found.push(file);
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

fn files_in(folder: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            files_in(&entry.path(), found)?;
        } else {
            found.push(entry.path());
        }
    }
    Ok(())
}

fn is_mac_code(file: &Path) -> io::Result<bool> {
    let mut start = Vec::new();
    File::open(file)?.take(4).read_to_end(&mut start)?;
    Ok(MACH_O.iter().any(|magic| start == magic))
}

fn sync_folders(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_folders(&entry.path())?;
        }
    }
    super::sync_folder(folder)
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::{Builder, EntryType, Header};

    use super::*;

    /// An archive with one entry of any name and kind after a good one.
    fn with(folder: &Path, name: &str, kind: EntryType, link: Option<&str>) -> PathBuf {
        let at = folder.join("package.tar.gz");
        let mut tar = Builder::new(GzEncoder::new(
            File::create(&at).unwrap(),
            Compression::fast(),
        ));
        let mut good = Header::new_gnu();
        good.set_size(4);
        good.set_mode(0o755);
        tar.append_data(&mut good, "bin/codex", &b"good"[..])
            .unwrap();
        let mut header = Header::new_gnu();
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(0o4666);
        let data: &[u8] = if kind == EntryType::Regular {
            b"evil"
        } else {
            b""
        };
        header.set_size(data.len() as u64);
        if let Some(link) = link {
            header.set_link_name(link).unwrap();
        }
        header.set_cksum();
        tar.append(&header, data).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        at
    }

    #[test]
    fn a_package_is_unpacked_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let archive = with(folder.path(), "lib/notes.txt", EntryType::Regular, None);
        let into = folder.path().join("files");
        unpack(&archive, &into).unwrap();
        assert_eq!(fs::read(into.join("bin/codex")).unwrap(), b"good");
        let mode =
            |name: &str| fs::metadata(into.join(name)).unwrap().permissions().mode() & 0o7777;
        assert_eq!((mode("bin/codex"), mode("lib/notes.txt")), (0o755, 0o644));
        assert!(
            unpack(&archive, &into).is_err(),
            "never into a folder that is there"
        );
    }

    #[test]
    fn nothing_leaves_the_folder() {
        for (name, kind, link) in [
            ("../out", EntryType::Regular, None),
            ("bin/../../out", EntryType::Regular, None),
            ("/tmp/aitvaras-out", EntryType::Regular, None),
            ("bin/codex", EntryType::Regular, None),
            ("bin/link", EntryType::Symlink, Some("/etc")),
            ("bin/hard", EntryType::Link, Some("bin/codex")),
            ("bin/pipe", EntryType::Fifo, None),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let archive = with(folder.path(), name, kind, link);
            assert!(
                unpack(&archive, &folder.path().join("files")).is_err(),
                "{name}"
            );
            assert!(!folder.path().join("out").exists(), "{name}");
        }
    }

    #[test]
    fn an_archive_that_is_too_large_or_cut_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let archive = with(folder.path(), "more", EntryType::Regular, None);
        assert!(unpack_within(&archive, &folder.path().join("small"), 7).is_err());
        unpack_within(&archive, &folder.path().join("fits"), 8).unwrap();
        let whole = fs::read(&archive).unwrap();
        fs::write(&archive, &whole[..whole.len() / 2]).unwrap();
        assert!(unpack(&archive, &folder.path().join("cut")).is_err());
    }
}
