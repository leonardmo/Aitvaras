//! Pairing and messaging between real processes (#108, #159).
//! The same refusal check runs after replicated removal in
//! aitvarasd/tests/three_peers.rs, where the full core is available.

#[path = "two_process/refusal.rs"]
mod refusal;

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use aitvaras_mesh::{DeviceIdentity, FileSecretStore, PairingLink};

const BIN: &str = env!("CARGO_BIN_EXE_aitvaras-mesh-demo");
const WAIT: Duration = Duration::from_secs(20);

/// Kills the child if the test fails, so no process outlives the test.
struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run(args: &[&str]) -> (bool, String) {
    let child = Command::new(BIN)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn join");
    let mut guard = Guard(child);
    let (tx, rx) = mpsc::channel();
    let stdout = guard.0.stdout.take().expect("stdout");
    let stderr = guard.0.stderr.take().expect("stderr");
    std::thread::spawn(move || {
        let mut out = String::new();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            out.push_str(&line);
            out.push('\n');
        }
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            out.push_str(&line);
            out.push('\n');
        }
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(WAIT).expect("join process hung");
    let ok = guard.0.wait().map(|s| s.success()).unwrap_or(false);
    (ok, out)
}

#[tokio::test]
async fn two_processes_pair_exchange_and_reconnect_from_pins() {
    let listen_dir = tempfile::tempdir().expect("dir");
    let join_dir = tempfile::tempdir().expect("dir");
    let other_dir = tempfile::tempdir().expect("dir");

    let child = Command::new(BIN)
        .args(["listen", listen_dir.path().to_str().expect("path")])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn listener");
    let mut listener = Guard(child);
    let stdout = listener.0.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let line = rx.recv_timeout(WAIT).expect("listener printed nothing");
    let link = line.strip_prefix("LINK ").expect("link line").to_owned();

    // A device with a tampered secret is refused and pins nothing.
    let tampered = {
        use base64::Engine as _;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let (prefix, body) = link.rsplit_once(':').expect("prefix");
        let mut bytes = URL_SAFE_NO_PAD.decode(body).expect("base64");
        bytes[40] ^= 1; // inside the secret (bytes 32..64)
        format!("{prefix}:{}", URL_SAFE_NO_PAD.encode(bytes))
    };
    let (ok, out) = run(&["join", other_dir.path().to_str().expect("path"), &tampered]);
    assert!(!ok, "tampered link paired: {out}");
    assert!(
        out.contains("ERROR pairing failed: the pairing secret did not match"),
        "{out}"
    );

    let join_path = join_dir.path().to_str().expect("path");
    let (ok, out) = run(&["join", join_path, &link]);
    assert!(ok, "{out}");
    assert!(
        out.contains("PAIRED") && out.contains("REPLY echo:hello"),
        "{out}"
    );

    // With the window used up, the third device from the failed pairing
    // can't connect even with the right address and pin.
    let listener_link = PairingLink::parse(&link).expect("link");
    let other =
        DeviceIdentity::load_or_create(&FileSecretStore::new(other_dir.path().join("secrets")))
            .expect("third device");
    refusal::refused_by(other, &[(listener_link.listener, listener_link.addrs[0])]).await;

    // A new process with only the stored identity and pins: no pairing.
    let (ok, out) = run(&["join", join_path, "--bye"]);
    assert!(ok, "{out}");
    assert!(
        !out.contains("PAIRED") && out.contains("REPLY echo:bye"),
        "{out}"
    );

    // The listener exits by itself after "bye".
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        if let Some(status) = listener.0.try_wait().expect("wait") {
            assert!(status.success());
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "listener did not exit"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
