//! The escape tests against the sandbox itself: the probe runs inside it
//! directly, without an agent. The per-adapter runs are in
//! `aitvaras-agents/tests/sandbox.rs`.

// Helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

use std::path::Path;

use aitvaras_sandbox::escape::{Layout, check};
use aitvaras_sandbox::proxy::{HostList, Proxy};
use aitvaras_sandbox::spawn::{Command, spawn};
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
    let placeholders = cfg!(target_os = "linux").then(|| {
        aitvaras_sandbox::placeholder::Placeholders::create(policy).expect("placeholders")
    });
    let (program, wrapped) = wrap(policy, Path::new(PROBE), args).expect("wrap");
    let mut child = spawn(&Command {
        program,
        args: wrapped,
        cwd: layout.project.clone(),
        env: env.to_vec(),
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
