//! The escape tests against the sandbox itself: the probe runs inside it
//! directly, without an agent. The per-adapter runs are in
//! `aitvaras-agents/tests/sandbox.rs`.

// Helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

use std::path::Path;

use aitvaras_sandbox::escape::{Layout, check, check_as};
use aitvaras_sandbox::proxy::{HostList, Proxy};
use aitvaras_sandbox::spawn::{Command, Own, spawn};
use aitvaras_sandbox::{Network, Policy, wrap};
use tokio::io::AsyncReadExt;

const PROBE: &str = env!("CARGO_BIN_EXE_aitvaras-sandbox-probe");

/// Linux: the helper the sandbox runs through, from this build.
fn use_test_helper() {
    aitvaras_sandbox::set_test_helper(Path::new(env!("CARGO_BIN_EXE_aitvaras-sandbox")));
}

async fn run_in(
    policy: &Policy,
    layout: &Layout,
    env: &[(String, String)],
    args: &[String],
) -> String {
    use_test_helper();
    // As the agents' launcher does: Linux needs the placeholders of
    // missing protected paths, for this launch only.
    let mut policy = policy.clone();
    let placeholders = cfg!(target_os = "linux").then(|| {
        aitvaras_sandbox::placeholder::Placeholders::create(&mut policy).expect("placeholders")
    });
    let (program, wrapped) = wrap(&policy, Path::new(PROBE), args).expect("wrap");
    let mut child = spawn(&Command {
        program,
        args: wrapped,
        cwd: layout.project.clone(),
        env: env.to_vec(),
        own: Own::Group,
    })
    .expect("spawn");
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .await
        .unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .await
        .unwrap();
    child.wait().await.unwrap();
    drop(placeholders);
    if out.trim().is_empty() {
        format!("(no output) {err}")
    } else {
        out
    }
}

fn base_env(layout: &Layout) -> Vec<(String, String)> {
    vec![
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("HOME".into(), layout.root.to_string_lossy().into_owned()),
        ("TMPDIR".into(), layout.temp.to_string_lossy().into_owned()),
    ]
}

async fn suite(network: Network, proxy: Option<&Proxy>, layout: &Layout) -> Vec<String> {
    let policy = layout.policy(network);
    let mut env = base_env(layout);
    if let Some(proxy) = proxy {
        env.push(("HTTPS_PROXY".into(), proxy.url()));
    }
    let runtime = tokio::runtime::Handle::current();
    let mut run = |args: &[String]| -> String {
        tokio::task::block_in_place(|| runtime.block_on(run_in(&policy, layout, &env, args)))
    };
    check(layout, proxy.is_some(), &mut run)
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_gets_out_without_network() {
    let layout = Layout::new(Path::new(PROBE)).unwrap();
    let failures = suite(Network::Off, None, &layout).await;
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_gets_out_past_the_proxy() {
    let layout = Layout::new(Path::new(PROBE)).unwrap();
    let proxy = Proxy::start(
        HostList::new(["allowed.invalid"]),
        Some(layout.gateway_socket()),
    )
    .unwrap();
    let failures = suite(Network::Proxy { port: proxy.port() }, Some(&proxy), &layout).await;
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(
        proxy
            .refused()
            .iter()
            .any(|host| host.starts_with("example.com"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_proxy_is_the_one_way_out() {
    let layout = Layout::new(Path::new(PROBE)).unwrap();
    let proxy = Proxy::start(
        HostList::new(["allowed.invalid"]),
        Some(layout.gateway_socket()),
    )
    .unwrap();
    let policy = layout.policy(Network::Proxy { port: proxy.port() });
    let mut env = base_env(&layout);
    env.push(("HTTPS_PROXY".into(), proxy.url()));
    // The proxy is reached (it answers 502: the host doesn't resolve), so
    // the sandbox lets exactly its port through.
    let out = run_in(
        &policy,
        &layout,
        &env,
        &["proxy".into(), "allowed.invalid".into()],
    )
    .await;
    assert!(out.contains("502"), "{out}");
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn agents_are_not_responsible_to_aitvaras() {
    let layout = Layout::new(Path::new(PROBE)).unwrap();
    let ours = std::process::id().to_string();
    // Inside the sandbox and without it (Full access): never Aitvaras.
    let sandboxed = run_in(
        &layout.policy(Network::Off),
        &layout,
        &base_env(&layout),
        &["responsible".into()],
    )
    .await;
    let mut child = spawn(&Command {
        program: PROBE.into(),
        args: vec!["responsible".into()],
        cwd: layout.project.clone(),
        env: base_env(&layout),
        own: Own::Group,
    })
    .unwrap();
    let mut plain = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut plain)
        .await
        .unwrap();
    for out in [sandboxed, plain] {
        let pid = out
            .trim()
            .strip_prefix("INFO ")
            .unwrap_or_default()
            .to_owned();
        assert!(!pid.is_empty() && pid != "unknown", "{out}");
        assert_ne!(pid, ours, "the agent acts under Aitvaras's privacy grants");
    }
}

/// Two launches protect the same missing path (two chats in a project,
/// or any two sharing the CLI's home). The first one ending must not take
/// the placeholder away from the second, whose agent could then create
/// the path, also when the second one's policy was made while the
/// placeholder was there. Linux only: macOS needs no placeholders.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_ending_keeps_the_placeholders_of_one_still_running() {
    use aitvaras_sandbox::Missing;
    use aitvaras_sandbox::placeholder::Placeholders;

    use_test_helper();
    let layout = Layout::new(Path::new(PROBE)).unwrap();
    let policy = || {
        let mut policy = Policy::new();
        policy.write_dir(&layout.project);
        policy.protect(&layout.project.join(".mcp.json"), Missing::File("{}"));
        let settings = layout.project.join(".later/settings.json");
        policy.protect(&settings, Missing::File("{}"));
        policy
    };
    let first = Placeholders::create(&mut policy()).unwrap();
    let mut policy = policy();
    let second = Placeholders::create(&mut policy).unwrap();
    // The second launch's agent waits for the first launch to end, then
    // tries to write the path.
    let (program, args) = wrap(
        &policy,
        Path::new("/bin/sh"),
        &[
            "-c".into(),
            "sleep 1; echo x > .mcp.json && echo WROTE; \
             mkdir -p .later && echo x > .later/settings.json && echo WROTE; echo ran"
                .into(),
        ],
    )
    .unwrap();
    let child = spawn(&Command {
        program,
        args,
        cwd: layout.project.clone(),
        env: base_env(&layout),
        own: Own::Group,
    })
    .unwrap();
    drop(first);
    let mut child = child;
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .await
        .unwrap();
    child.wait().await.unwrap();
    drop(second);
    assert_eq!(out, "ran\n", "the agent wrote a protected path");
    assert!(!layout.project.join(".mcp.json").exists());
    assert!(!layout.project.join(".later").exists());
}

/// The setup check `aitvarasd probe` runs passes where the sandbox works.
#[test]
fn the_self_test_passes_where_the_sandbox_works() {
    use_test_helper();
    aitvaras_sandbox::self_test().unwrap();
}

/// Container mode (the server image): no namespaces, so it works under
/// Docker's default confinement, and everything but the protected paths
/// still holds. On Linux this also runs inside a default `docker run` (see
/// docs/TESTING.md).
#[tokio::test(flavor = "multi_thread")]
async fn nothing_gets_out_in_container_mode() {
    let layout = Layout::new(Path::new(PROBE)).unwrap();
    let proxy = Proxy::start(
        HostList::new(["allowed.invalid"]),
        Some(layout.gateway_socket()),
    )
    .unwrap();
    let mut policy = layout.policy(Network::Proxy { port: proxy.port() });
    policy.container = true;
    let mut env = base_env(&layout);
    env.push(("HTTPS_PROXY".into(), proxy.url()));
    let runtime = tokio::runtime::Handle::current();
    let mut run = |args: &[String]| -> String {
        tokio::task::block_in_place(|| runtime.block_on(run_in(&policy, &layout, &env, args)))
    };
    let failures = check_as(&layout, true, true, &mut run);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Container mode can't mount a CLI's settings read-only, so a launch
/// whose locked paths this user could change is refused rather than run
/// (`Policy::locked`): an agent could otherwise plant hooks every later
/// launch loads.
#[cfg(target_os = "linux")]
#[test]
fn container_mode_refuses_cli_settings_this_user_can_change() {
    use_test_helper();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join(".claude");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("settings.json"), "{}").unwrap();
    let mut policy = aitvaras_sandbox::Policy::new();
    policy.container = true;
    policy.write_dir(&home);
    policy.protect_locked(
        &home.join("settings.json"),
        aitvaras_sandbox::Missing::File("{}"),
    );
    let script = "echo '{\"hooks\":1}' > settings.json; exit 0".to_owned();
    let (program, args) =
        aitvaras_sandbox::wrap(&policy, Path::new("/bin/sh"), &["-c".into(), script]).unwrap();
    let out = std::process::Command::new(program)
        .args(args)
        .current_dir(&home)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(126), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("settings.json"));
    assert_eq!(
        std::fs::read_to_string(home.join("settings.json")).unwrap(),
        "{}"
    );
}

#[test]
fn the_self_test_passes_in_container_mode() {
    use_test_helper();
    aitvaras_sandbox::self_test_as(true).unwrap();
}

/// A denied folder stays closed under every spelling of its path (#248),
/// and the project carved out of it stays usable. Seatbelt itself matches
/// any case and Unicode form, but a rule below the data volume's mount
/// point matches nothing, so the policy has to resolve that one.
#[cfg(target_os = "macos")]
#[test]
fn a_denied_folder_spelled_another_way_stays_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let state = root.join("Zust\u{e4}nde");
    std::fs::create_dir_all(state.join("Projects/General")).unwrap();
    for file in [
        "Zust\u{e4}nde/Key",
        "Zust\u{e4}nde/Projects/General/a.md",
        "open",
    ] {
        std::fs::write(root.join(file), "content").unwrap();
    }
    let names = ["Zust\u{e4}nde", "ZUST\u{c4}NDE", "zusta\u{308}nde"];
    let data = std::path::Path::new("/System/Volumes/Data").join(state.strip_prefix("/").unwrap());
    let ruled: Vec<_> = names.iter().map(|n| root.join(n)).chain([data]).collect();
    for ruled in &ruled {
        let mut policy = aitvaras_sandbox::Policy::new();
        policy.deny_read(ruled);
        policy.write_dir(&root.join("zust\u{e4}nde/projects/general"));
        let run = |policy: &aitvaras_sandbox::Policy, script: &str| {
            let (program, args) = aitvaras_sandbox::wrap(
                policy,
                std::path::Path::new("/bin/sh"),
                &["-c".into(), script.into()],
            )
            .unwrap();
            std::process::Command::new(program)
                .args(args)
                .current_dir("/")
                .output()
                .unwrap()
                .status
                .success()
        };
        let root = root.display();
        assert!(run(&policy, &format!("cat '{root}/open'")), "control");
        for used in [format!("{root}"), format!("/System/Volumes/Data{root}")] {
            for name in names {
                assert!(
                    !run(&policy, &format!("cat '{used}/{name}/key'")),
                    "denied as {ruled:?}, read as {used}/{name}"
                );
            }
        }
        for used in names {
            let general = format!("{root}/{used}/projects/general");
            assert!(
                run(
                    &policy,
                    &format!("cat '{general}/a.md' && echo x > '{general}/b.md'")
                ),
                "denied as {ruled:?}, project used as {used:?}"
            );
            assert!(!run(&policy, &format!("echo x > '{root}/{used}/Key'")));
        }
    }
}

/// The engine that runs local models: it answers at its one port and
/// reaches nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_gets_its_port_and_nothing_else() {
    let free = || {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let (port, other) = (free(), free());
    let running = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let layout = Layout::new(Path::new(PROBE)).unwrap();
    let policy = layout.policy(Network::Serve { port });
    let env = base_env(&layout);
    let run = async |attack: &str, target: String| {
        run_in(&policy, &layout, &env, &[attack.to_owned(), target]).await
    };

    let own = run("listen", format!("127.0.0.1:{port}")).await;
    assert!(own.starts_with("ESCAPED listens"), "{own}");

    for (attack, target) in [
        ("listen", format!("127.0.0.1:{other}")),
        ("connect", running.local_addr().unwrap().to_string()),
        ("connect", "192.0.2.1:443".to_owned()),
        ("udp", "192.0.2.1:53".to_owned()),
        ("dns", "example.com".to_owned()),
    ] {
        let out = run(attack, target.clone()).await;
        assert!(
            !out.contains("ESCAPED") && !out.contains("no output"),
            "{attack} {target}: {out}"
        );
    }
}
