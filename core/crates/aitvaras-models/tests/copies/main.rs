//! Aitvaras's own copies of the CLIs (#637, D37) against a fake release
//! server, a signing key of the test's own and a stand-in for the CLI's
//! test: nothing real is downloaded or run here.

// Helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use aitvaras_models::copies::testing::{
    FakeWorkflow, LINUX, MAC, Signer, codex_package, codex_release,
};
use aitvaras_models::copies::{
    Cli, CodeCheck, CodexReleases, Copies, Step, Trial, TrialFailed, UpdateError, Version,
    this_platform,
};
use aitvaras_models::installed::{Downloader, System};
use aitvaras_testkit::file_server::{Answer, FakeFileServer};

#[derive(Debug)]
struct Room(AtomicU64);

impl System for Room {
    fn free_disk(&self, _folder: &Path) -> std::io::Result<u64> {
        Ok(self.0.load(Ordering::Relaxed))
    }

    fn memory(&self) -> Option<u64> {
        None
    }
}

/// Says a program is genuine unless told otherwise, about all or about
/// one; remembers which it was asked about.
#[derive(Default)]
struct Code(
    Mutex<Option<String>>,
    Mutex<Vec<PathBuf>>,
    Mutex<Option<&'static str>>,
    /// What a program is signed as, whatever it was asked about.
    Mutex<Option<(&'static str, &'static str)>>,
);

impl CodeCheck for Code {
    fn genuine(&self, _cli: Cli, program: &Path, identifier: Option<&str>) -> Result<(), String> {
        assert!(program.is_file(), "checked before it is there");
        self.1.lock().unwrap().push(program.to_owned());
        if let Some((name, signed_as)) = *self.3.lock().unwrap()
            && program.ends_with(name)
            && identifier.is_some_and(|wanted| wanted != signed_as)
        {
            return Err("the program's code signature".into());
        }
        if self
            .2
            .lock()
            .unwrap()
            .is_some_and(|bad| program.ends_with(bad))
        {
            return Err("the program's code signature".into());
        }
        match self.0.lock().unwrap().clone() {
            Some(wrong) => Err(wrong),
            None => Ok(()),
        }
    }
}

/// The CLI's test: passes unless told to fail at a step, and remembers
/// what it was asked to run.
#[derive(Default)]
struct Tried {
    fails: Mutex<Option<Step>>,
    ran: Mutex<Vec<(PathBuf, String, Vec<u8>)>>,
    hold: Mutex<Option<Arc<tokio::sync::Notify>>>,
}

impl Tried {
    fn note(&self, program: &Path, version: &Version) {
        let bytes = std::fs::read(program).unwrap();
        self.ran
            .lock()
            .unwrap()
            .push((program.to_owned(), version.to_string(), bytes));
    }
}

#[async_trait::async_trait]
impl Trial for Tried {
    async fn starts(
        &self,
        _cli: Cli,
        program: &Path,
        version: &Version,
    ) -> Result<(), TrialFailed> {
        self.note(program, version);
        match *self.fails.lock().unwrap() {
            Some(step) => Err(TrialFailed {
                step,
                reason: "It printed nothing.".into(),
            }),
            None => Ok(()),
        }
    }

    async fn all(
        &self,
        cli: Cli,
        program: &Path,
        version: &Version,
        step: &(dyn Fn(Step) + Send + Sync),
    ) -> Result<(), TrialFailed> {
        let hold = self.hold.lock().unwrap().clone();
        if let Some(hold) = hold {
            hold.notified().await;
        }
        for at in [Step::Starts, Step::SignedIn, Step::Models, Step::Approval] {
            step(at);
            if *self.fails.lock().unwrap() == Some(at) {
                self.note(program, version);
                return Err(TrialFailed {
                    step: at,
                    reason: "It didn't.".into(),
                });
            }
        }
        self.starts(cli, program, version).await
    }
}

struct Setup {
    _folder: tempfile::TempDir,
    home: PathBuf,
    server: FakeFileServer,
    signer: Signer,
    code: Arc<Code>,
    tried: Tried,
    copies: Arc<Copies>,
}

fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn platform() -> &'static str {
    this_platform().expect("a platform the tests run on")
}

impl Setup {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("agents");
        // Anything that isn't put there is not found.
        let server = FakeFileServer::start(Vec::new()).await;
        let signer = Signer::new();
        let code = Arc::new(Code::default());
        let copies = Copies::with(
            home.clone(),
            Downloader::for_copies_in_tests(),
            Arc::new(Room(u64::MAX.into())),
            signer.sources(server.address()),
            code.clone(),
        );
        Self {
            _folder: folder,
            home,
            server,
            signer,
            code,
            tried: Tried::default(),
            copies,
        }
    }

    /// The server has `version` with `program`, and says it is the newest.
    fn release(&self, version: &str, program: &[u8]) {
        for (path, file) in self.signer.release(&v(version), platform(), program) {
            self.server.serve_at(&path, file);
        }
        self.server.serve_at("/latest", format!("{version}\n"));
    }

    async fn update(&self) -> Result<Version, UpdateError> {
        self.copies.update(Cli::Claude, &self.tried).await
    }

    fn current(&self) -> Option<String> {
        self.copies
            .program(Cli::Claude)
            .map(|(_, version)| version.to_string())
    }

    /// The names in Claude's folder, sorted.
    fn folders(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.home.join("claude"))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

#[tokio::test]
async fn a_copy_is_downloaded_checked_tested_and_then_used() {
    let s = Setup::new().await;
    assert_eq!(s.copies.program(Cli::Claude), None, "the user's install");
    assert_eq!(s.copies.state(Cli::Claude), Default::default());

    s.release("1.0.0", b"#!/bin/sh\necho one\n");
    assert_eq!(s.update().await, Ok(v("1.0.0")));
    let (program, version) = s.copies.program(Cli::Claude).unwrap();
    assert_eq!(version, v("1.0.0"));
    assert_eq!(program, s.home.join("claude/1.0.0/claude"));
    assert_eq!(std::fs::read(&program).unwrap(), b"#!/bin/sh\necho one\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&program).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }
    // The test ran on exactly the bytes that are used now.
    let ran = s.tried.ran.lock().unwrap().clone();
    assert_eq!(ran.len(), 1);
    assert_eq!(
        (ran[0].1.as_str(), ran[0].2.as_slice()),
        ("1.0.0", &b"#!/bin/sh\necho one\n"[..])
    );
    assert_eq!(s.folders(), ["1.0.0", "copies.json"]);
    // Only the release's own files were asked for, each once.
    assert_eq!(
        s.server.requests(),
        [
            "get /latest http/1.1".to_owned(),
            "get /1.0.0/manifest.json http/1.1".to_owned(),
            "get /1.0.0/manifest.json.sig http/1.1".to_owned(),
            format!("get /1.0.0/{}/claude http/1.1", platform()),
        ]
    );

    // Again with nothing newer: nothing happens, and that is no failure.
    assert_eq!(s.update().await, Err(UpdateError::NoNewer(v("1.0.0"))));
    assert_eq!(s.copies.state(Cli::Claude).failed, None);

    // The next versions: the one before stays, older ones go.
    s.release("1.1.0", b"two");
    assert_eq!(s.update().await, Ok(v("1.1.0")));
    let state = s.copies.state(Cli::Claude);
    assert_eq!(
        (state.current, state.previous),
        (Some(v("1.1.0")), Some(v("1.0.0")))
    );
    assert_eq!(state.newest, Some(v("1.1.0")));
    assert_eq!(s.folders(), ["1.0.0", "1.1.0", "copies.json"]);
    s.release("1.10.0", b"three");
    assert_eq!(s.update().await, Ok(v("1.10.0")));
    assert_eq!(s.folders(), ["1.1.0", "1.10.0", "copies.json"]);
}

/// A chat's turn runs on the version it started with: its folder stays
/// through any number of updates, and goes when the CLI has ended.
#[tokio::test]
async fn a_running_cli_keeps_its_version() {
    let s = Setup::new().await;
    s.release("1.0.0", b"one");
    s.update().await.unwrap();
    let (running, _) = s.copies.program(Cli::Claude).unwrap();
    let lease = s.copies.lease(&running).expect("a copy's program");
    let second = s.copies.lease(&running).unwrap();
    for (version, bytes) in [("1.1.0", "two"), ("1.2.0", "three")] {
        s.release(version, bytes.as_bytes());
        s.update().await.unwrap();
    }
    assert_eq!(std::fs::read(&running).unwrap(), b"one");
    assert_eq!(s.folders(), ["1.0.0", "1.1.0", "1.2.0", "copies.json"]);
    drop(lease);
    assert!(running.exists(), "another chat still runs on it");
    drop(second);
    assert_eq!(s.folders(), ["1.1.0", "1.2.0", "copies.json"]);
    // A program that isn't a copy's has no lease.
    assert!(s.copies.lease(Path::new("/usr/bin/true")).is_none());
    assert!(s.copies.lease(&s.home.join("claude/claude")).is_none());
}

/// Whatever goes wrong, the version in use stays, nothing half done is
/// left, and the state says why.
#[tokio::test]
async fn a_failed_update_changes_nothing() {
    let s = Setup::new().await;
    s.release("1.0.0", b"one");
    s.update().await.unwrap();
    let good = s.signer.release(&v("1.0.0"), platform(), b"one");
    let untouched = |s: &Setup, what: &str| {
        assert_eq!(s.current().as_deref(), Some("1.0.0"), "{what}");
        assert_eq!(s.folders(), ["1.0.0", "copies.json"], "{what}");
        let (program, _) = s.copies.program(Cli::Claude).unwrap();
        assert_eq!(std::fs::read(program).unwrap(), b"one", "{what}");
        let state = s.copies.state(Cli::Claude);
        assert!(state.failed.is_some() && state.running.is_none(), "{what}");
    };

    // A release signed by somebody else.
    let other = Signer::new();
    for (path, file) in other.release(&v("2.0.0"), platform(), b"evil") {
        s.server.serve_at(&path, file);
    }
    s.server.serve_at("/latest", "2.0.0");
    assert!(matches!(s.update().await, Err(UpdateError::NotGenuine(_))));
    assert!(
        !s.server
            .requests()
            .iter()
            .any(|line| line.contains("/2.0.0/") && line.contains("/claude ")),
        "nothing unsigned is downloaded"
    );
    untouched(&s, "another key");

    // The genuine, signed manifest of an older release under the newer
    // one's address, with that older program.
    for (path, file) in &good {
        s.server
            .serve_at(&path.replace("/1.0.0/", "/2.0.0/"), file.clone());
    }
    assert!(matches!(s.update().await, Err(UpdateError::NotGenuine(_))));
    untouched(&s, "an old manifest again");

    // A signed manifest, another program: longer, shorter, same length.
    s.release("2.0.0", b"good");
    for (bytes, what) in [
        (&b"evil!"[..], "longer"),
        (b"evi", "shorter"),
        (b"evil", "same length"),
    ] {
        s.server
            .serve_at(&format!("/2.0.0/{}/claude", platform()), bytes);
        assert!(
            matches!(s.update().await, Err(UpdateError::NotGenuine(_))),
            "{what}"
        );
        untouched(&s, what);
    }
    s.release("2.0.0", b"good");

    // The manifest is changed after it was signed.
    let changed = String::from_utf8(Signer::manifest(&v("2.0.0"), platform(), b"good"))
        .unwrap()
        .replace("\"size\":4", "\"size\": 4");
    s.server.serve_at("/2.0.0/manifest.json", changed);
    assert!(matches!(s.update().await, Err(UpdateError::NotGenuine(_))));
    untouched(&s, "a changed manifest");
    s.release("2.0.0", b"good");

    // The Mac says the program isn't its maker's.
    *s.code.0.lock().unwrap() = Some("the program's code signature".into());
    assert_eq!(
        s.update().await,
        Err(UpdateError::NotGenuine(
            "the program's code signature".into()
        ))
    );
    untouched(&s, "the code signature");
    assert_eq!(s.tried.ran.lock().unwrap().len(), 1, "it never ran");
    *s.code.0.lock().unwrap() = None;

    // The new version fails its test, at each step.
    for step in [Step::Starts, Step::SignedIn, Step::Models, Step::Approval] {
        *s.tried.fails.lock().unwrap() = Some(step);
        let failed = s.update().await.unwrap_err();
        assert!(matches!(&failed, UpdateError::Trial { step: at, .. } if *at == step));
        assert!(
            failed.to_string().contains("Nothing was changed"),
            "{failed}"
        );
        untouched(&s, step.doing());
    }
    *s.tried.fails.lock().unwrap() = None;

    // The source: an older version, no version, not there, somewhere else.
    s.server.serve_at("/latest", "0.9.0");
    assert!(matches!(s.update().await, Err(UpdateError::Older { .. })));
    untouched(&s, "older");
    for text in ["", "2.0.0/../../x", "latest", &"9".repeat(200)] {
        s.server.serve_at("/latest", text);
        assert!(
            matches!(s.update().await, Err(UpdateError::Source(_))),
            "{text:?}"
        );
        untouched(&s, "no version");
    }
    s.server.serve_at("/latest", "2.0.0");
    s.server.next([Answer::Whole, Answer::Status(404)]);
    assert!(matches!(s.update().await, Err(UpdateError::Source(_))));
    untouched(&s, "no manifest");
    s.server
        .next([Answer::Redirect(format!("{}/latest", s.server.address()))]);
    assert!(matches!(s.update().await, Err(UpdateError::Source(_))));
    untouched(&s, "a redirect");
    let redirected = format!("{}/elsewhere", s.server.address());
    s.server.next([
        Answer::Whole,
        Answer::Whole,
        Answer::Whole,
        Answer::Redirect(redirected),
    ]);
    assert!(s.update().await.is_err());
    assert!(
        !s.server
            .requests()
            .iter()
            .any(|line| line.contains("/elsewhere"))
    );
    untouched(&s, "a redirected program");

    // And after all that, the good release still installs.
    assert_eq!(s.update().await, Ok(v("2.0.0")));
    assert_eq!(s.copies.state(Cli::Claude).failed, None);
}

/// The first copy fails: chats stay on the user's install.
#[tokio::test]
async fn a_failed_first_copy_leaves_the_users_install() {
    let s = Setup::new().await;
    s.release("1.0.0", b"one");
    *s.tried.fails.lock().unwrap() = Some(Step::Approval);
    assert!(s.update().await.is_err());
    assert_eq!(s.copies.program(Cli::Claude), None);
    assert_eq!(s.folders(), Vec::<String>::new());
}

#[tokio::test]
async fn going_back_takes_the_version_before_after_it_started() {
    let s = Setup::new().await;
    assert_eq!(
        s.copies.go_back(Cli::Claude, &s.tried).await,
        Err(UpdateError::NoPrevious)
    );
    s.release("1.0.0", b"one");
    s.update().await.unwrap();
    assert_eq!(
        s.copies.go_back(Cli::Claude, &s.tried).await,
        Err(UpdateError::NoPrevious)
    );
    s.release("1.1.0", b"two");
    s.update().await.unwrap();

    // It doesn't start any more: the newer one stays.
    *s.tried.fails.lock().unwrap() = Some(Step::Starts);
    assert!(matches!(
        s.copies.go_back(Cli::Claude, &s.tried).await,
        Err(UpdateError::Trial {
            step: Step::Starts,
            ..
        })
    ));
    assert_eq!(s.current().as_deref(), Some("1.1.0"));
    *s.tried.fails.lock().unwrap() = None;

    assert_eq!(
        s.copies.go_back(Cli::Claude, &s.tried).await,
        Ok(v("1.0.0"))
    );
    let state = s.copies.state(Cli::Claude);
    assert_eq!(
        (state.current, state.previous),
        (Some(v("1.0.0")), Some(v("1.1.0")))
    );
    // And forward again, without a download.
    let before = s.server.requests().len();
    assert_eq!(
        s.copies.go_back(Cli::Claude, &s.tried).await,
        Ok(v("1.1.0"))
    );
    assert_eq!(s.server.requests().len(), before);
    // Update from the older one: the source's newest is on the disk
    // already. It is tested again, in full, and not downloaded.
    s.copies.go_back(Cli::Claude, &s.tried).await.unwrap();
    *s.tried.fails.lock().unwrap() = Some(Step::Approval);
    assert!(matches!(
        s.update().await,
        Err(UpdateError::Trial {
            step: Step::Approval,
            ..
        })
    ));
    assert_eq!(s.current().as_deref(), Some("1.0.0"));
    assert_eq!(
        s.folders(),
        ["1.0.0", "1.1.0", "copies.json"],
        "it stays to go on"
    );
    *s.tried.fails.lock().unwrap() = None;
    let before = s.server.requests().len();
    assert_eq!(s.update().await, Ok(v("1.1.0")));
    assert_eq!(
        s.server.requests().len(),
        before + 1,
        "only the version is asked"
    );
}

const CODEX: &[(&str, &[u8])] = &[
    ("codex-package.json", b"{}"),
    ("bin/codex", b"codex"),
    ("bin/codex-code-mode-host", b"host"),
    ("bin/codex-exec-server", b"executor"),
    ("codex-path/rg", b"rg"),
];

/// Codex's copies from `s`'s server, for a device of this kind.
fn codex_for(s: &Setup, target: &'static str) -> Arc<Copies> {
    let codex = CodexReleases::at(s.server.address(), target, Arc::new(FakeWorkflow));
    let [claude, _] = s.signer.sources(s.server.address());
    Copies::with(
        s.home.clone(),
        Downloader::for_copies_in_tests(),
        Arc::new(Room(u64::MAX.into())),
        [claude, Arc::new(codex)],
        s.code.clone(),
    )
}

/// Paths and what is there.
type Files = Vec<(String, Vec<u8>)>;

fn serve(s: &Setup, files: Files) {
    for (path, file) in files {
        s.server.serve_at(&path, file);
    }
}

/// The same life as Claude Code's, with a package of several files; on a
/// Mac without a signature file, which OpenAI doesn't publish there.
#[tokio::test]
async fn codex_is_updated_the_same_way() {
    for target in [LINUX, MAC] {
        let s = Setup::new().await;
        let copies = codex_for(&s, target);
        assert_eq!(copies.state(Cli::Codex), Default::default());
        serve(
            &s,
            codex_release(&v("0.1.0"), target, &codex_package(CODEX)),
        );
        assert_eq!(copies.update(Cli::Codex, &s.tried).await, Ok(v("0.1.0")));

        let (program, _) = copies.program(Cli::Codex).unwrap();
        assert_eq!(program, s.home.join("codex/0.1.0/bin/codex"));
        for (name, bytes) in CODEX {
            let file = s.home.join("codex/0.1.0").join(name);
            assert_eq!(std::fs::read(file).unwrap(), *bytes, "{name}");
        }
        // Neither the archive nor a staged folder is left.
        let names = |folder: &str| {
            let mut names: Vec<_> = std::fs::read_dir(s.home.join(folder))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(names("codex"), ["0.1.0", "copies.json"]);
        assert_eq!(
            names("codex/0.1.0"),
            ["bin", "codex-package.json", "codex-path"]
        );
        let package = format!("get /files/rust-v0.1.0/codex-package-{target}.tar.gz");
        let mut asked = vec![
            "get /list/latest http/1.1".to_owned(),
            "get /list/tags/rust-v0.1.0 http/1.1".to_owned(),
        ];
        if target == LINUX {
            asked.push(format!("{package}.sigstore http/1.1"));
        }
        asked.push(format!("{package} http/1.1"));
        assert_eq!(s.server.requests(), asked);

        // A running Codex keeps its version through two updates.
        let lease = copies.lease(&program).expect("a copy's program");
        assert!(
            copies
                .lease(&s.home.join("codex/0.1.0/bin/other"))
                .is_none()
        );
        assert!(copies.lease(&s.home.join("codex/bin/codex")).is_none());
        for version in ["0.2.0", "0.10.0"] {
            serve(
                &s,
                codex_release(&v(version), target, &codex_package(CODEX)),
            );
            assert_eq!(copies.update(Cli::Codex, &s.tried).await, Ok(v(version)));
        }
        assert_eq!(names("codex"), ["0.1.0", "0.10.0", "0.2.0", "copies.json"]);
        drop(lease);
        assert_eq!(names("codex"), ["0.10.0", "0.2.0", "copies.json"]);
        assert_eq!(copies.go_back(Cli::Codex, &s.tried).await, Ok(v("0.2.0")));
        // Claude Code's copies are not touched by any of it.
        assert_eq!(copies.program(Cli::Claude), None);
    }
}

#[tokio::test]
async fn a_failed_codex_update_changes_nothing() {
    let s = Setup::new().await;
    let good = codex_package(CODEX);
    for target in [LINUX, MAC] {
        let copies = codex_for(&s, target);
        if copies.program(Cli::Codex).is_none() {
            serve(&s, codex_release(&v("0.1.0"), target, &good));
            copies.update(Cli::Codex, &s.tried).await.unwrap();
        }
        let file = format!("/files/rust-v0.2.0/codex-package-{target}.tar.gz");
        let list = "/list/tags/rust-v0.2.0";
        // Each starts from a good release and spoils one thing.
        let release = codex_release(&v("0.2.0"), target, &good);
        let listed = String::from_utf8(release[0].1.clone()).unwrap();
        let older = codex_release(&v("0.1.0"), target, &good);
        let without = |name: &str| {
            let files: Vec<_> = CODEX
                .iter()
                .filter(|file| file.0 != name)
                .copied()
                .collect();
            codex_release(&v("0.2.0"), target, &codex_package(&files))
        };
        let mut cases: Vec<(&str, Files)> = vec![
            (
                "another package",
                vec![(file.clone(), vec![b'x'; good.len()])],
            ),
            (
                "a longer package",
                vec![(file.clone(), [&good[..], b"x"].concat())],
            ),
            ("no package", vec![(file.clone(), Vec::new())]),
            (
                "an older release again",
                vec![(list.into(), older[1].1.clone())],
            ),
            (
                "a list that isn't one",
                vec![(list.into(), b"<html>".to_vec())],
            ),
            (
                "a preview",
                vec![(
                    list.into(),
                    listed
                        .replace("\"prerelease\":false", "\"prerelease\":true")
                        .into(),
                )],
            ),
            (
                "no hash",
                vec![(list.into(), listed.replace("sha256:", "md5:").into())],
            ),
            (
                "no package for this device",
                vec![(list.into(), listed.replace(target, "other").into())],
            ),
            ("no program", without("bin/codex")),
            ("a helper is missing", without("bin/codex-exec-server")),
            (
                "not an archive",
                codex_release(&v("0.2.0"), target, b"#!/bin/sh"),
            ),
        ];
        if target == LINUX {
            let at = format!("{file}.sigstore");
            let signed = String::from_utf8(release[2].1.clone()).unwrap();
            for (what, bundle) in [
                (
                    "somebody else's signature",
                    signed.replace("openai", "other"),
                ),
                (
                    "another version's signature",
                    signed.replace("0.2.0", "0.1.0"),
                ),
                ("no signature", String::new()),
                (
                    "OpenAI's signature of another file",
                    format!("openai 0.2.0 {}", "0".repeat(64)),
                ),
            ] {
                cases.push((what, vec![(at.clone(), bundle.into_bytes())]));
            }
        }
        for (what, spoiled) in cases {
            serve(&s, release.clone());
            serve(&s, spoiled);
            let failed = copies.update(Cli::Codex, &s.tried).await;
            assert!(failed.is_err(), "{target}: {what}");
            if what.contains("signature") {
                assert!(
                    matches!(failed, Err(UpdateError::NotGenuine(_))),
                    "{what}: {failed:?}"
                );
                let asked = s.server.requests();
                assert!(
                    asked.last().unwrap().contains(".sigstore "),
                    "{what}: nothing unsigned is downloaded"
                );
            }
            let (program, version) = copies.program(Cli::Codex).unwrap();
            assert_eq!(version, v("0.1.0"), "{target}: {what}");
            assert_eq!(std::fs::read(program).unwrap(), b"codex");
            assert!(!s.home.join("codex/0.2.0").exists(), "{what}");
            assert!(!s.home.join("codex/0.2.0.new").exists(), "{what}");
        }
        // The Mac says one of its programs isn't OpenAI's.
        serve(&s, release.clone());
        *s.code.0.lock().unwrap() = Some("the program's code signature".into());
        let failed = copies.update(Cli::Codex, &s.tried).await;
        assert!(matches!(failed, Err(UpdateError::NotGenuine(_))));
        *s.code.0.lock().unwrap() = None;
        assert_eq!(copies.program(Cli::Codex).unwrap().1, v("0.1.0"));
    }
}

/// The Mac is asked about every program and library in a package, those
/// Aitvaras doesn't know by name too, and one that isn't OpenAI's is
/// enough to refuse it.
#[tokio::test]
async fn every_mac_program_in_a_package_is_checked() {
    let s = Setup::new().await;
    let copies = codex_for(&s, MAC);
    let mut files = CODEX.to_vec();
    files.push(("codex-path/git", b"#!/bin/sh\n"));
    files.push(("lib/new.dylib", b"\xCF\xFA\xED\xFE and so on"));
    files.push(("lib/both.dylib", b"\xCA\xFE\xBA\xBE and so on"));
    files.push(("lib/notes.txt", b"text"));
    serve(&s, codex_release(&v("0.1.0"), MAC, &codex_package(&files)));

    // A library, and a script where Codex looks for programs.
    for bad in ["lib/new.dylib", "codex-path/rg", "codex-path/git"] {
        *s.code.2.lock().unwrap() = Some(bad);
        let failed = copies.update(Cli::Codex, &s.tried).await;
        assert!(matches!(failed, Err(UpdateError::NotGenuine(_))), "{bad}");
        assert_eq!(copies.program(Cli::Codex), None);
    }

    *s.code.2.lock().unwrap() = None;
    s.code.1.lock().unwrap().clear();
    copies.update(Cli::Codex, &s.tried).await.unwrap();
    let checked: Vec<String> = s
        .code
        .1
        .lock()
        .unwrap()
        .iter()
        .map(|program| {
            let text = program.to_str().unwrap();
            text.split_once(".new/files/").unwrap().1.to_owned()
        })
        .collect();
    let wanted = [
        "bin/codex",
        "bin/codex-code-mode-host",
        "bin/codex-exec-server",
        "codex-path/git",
        "codex-path/rg",
        "lib/both.dylib",
        "lib/new.dylib",
    ];
    // Those it always has are checked by name first.
    let always = [&wanted[..3], &["codex-path/rg"]].concat();
    assert_eq!(checked[..4], always);
    assert_eq!(checked[4..], wanted);
}

/// What OpenAI's signature alone can't tell on a Mac: another genuine
/// program of theirs in Codex's place, and a genuine older Codex under a
/// newer version's name.
#[tokio::test]
async fn a_genuine_program_that_isnt_the_release_is_refused() {
    let s = Setup::new().await;
    let copies = codex_for(&s, MAC);
    serve(&s, codex_release(&v("0.1.0"), MAC, &codex_package(CODEX)));
    copies.update(Cli::Codex, &s.tried).await.unwrap();
    serve(&s, codex_release(&v("0.2.0"), MAC, &codex_package(CODEX)));
    for (name, signed_as) in [
        ("bin/codex", "codex-exec-server"),
        ("bin/codex", "com.openai.chat"),
        ("bin/codex-code-mode-host", "codex"),
        ("codex-path/rg", "codex"),
    ] {
        *s.code.3.lock().unwrap() = Some((name, signed_as));
        let failed = copies.update(Cli::Codex, &s.tried).await;
        assert!(
            matches!(failed, Err(UpdateError::NotGenuine(_))),
            "{name} is {signed_as}: {failed:?}"
        );
        assert_eq!(copies.program(Cli::Codex).unwrap().1, v("0.1.0"));
    }
    *s.code.3.lock().unwrap() = None;
    // The older build says its own version when it starts; that check is
    // `aitvaras_chat::copies`'s, with its own test.
    *s.tried.fails.lock().unwrap() = Some(Step::Starts);
    let failed = copies.update(Cli::Codex, &s.tried).await;
    let at_start = matches!(&failed, Err(UpdateError::Trial { step, .. }) if *step == Step::Starts);
    assert!(at_start, "{failed:?}");
    assert_eq!(copies.program(Cli::Codex).unwrap().1, v("0.1.0"));
    assert!(!s.home.join("codex/0.2.0").exists());
    assert!(!s.home.join("codex/0.2.0.new").exists());
}

/// A Mac's disk takes `Bin` for `bin`: a package that spells its folders
/// another way isn't unchecked for that.
#[tokio::test]
async fn folders_in_another_spelling_are_checked_too() {
    const SCRIPT: &[u8] = b"#!/bin/sh\n";
    let s = Setup::new().await;
    let copies = codex_for(&s, MAC);
    let programs = |bin: &str| {
        ["codex", "codex-code-mode-host", "codex-exec-server"].map(|name| format!("{bin}/{name}"))
    };
    for (bin, tools, bad) in [
        ("Bin", "codex-path", "bin/codex"),
        ("BIN", "Codex-Path", "bin/codex-exec-server"),
        ("bin", "Codex-Path", "codex-path/rg"),
        (
            "bin",
            "codex-path",
            "codex-resources/voice/bin/codex-voice-host",
        ),
    ] {
        let (rg, voice) = (
            format!("{tools}/rg"),
            "codex-resources/Voice/bin/codex-voice-host",
        );
        let names = programs(bin);
        let mut files: Vec<(&str, &[u8])> =
            names.iter().map(|name| (name.as_str(), SCRIPT)).collect();
        files.extend([(rg.as_str(), SCRIPT), (voice, SCRIPT)]);
        serve(&s, codex_release(&v("0.1.0"), MAC, &codex_package(&files)));
        *s.code.2.lock().unwrap() = Some(bad);
        let updated = copies.update(Cli::Codex, &s.tried).await;
        // Where the disk does tell them apart, Codex doesn't find a file in
        // the other spelling either, and nothing would run it.
        let there = |name: &str| {
            copies
                .program(Cli::Codex)
                .is_some_and(|(program, _)| program.ancestors().nth(2).unwrap().join(name).exists())
        };
        assert!(
            matches!(updated, Err(UpdateError::NotGenuine(_))) || !there(bad),
            "{bin}, {tools}: {updated:?}"
        );
        let _ = std::fs::remove_dir_all(s.home.join("codex"));
    }
}

/// A preview is never the newest version, whatever the list says.
#[tokio::test]
async fn a_preview_of_codex_is_not_offered() {
    let s = Setup::new().await;
    let copies = codex_for(&s, LINUX);
    let release = codex_release(&v("0.2.0"), LINUX, b"x");
    let listed = String::from_utf8(release[0].1.clone()).unwrap();
    for wrong in [
        listed.replace("\"prerelease\":false", "\"prerelease\":true"),
        listed.replace("\"draft\":false", "\"draft\":true"),
        listed.replace("rust-v0.2.0", "rust-v0.2.0-alpha.1"),
        listed.replace("rust-v0.2.0", "rust-v../0.2.0"),
        listed.replace("rust-v0.2.0", "v0.2.0"),
    ] {
        s.server.serve_at("/list/latest", wrong.clone());
        assert!(copies.newest(Cli::Codex, true).await.is_err(), "{wrong}");
    }
    s.server.serve_at("/list/latest", listed);
    assert_eq!(copies.newest(Cli::Codex, true).await, Ok(v("0.2.0")));
}

#[tokio::test]
async fn one_update_of_a_cli_at_a_time() {
    let s = Setup::new().await;
    s.release("1.0.0", b"one");
    let hold = Arc::new(tokio::sync::Notify::new());
    *s.tried.hold.lock().unwrap() = Some(hold.clone());
    let mut watch = s.copies.watch();
    let (first, second) = tokio::join!(s.update(), async {
        // Until the first one is at its test.
        while s.copies.state(Cli::Claude).running != Some(Step::Starts) {
            watch.changed().await.unwrap();
        }
        let second = s.update().await;
        let back = s.copies.go_back(Cli::Claude, &s.tried).await;
        hold.notify_one();
        (second, back)
    });
    assert_eq!(first, Ok(v("1.0.0")));
    assert_eq!(second, (Err(UpdateError::Busy), Err(UpdateError::Busy)));
    assert_eq!(
        s.copies.state(Cli::Claude).failed,
        None,
        "the running one's state stays"
    );
}

/// What is in the folder by another hand is never run: a link, a folder,
/// a record that names something that isn't a version.
#[tokio::test]
async fn only_an_ordinary_program_of_a_real_version_is_used() {
    let s = Setup::new().await;
    s.release("1.0.0", b"one");
    s.update().await.unwrap();
    let home = s.home.join("claude");
    for record in [
        r#"{"current":"../../../../usr/bin"}"#,
        r#"{"current":"1.0.0/.."}"#,
        r#"{"current":""}"#,
        r#"{"current":7}"#,
        "not json",
    ] {
        std::fs::write(home.join("copies.json"), record).unwrap();
        assert_eq!(s.copies.program(Cli::Claude), None, "{record}");
    }
    // A record that can't be read deletes nothing when a CLI ends.
    std::fs::write(home.join("copies.json"), "not json").unwrap();
    drop(s.copies.lease(&home.join("1.0.0/claude")));
    assert!(home.join("1.0.0/claude").exists());
    // Nor one that can't be opened.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let record = home.join("copies.json");
        std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o000)).unwrap();
        drop(s.copies.lease(&home.join("1.0.0/claude")));
        assert!(home.join("1.0.0/claude").exists());
        std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    std::fs::write(home.join("copies.json"), r#"{"current":"1.0.0"}"#).unwrap();
    assert!(s.copies.program(Cli::Claude).is_some());
    #[cfg(unix)]
    {
        let program = home.join("1.0.0/claude");
        std::fs::remove_file(&program).unwrap();
        std::os::unix::fs::symlink("/bin/sh", &program).unwrap();
        assert_eq!(s.copies.program(Cli::Claude), None, "a link");
        std::fs::remove_file(&program).unwrap();
        std::fs::write(&program, "one").unwrap();
        assert_eq!(s.copies.program(Cli::Claude), None, "not runnable");
    }
}

/// A test that, like a real one, runs the copy and so holds and releases
/// a lease on its folder: at once, or a moment after the test is over.
struct Leasing {
    copies: Arc<Copies>,
    late: bool,
}

#[async_trait::async_trait]
impl Trial for Leasing {
    async fn starts(
        &self,
        _cli: Cli,
        _program: &Path,
        _version: &Version,
    ) -> Result<(), TrialFailed> {
        Ok(())
    }

    async fn all(
        &self,
        _cli: Cli,
        program: &Path,
        _version: &Version,
        _step: &(dyn Fn(Step) + Send + Sync),
    ) -> Result<(), TrialFailed> {
        let lease = self.copies.lease(program);
        if self.late {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_micros(300));
                drop(lease);
            });
        }
        Ok(())
    }
}

/// A CLI that ends while an update runs (the update's own test, or any
/// chat) never takes the update's folders with it: not the one being
/// tested, and not the new one in the moment before it is recorded.
#[tokio::test(flavor = "multi_thread")]
async fn a_cli_that_ends_during_an_update_deletes_nothing_of_it() {
    let s = Setup::new().await;
    let leasing = Leasing {
        copies: s.copies.clone(),
        late: false,
    };
    s.release("1.0.0", b"one");
    s.copies.update(Cli::Claude, &leasing).await.unwrap();
    s.release("1.1.0", b"two");
    s.copies.update(Cli::Claude, &leasing).await.unwrap();
    // Back, and forward again while 1.1.0 is "the one before".
    s.copies.go_back(Cli::Claude, &leasing).await.unwrap();
    let running = s.copies.lease(&s.home.join("claude/1.1.0/claude")).unwrap();
    let before = s.server.requests().len();
    assert_eq!(s.copies.update(Cli::Claude, &leasing).await, Ok(v("1.1.0")));
    assert_eq!(s.server.requests().len(), before + 1, "it is there already");
    assert_eq!(
        std::fs::read(s.home.join("claude/1.1.0/claude")).unwrap(),
        b"two"
    );
    let state = s.copies.state(Cli::Claude);
    assert_eq!(
        (state.current, state.previous),
        (Some(v("1.1.0")), Some(v("1.0.0")))
    );
    drop(running);

    // Many updates, each with a CLI that ends just after its test.
    let late = Leasing {
        copies: s.copies.clone(),
        late: true,
    };
    for n in 2..150 {
        let version = format!("1.{n}.0");
        s.release(&version, version.as_bytes());
        assert_eq!(s.copies.update(Cli::Claude, &late).await, Ok(v(&version)));
        let (program, _) = s.copies.program(Cli::Claude).expect("the new one is there");
        assert_eq!(std::fs::read(program).unwrap(), version.as_bytes());
    }
}

/// An interrupted download keeps its part, also when a chat ends before
/// the next try.
#[tokio::test]
async fn an_interrupted_download_goes_on_after_a_chat_ended() {
    let s = Setup::new().await;
    s.release("1.0.0", b"one");
    s.update().await.unwrap();
    let (running, _) = s.copies.program(Cli::Claude).unwrap();
    let lease = s.copies.lease(&running).unwrap();
    let program = vec![7u8; 300_000];
    s.release("1.1.0", &program);
    s.server.next([
        Answer::Whole,
        Answer::Whole,
        Answer::Whole,
        Answer::Cut(100_000),
        // And then every new try breaks at once.
        Answer::Cut(0),
        Answer::Cut(0),
        Answer::Cut(0),
    ]);
    let cut = s.update().await;
    assert!(matches!(cut, Err(UpdateError::Download(_))), "{cut:?}");
    assert_eq!(s.folders(), ["1.0.0", "1.1.0.new", "copies.json"]);
    drop(lease);
    assert_eq!(s.folders(), ["1.0.0", "1.1.0.new", "copies.json"]);
    assert_eq!(s.update().await, Ok(v("1.1.0")));
    assert_eq!(s.folders(), ["1.0.0", "1.1.0", "copies.json"]);
    assert_eq!(
        std::fs::read(s.copies.program(Cli::Claude).unwrap().0).unwrap(),
        program
    );
}

/// Looking for a newer version asks the source once a day, and one that
/// didn't answer not again right away; the user's own update always asks.
#[tokio::test]
async fn looking_for_a_newer_version_asks_the_source_rarely() {
    let s = Setup::new().await;
    // Nothing there yet.
    assert!(s.copies.newest(Cli::Claude, false).await.is_err());
    assert!(s.copies.newest(Cli::Claude, false).await.is_err());
    assert_eq!(s.server.requests().len(), 1, "not asked again");
    s.release("1.0.0", b"one");
    assert_eq!(s.copies.newest(Cli::Claude, true).await, Ok(v("1.0.0")));
    s.release("1.1.0", b"two");
    assert_eq!(s.copies.newest(Cli::Claude, false).await, Ok(v("1.0.0")));
    assert_eq!(s.server.requests().len(), 2, "known for today");
    assert_eq!(s.copies.state(Cli::Claude).newest, Some(v("1.0.0")));
    assert_eq!(s.update().await, Ok(v("1.1.0")));
}

/// A page that stops waiting for a source that doesn't answer has still
/// asked: the next look leaves the source alone.
#[tokio::test]
async fn a_source_that_never_answers_is_asked_once() {
    let s = Setup::new().await;
    s.server.next([Answer::Hang(0)]);
    for _ in 0..3 {
        let look = s.copies.newest(Cli::Claude, false);
        let _ = tokio::time::timeout(std::time::Duration::from_millis(150), look).await;
    }
    assert_eq!(s.server.requests().len(), 1);
}

/// Without a network the page and the update say so in plain words, and the
/// next answer takes it back.
#[tokio::test]
async fn no_network_is_said_in_plain_words() {
    let s = Setup::new().await;
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = gone.local_addr().unwrap().to_string();
    drop(gone);
    let copies = Copies::with(
        s.home.clone(),
        Downloader::for_copies_in_tests(),
        Arc::new(Room(u64::MAX.into())),
        s.signer.sources(&address),
        s.code.clone(),
    );
    assert_eq!(
        copies.newest(Cli::Claude, false).await,
        Err(UpdateError::NoAnswer)
    );
    assert!(copies.state(Cli::Claude).unanswered);
    assert_eq!(
        copies.update(Cli::Claude, &s.tried).await,
        Err(UpdateError::NoAnswer)
    );
    assert_eq!(
        copies.state(Cli::Claude).failed.as_deref(),
        Some("The official source didn't answer. Check this device's network.")
    );
    // One that answers, whatever it says, has answered.
    assert!(s.copies.newest(Cli::Claude, false).await.is_err());
    assert!(!s.copies.state(Cli::Claude).unanswered);
}

/// A chat from before the first copy runs the user's install.
#[tokio::test]
async fn a_chat_on_the_users_install_is_counted_once_a_copy_is_used() {
    let s = Setup::new().await;
    let chat = s.copies.running(Cli::Claude, Path::new("/usr/bin/true"));
    assert_eq!(s.copies.state(Cli::Claude).others, 0, "on the one in use");
    s.release("1.0.0", b"one");
    s.update().await.unwrap();
    assert_eq!(s.copies.state(Cli::Claude).others, 1);
    drop(chat);
    assert_eq!(s.copies.state(Cli::Claude).others, 0);
    // A copy's program holds its folder, as before.
    let program = s.copies.program(Cli::Claude).unwrap().0;
    let _chat = s.copies.running(Cli::Claude, &program);
    assert_eq!(s.copies.state(Cli::Claude).others, 0);
    assert_eq!(s.folders(), ["1.0.0", "copies.json"]);
}

/// The end of a chat on the user's install deletes no copy, also not one
/// that nothing names yet.
#[tokio::test]
async fn a_chat_on_the_users_install_ends_without_a_clean_up() {
    let s = Setup::new().await;
    let version = s.home.join("claude/1.0.0");
    std::fs::create_dir_all(&version).unwrap();
    drop(s.copies.running(Cli::Claude, Path::new("/usr/bin/true")));
    assert!(version.exists());
}

/// The page can tell a failed way back from a failed update.
#[tokio::test]
async fn a_failed_way_back_is_told_apart() {
    let s = Setup::new().await;
    for (version, bytes) in [("1.0.0", "one"), ("1.1.0", "two")] {
        s.release(version, bytes.as_bytes());
        s.update().await.unwrap();
    }
    *s.tried.fails.lock().unwrap() = Some(Step::Starts);
    assert!(s.copies.go_back(Cli::Claude, &s.tried).await.is_err());
    let state = s.copies.state(Cli::Claude);
    assert!(state.back_failed && state.failed.is_some());
    s.release("1.2.0", b"three");
    assert!(s.update().await.is_err());
    let state = s.copies.state(Cli::Claude);
    assert!(!state.back_failed && state.failed.is_some());
}

/// The page counts the CLIs that still run another copy than the one in use.
#[tokio::test]
async fn chats_on_another_version_are_counted() {
    let s = Setup::new().await;
    s.release("1.0.0", b"one");
    s.update().await.unwrap();
    let chat = s.copies.lease(&s.copies.program(Cli::Claude).unwrap().0);
    assert_eq!(s.copies.state(Cli::Claude).others, 0, "on the one in use");
    s.release("1.1.0", b"two");
    s.update().await.unwrap();
    assert_eq!(s.copies.state(Cli::Claude).others, 1);
    assert_eq!(s.copies.state(Cli::Codex).others, 0);
    let mut told = s.copies.watch();
    told.mark_unchanged();
    drop(chat);
    assert!(told.has_changed().unwrap(), "the page hears of it");
    assert_eq!(s.copies.state(Cli::Claude).others, 0);
}

/// A version this device wouldn't switch to isn't even downloaded.
#[tokio::test]
async fn an_unwanted_version_is_not_downloaded() {
    struct Newer;
    #[async_trait::async_trait]
    impl Trial for Newer {
        async fn wanted(&self, _cli: Cli, _version: &Version) -> Result<(), TrialFailed> {
            Err(TrialFailed {
                step: Step::Starts,
                reason: "The Claude Code in use here is newer.".into(),
            })
        }
        async fn starts(&self, _: Cli, _: &Path, _: &Version) -> Result<(), TrialFailed> {
            Ok(())
        }
        async fn all(
            &self,
            _: Cli,
            _: &Path,
            _: &Version,
            _: &(dyn Fn(Step) + Send + Sync),
        ) -> Result<(), TrialFailed> {
            Ok(())
        }
    }
    let s = Setup::new().await;
    s.release("1.0.0", b"one");
    let failed = s.copies.update(Cli::Claude, &Newer).await.unwrap_err();
    assert!(
        matches!(
            failed,
            UpdateError::Trial {
                step: Step::Starts,
                ..
            }
        ),
        "{failed}"
    );
    assert_eq!(s.server.requests(), ["get /latest http/1.1"]);
    assert_eq!(s.copies.program(Cli::Claude), None);
}
