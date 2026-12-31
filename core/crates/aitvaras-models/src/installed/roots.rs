//! Which certificates a download trusts on Android.
//!
//! Elsewhere reqwest asks the system. On Android that goes through Java, which
//! the app would have to hand over to it at every start, and it panics if
//! nobody did. The system's own certificates are also files that every app may
//! read, so they are read here. The user's own ones aren't among them, as in
//! every app that doesn't ask for them. A download is checked by its hash anyway.

use std::io;
use std::path::Path;

use reqwest::Certificate;

/// The newer place first: there Android updates them without a new system.
#[cfg(target_os = "android")]
const FOLDERS: [&str; 2] = [
    "/apex/com.android.conscrypt/cacerts",
    "/system/etc/security/cacerts",
];

/// The system's certificates. Blocks for a moment.
#[cfg(target_os = "android")]
pub(super) fn of_the_system() -> io::Result<Vec<Certificate>> {
    first_of(&FOLDERS.map(Path::new))
}

/// Those of the first folder that has any.
fn first_of(folders: &[&Path]) -> io::Result<Vec<Certificate>> {
    let mut problem = io::Error::from(io::ErrorKind::NotFound);
    for folder in folders {
        match all_in(folder) {
            Ok(all) if !all.is_empty() => return Ok(all),
            Ok(_) => {}
            Err(error) => problem = error,
        }
    }
    Err(problem)
}

fn all_in(folder: &Path) -> io::Result<Vec<Certificate>> {
    std::fs::read_dir(folder)?
        .map(|entry| {
            let pem = std::fs::read(entry?.path())?;
            Certificate::from_pem(&pem).map_err(io::Error::other)
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::print_stdout)]
mod tests {
    use super::*;

    #[test]
    fn the_first_folder_with_certificates_counts() {
        let state = tempfile::tempdir().unwrap();
        let folder = |name: &str, files: usize| {
            let folder = state.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            for file in 0..files {
                let pem = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
                std::fs::write(folder.join(format!("{file}.0")), pem).unwrap();
            }
            folder
        };
        let (none, two, one) = (folder("none", 0), folder("two", 2), folder("one", 1));
        let gone = state.path().join("gone");
        assert_eq!(first_of(&[&gone, &none, &two, &one]).unwrap().len(), 2);
        // Never a client that trusts nobody and says only that it can't connect.
        assert!(first_of(&[&gone, &none]).is_err());
    }

    /// Not in CI: by hand on an emulator (docs/TESTING.md, "Dictation").
    #[cfg(target_os = "android")]
    #[test]
    fn this_phone_has_certificates_a_download_can_use() {
        let at = std::time::Instant::now();
        assert!(of_the_system().unwrap().len() > 50);
        super::super::Downloader::new().unwrap();
        println!("read twice in {:?}", at.elapsed());
    }
}
