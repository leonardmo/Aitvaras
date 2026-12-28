//! A project's code on each device (#614), over the in-memory mesh and a
//! git server on loopback: devices that get it by themselves, everything
//! that can be missing, and the attacks on that path.
#![allow(clippy::unwrap_used)]

mod approving;
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aitvaras_mesh::{DeviceIdentity, MemoryMesh, MemoryNetwork, MemorySecretStore, Mesh};
use aitvaras_model::{ChatId, ProjectCode, ProjectId, StorageMode};
use aitvaras_peer::protocol::{Envelope, Request, Response};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::{activity, chats, ops};
use aitvaras_testkit::git_server::{Access, FakeGitServer, git};
use aitvaras_testkit::{ManualClock, RecordingNotifier, SequentialIds};
use aitvaras_viewmodels::{
    AgentSource, ChatAgent, Core, CoreConfig, CoreError, DeviceRole, MeshSetup, ProjectSetup,
    ProjectStorage, SetupState,
};
use common::ProjectsMirror;
use common::chat::FakeLauncher;

#[derive(Debug)]
struct Info(&'static str);

impl PeerHost for Info {
    fn app_version(&self) -> String {
        "1.0.0".into()
    }
    fn status(&self) -> StatusReport {
        StatusReport {
            name: self.0.into(),
            ..StatusReport::default()
        }
    }
}

struct Peer {
    core: Arc<Core>,
    mesh: MemoryMesh,
    launcher: Arc<FakeLauncher>,
    clock: Arc<ManualClock>,
    dir: tempfile::TempDir,
    key: MemorySecretStore,
    n: u8,
    name: &'static str,
}

impl Peer {
    /// Quits and starts again, with what it stored.
    async fn restart(self, net: &MemoryNetwork) -> Peer {
        self.core.shutdown().await;
        let Peer {
            dir, key, n, name, ..
        } = self;
        start(net, n + 50, name, dir, key).await
    }

    fn id(&self) -> String {
        self.mesh.local_id().to_hex()
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.dir.path().canonicalize().unwrap().join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    async fn use_folder(&self, project: &str, folder: &Path) {
        let folder = Some(folder.to_string_lossy().into_owned());
        self.core.set_project_folder(project, folder).await.unwrap();
    }

    fn settings(&self, project: &str) -> Option<aitvaras_model::ProjectSettings> {
        let project: ProjectId = project.parse().unwrap();
        self.core
            .store()
            .read(|conn| {
                if !ops::project_is_live(conn, project)? {
                    return Ok(None);
                }
                ops::project_settings(conn, project).map(Some)
            })
            .unwrap()
    }

    fn setup(&self, project: &str) -> Option<ProjectSetup> {
        let project: ProjectId = project.parse().unwrap();
        self.core
            .store()
            .read(|conn| aitvaras_store::project_code::get(conn, project))
            .unwrap()
            .map(Into::into)
    }

    async fn reaches(&self, project: &str, state: SetupState) -> String {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let now = self.setup(project);
            if let Some(setup) = now.as_ref().filter(|setup| setup.state == state) {
                return setup.problem.clone();
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{state:?} wanted, {now:?} there"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The code entries of the activity log, with what they were given.
    fn log(&self) -> Vec<String> {
        let entries = self
            .core
            .store()
            .read(|conn| activity::range(conn, 1, 1000))
            .unwrap();
        entries
            .into_iter()
            .filter(|entry| entry.tool.starts_with("project."))
            .map(|entry| format!("{entry:?}"))
            .collect()
    }

    /// Everything this device keeps, as text.
    fn kept(&self) -> String {
        let mut text = String::new();
        for name in ["core.sqlite", "core.sqlite-wal"] {
            if let Ok(bytes) = std::fs::read(self.dir.path().join(name)) {
                text.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
        text
    }
}

async fn peer(net: &MemoryNetwork, n: u8, name: &'static str) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    start(net, n, name, dir, MemorySecretStore::default()).await
}

async fn start(
    net: &MemoryNetwork,
    n: u8,
    name: &'static str,
    dir: tempfile::TempDir,
    key: MemorySecretStore,
) -> Peer {
    let launcher = Arc::new(FakeLauncher::default());
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    let clock = ManualClock::new();
    config.clock = Some(clock.clone());
    config.ids = Some(SequentialIds::with_prefix(u64::from(n)));
    config.agents = AgentSource::Custom {
        launcher: launcher.clone(),
        input_ids: SequentialIds::with_prefix(100 + u64::from(n)),
    };
    config.home = Some(dir.path().join("home"));
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    let (mesh, inbox) = net.join_identity(DeviceIdentity::load_or_create(&key).unwrap());
    let peers_file = dir.path().join("peers.json");
    for id in aitvaras_peer::Peers::load(&peers_file).pinned {
        mesh.trust()
            .pin(aitvaras_mesh::DeviceId::from_hex(&id).unwrap());
    }
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file,
        info: Arc::new(Info(name)),
        role: if name == "Server" {
            DeviceRole::Server
        } else {
            DeviceRole::Screen
        },
        serve_screens: true,
    })
    .unwrap();
    Peer {
        core,
        mesh,
        launcher,
        clock,
        dir,
        key,
        n,
        name,
    }
}

/// The devices, all in one group that may use each other.
async fn group(net: &MemoryNetwork, names: &[&'static str]) -> Vec<Peer> {
    let mut peers: Vec<Peer> = Vec::new();
    for (n, name) in names.iter().enumerate() {
        let new = peer(net, n as u8 + 1, name).await;
        if let Some(first) = peers.first() {
            let link = first.mesh.open_pairing().encode();
            new.core.pair(&link).await.unwrap();
            let others: Vec<&Arc<Core>> = peers.iter().map(|peer| &peer.core).collect();
            approving::let_in_by_any(&others, &new.core).await;
        }
        peers.push(new);
    }
    let cores: Vec<&Arc<Core>> = peers.iter().map(|peer| &peer.core).collect();
    approving::may_use_each_other(&cores).await;
    peers
}

/// `peer` is back and reaches the others, which had given up on it.
async fn back_online(net: &MemoryNetwork, peer: &Peer, others: &[&Peer]) {
    net.set_online(peer.mesh.local_id(), true);
    let hello = Envelope::new(Request::App {
        body: serde_json::json!({"type": "opsChanged"}),
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    for other in others {
        let to = other.mesh.local_id();
        // It may have given up on them, too.
        while let Err(error) = peer
            .mesh
            .request(to, hello.encode(), Duration::from_secs(5))
            .await
        {
            assert!(tokio::time::Instant::now() < deadline, "{error}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn eventually(mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A checkout with one commit, an ignored `.env` and unfinished work.
fn checkout(peer: &Peer) -> PathBuf {
    checkout_in(&peer.folder("site"))
}

fn checkout_in(site: &Path) -> PathBuf {
    let site = site.to_path_buf();
    git(&site, &["init", "-q"]);
    std::fs::write(site.join("index.html"), "<h1>hi</h1>").unwrap();
    std::fs::write(site.join(".gitignore"), ".env\n").unwrap();
    git(&site, &["add", "-A"]);
    git(&site, &["commit", "-q", "-m", "First"]);
    std::fs::write(site.join(".env"), "KEY=s3cret").unwrap();
    std::fs::write(site.join("draft.html"), "not yet").unwrap();
    site
}

/// A project on `on`, which every other device knows.
async fn project(on: &Peer, others: &[&Peer]) -> String {
    let project = on.core.create_project("Site").await.unwrap().id;
    eventually(|| others.iter().all(|peer| peer.settings(&project).is_some())).await;
    project
}

/// A git project whose repository is on `on` and, with `served`, on a
/// server too. Every other device knows where.
async fn git_project(
    on: &Peer,
    others: &[&Peer],
    served: bool,
) -> (String, PathBuf, Option<FakeGitServer>) {
    let project = project(on, others).await;
    let site = checkout(on);
    let server = if served {
        let server = FakeGitServer::start(&site).await;
        let address = server.address_with("alex", "s3cret");
        git(&site, &["remote", "add", "origin", &address]);
        Some(server)
    } else {
        None
    };
    on.use_folder(&project, &site).await;
    on.core
        .set_project_storage(&project, ProjectStorage::Git)
        .await
        .unwrap();
    let known = |peer: &Peer| {
        let settings = peer.settings(&project).unwrap();
        settings.storage == StorageMode::Git
            && settings.code.on.is_some()
            && settings.code.address.is_some() == served
    };
    eventually(|| known(on) && others.iter().all(|peer| known(peer))).await;
    (project, site, server)
}

fn has_code(folder: &Path) -> bool {
    std::fs::read_to_string(folder.join("index.html")).is_ok_and(|text| text == "<h1>hi</h1>")
}

/// Nothing the user would find in or beside the folder.
fn untouched(folder: &Path) -> bool {
    let beside = std::fs::read_dir(folder.parent().unwrap())
        .unwrap()
        .flatten()
        .any(|entry| {
            let name = entry.file_name();
            name.to_string_lossy().starts_with(".aitvaras-download")
        });
    !beside && std::fs::read_dir(folder).unwrap().next().is_none()
}

async fn send_as(from: &MemoryMesh, to: &Peer, body: serde_json::Value) -> serde_json::Value {
    let envelope = Envelope::new(Request::App { body });
    let reply = from
        .request(
            to.mesh.local_id(),
            envelope.encode(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    let reply: Envelope<Response> = serde_json::from_slice(&reply).unwrap();
    match reply.body {
        Response::App { body } => body,
        other => panic!("{other:?}"),
    }
}

fn status(peer: &Peer, chat: &str) -> (chats::ChatStatus, usize) {
    let chat: ChatId = chat.parse().unwrap();
    peer.core
        .store()
        .read(|conn| {
            let queued = aitvaras_store::turns::queue(conn, chat)?.len();
            Ok((chats::get(conn, chat)?.unwrap().status, queued))
        })
        .unwrap()
}

fn rows(peer: &Peer, chat: &str) -> String {
    let chat: ChatId = chat.parse().unwrap();
    peer.core
        .store()
        .read(|conn| {
            let record = chats::get(conn, chat)?.unwrap();
            chats::range(conn, chat, 1, record.rows)
        })
        .unwrap()
        .into_iter()
        .map(|row| row.json)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_git_project_comes_to_two_devices_added_at_once_and_the_password_to_none() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Laptop"]).await;
    let [server, mac, laptop] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _git) = git_project(mac, &[server, laptop], true).await;

    let on_server = mac.core.on(&server.id()).unwrap();
    let own = laptop.folder("site");
    let (one, ()) = tokio::join!(
        on_server.create_project_folder(&project),
        laptop.use_folder(&project, &own)
    );
    one.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    laptop.reaches(&project, SetupState::Ready).await;
    let there = server.dir.path().join("home/Aitvaras/Projects/Site");
    for folder in [&there, &own] {
        eventually(|| has_code(folder)).await;
        assert!(!folder.join(".env").exists());
        assert_eq!(git(folder, &["status", "--porcelain"]), "");
    }

    // Logged where it ran, with who asked and where the code came from: the
    // git host, or a device that came online in the moment it was asked for.
    for (peer, asked_by) in [(server, Some(mac)), (laptop, None)] {
        let mut log = peer.log();
        log.retain(|entry| entry.contains("project.download_code"));
        assert_eq!(log.len(), 1, "{}: {log:?}", peer.name);
        let gave = |other: &&Peer| {
            log[0].contains(&format!("Get the project's code from {}", other.name))
                && other
                    .log()
                    .iter()
                    .any(|entry| entry.contains("project.send_code") && entry.contains(peer.name))
        };
        assert!(
            log[0].contains("Download the project's code from 127.0.0.1")
                || peers.iter().any(|other| gave(&other)),
            "{}: {log:?}",
            peer.name
        );
        if let Some(by) = asked_by {
            let request = format!("request from device {}", &by.id()[..12]);
            assert!(log[0].contains(&request), "{log:?}");
        }
    }
    for peer in &peers {
        assert!(!peer.kept().contains("s3cret"));
    }
    assert!(!git(&there, &["config", "--list", "--local"]).contains("s3cret"));

    // Every device sees how its own folder stands.
    let mirror = ProjectsMirror::new();
    let _screen = on_server.subscribe_projects(mirror.clone());
    eventually(|| {
        let rows = mirror.rows.lock().unwrap();
        rows.iter().any(|row| {
            row.id == project
                && row.setup.as_ref().map(|setup| setup.state) == Some(SetupState::Ready)
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_added_later_gets_the_code_while_the_first_device_is_off() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Phone"]).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _git) = git_project(mac, &[server, phone], true).await;
    net.set_online(mac.mesh.local_id(), false);
    let there = phone.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(
        &server.dir.path().join("home/Aitvaras/Projects/Site")
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changing_to_git_brings_the_code_and_a_synced_folder_that_is_empty_starts_no_chat() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let project = project(mac, &[server]).await;
    let site = checkout(mac);
    let _git = FakeGitServer::start(&site).await;
    git(&site, &["remote", "add", "origin", &_git.address()]);
    mac.use_folder(&project, &site).await;
    eventually(|| server.settings(&project).unwrap().code.on.is_some()).await;
    let empty = server.folder("site");
    server.use_folder(&project, &empty).await;
    server.reaches(&project, SetupState::FolderEmpty).await;

    let refused = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Fix it")
        .await;
    assert!(
        matches!(&refused, Err(CoreError::Invalid { message }) if message.contains("empty here")),
        "{refused:?}"
    );
    assert!(untouched(&empty) && _git.requests().is_empty());

    mac.core
        .set_project_storage(&project, ProjectStorage::Git)
        .await
        .unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&empty));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_an_address_another_device_gives_what_is_committed() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, site, _) = git_project(mac, &[server], false).await;
    net.set_online(mac.mesh.local_id(), false);
    let folder = server.folder("site");
    server.use_folder(&project, &folder).await;
    let problem = server.reaches(&project, SetupState::WaitingForDevice).await;
    assert!(problem.contains("Open Aitvaras there"), "{problem}");
    assert!(untouched(&folder));

    // It goes on by itself once the other one is back.
    back_online(&net, mac, &[server]).await;
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&folder));
    assert!(!folder.join(".env").exists() && !folder.join("draft.html").exists());
    assert_eq!(
        git(&folder, &["rev-parse", "HEAD"]),
        git(&site, &["rev-parse", "HEAD"])
    );
    // The other one's folder is as it was, and its log says who got it.
    assert_eq!(git(&site, &["status", "--porcelain"]), "?? draft.html");
    let log = mac.log();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains("project.send_code"), "{log:?}");
    assert!(log[0].contains(&server.id()[..12]), "{log:?}");
    for peer in &peers {
        let left = std::fs::read_dir(peer.dir.path().join("moves"));
        let code = left.into_iter().flatten().flatten();
        let code: Vec<_> = code.map(|entry| entry.file_name()).collect();
        assert!(code.len() <= 1, "{code:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_access_another_device_helps_and_else_it_says_where_to_sign_in() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, _, web) = git_project(mac, &[server], true).await;
    let web = web.unwrap();
    web.set(Access::Refused);
    let folder = server.folder("site");
    server.use_folder(&project, &folder).await;
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&folder));
    let origin = git(&folder, &["remote", "get-url", "origin"]);
    assert_eq!(origin, web.address(), "it can push once it's signed in");

    net.set_online(mac.mesh.local_id(), false);
    let other = server.folder("other");
    server.use_folder(&project, &other).await;
    let problem = server.reaches(&project, SetupState::NeedsSignIn).await;
    assert!(problem.contains("Sign in to 127.0.0.1"), "{problem}");
    assert!(untouched(&other));
    web.set(Access::Open);
    server.core.set_up_project(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&other));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_that_breaks_off_leaves_nothing_and_can_be_tried_again() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, _, web) = git_project(mac, &[server], true).await;
    let web = web.unwrap();
    net.set_online(mac.mesh.local_id(), false);
    web.set(Access::CutOff);
    let folder = server.folder("site");
    server.use_folder(&project, &folder).await;
    let problem = server.reaches(&project, SetupState::Failed).await;
    assert!(!problem.is_empty());
    assert!(untouched(&folder));
    web.set(Access::Open);
    server.core.set_up_project(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&folder));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_with_other_files_stays_as_it_is() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, _, web) = git_project(mac, &[server], true).await;
    let folder = server.folder("site");
    std::fs::write(folder.join("index.html"), "mine").unwrap();
    server.use_folder(&project, &folder).await;
    let problem = server.reaches(&project, SetupState::OtherFiles).await;
    assert!(problem.contains("Nothing was changed"), "{problem}");
    let refused = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Fix it")
        .await;
    assert!(matches!(refused, Err(CoreError::Invalid { .. })));
    server.core.set_up_project(&project).await.unwrap();
    assert_eq!(
        server.setup(&project).unwrap().state,
        SetupState::OtherFiles
    );
    let text = std::fs::read_to_string(folder.join("index.html")).unwrap();
    assert_eq!(text, "mine");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    assert!(web.unwrap().requests().is_empty() && server.log().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_waits_for_the_code_and_then_starts_in_its_worktree() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, _, web) = git_project(mac, &[server], true).await;
    let web = web.unwrap();
    web.set(Access::Slow);
    net.set_online(mac.mesh.local_id(), false);
    let folder = server.folder("site");
    server.use_folder(&project, &folder).await;
    let chat = server
        .core
        .start_chat_with(
            &project,
            ChatAgent::ClaudeCode,
            "Fix it",
            None,
            true,
            &[],
            None,
            None,
        )
        .await
        .unwrap();
    eventually(|| rows(server, &chat).contains("is being downloaded")).await;
    server
        .core
        .send_message(&chat, "And test it")
        .await
        .unwrap();
    assert_eq!(status(server, &chat), (chats::ChatStatus::Idle, 2));
    assert_eq!(server.launcher.launched(), 0);
    assert_eq!(
        rows(server, &chat).matches("is being downloaded").count(),
        1
    );

    web.set(Access::Open);
    let agent = server.launcher.latest().await;
    eventually(|| agent.sent().first().is_some_and(|text| text == "Fix it")).await;
    assert!(has_code(&folder));
    let id: ChatId = chat.parse().unwrap();
    let worktree = server
        .core
        .store()
        .read(|conn| aitvaras_store::worktrees::get(conn, id))
        .unwrap()
        .unwrap();
    assert!(has_code(Path::new(&worktree.path)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_project_starts_in_its_empty_folder() {
    let net = MemoryNetwork::new();
    let mac = peer(&net, 1, "Mac").await;
    let project = mac.core.create_project("Fresh").await.unwrap().id;
    let folder = mac.folder("fresh");
    mac.use_folder(&project, &folder).await;
    mac.core
        .set_project_storage(&project, ProjectStorage::Git)
        .await
        .unwrap();
    assert_eq!(mac.setup(&project).unwrap().state, SetupState::Ready);
    mac.core
        .start_chat(&project, ChatAgent::ClaudeCode, "Begin")
        .await
        .unwrap();
    mac.launcher.latest().await;
    assert!(untouched(&folder));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_inside_another_repository_is_noticed() {
    let net = MemoryNetwork::new();
    let mac = peer(&net, 1, "Mac").await;
    let outer = checkout(&mac);
    let project = mac.core.create_project("Notes").await.unwrap().id;
    let inner = outer.join("notes");
    std::fs::create_dir(&inner).unwrap();
    std::fs::write(inner.join("todo.md"), "").unwrap();
    mac.use_folder(&project, &inner).await;
    let problem = mac.reaches(&project, SetupState::InsideRepository).await;
    assert!(problem.contains(&*outer.to_string_lossy()), "{problem}");
    mac.core
        .start_chat(&project, ChatAgent::ClaudeCode, "Sort them")
        .await
        .unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| !agent.catch_ups().is_empty()).await;
    let facts = agent.catch_ups()[0].clone().unwrap();
    assert!(facts.contains("not this project's"), "{facts}");

    // One that repository tracks is a part of it.
    git(&outer, &["add", "notes"]);
    mac.core.set_up_project(&project).await.unwrap();
    assert_eq!(mac.setup(&project).unwrap().state, SetupState::Ready);
}

// MARK: Attacks

/// `peers[2]` may use none of the others from here on.
async fn shut_out(peers: &[Peer]) {
    let last = &peers[2];
    for peer in &peers[..2] {
        peer.core
            .set_device_access(&last.id(), false, None)
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_device_without_permission_syncs_starts_no_download() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Box"]).await;
    let [server, _mac, bad] = peers.as_slice() else {
        panic!()
    };
    shut_out(&peers).await;
    let project = project(bad, &[server]).await;
    let folder = server.folder("site");
    server.use_folder(&project, &folder).await;
    let web = FakeGitServer::start(&checkout(bad)).await;
    let (id, address) = (project.parse::<ProjectId>().unwrap(), web.address());
    let on = bad.id();
    bad.core
        .store()
        .write(move |ctx| {
            ctx.set_project_storage(id, &StorageMode::Git)?;
            let code = ProjectCode {
                address: Some(address),
                on: Some(on),
            };
            ctx.set_project_code(id, &code)
        })
        .await
        .unwrap();
    server.reaches(&project, SetupState::FolderEmpty).await;

    // Nor may it ask for one, or say who gets code there.
    for action in [
        serde_json::json!({"type": "setUpProject", "project": project}),
        serde_json::json!({"type": "shareProject", "project": project, "device": bad.id(), "put": true, "now": true}),
        serde_json::json!({"type": "createProjectFolder", "project": project}),
    ] {
        let body = serde_json::json!({"type": "action", "action": action});
        let answer = send_as(&bad.mesh, server, body).await;
        assert!(answer.to_string().contains("notAllowed"), "{answer}");
    }
    assert_eq!(
        server.setup(&project).unwrap().state,
        SetupState::FolderEmpty
    );
    assert!(untouched(&folder) && web.requests().is_empty() && server.log().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_gets_code_only_from_one_it_may_use_or_that_its_user_put_the_project_on() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Box"]).await;
    let [_server, mac, new] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[new], false).await;
    shut_out(&peers).await;
    let ask = serde_json::json!({"type": "codeWanted", "project": project});
    let answer = send_as(&new.mesh, mac, ask.clone()).await;
    assert!(answer.to_string().contains("notAllowed"), "{answer}");
    let unknown = serde_json::json!({"type": "codeWanted", "project": uuid::Uuid::nil()});
    assert_eq!(send_as(&new.mesh, mac, unknown).await, answer);
    assert!(mac.log().is_empty());

    // The user puts the project on it from the Mac: that is the permission.
    let there = mac.core.on(&new.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    new.reaches(&project, SetupState::Ready).await;
    assert!(has_code(
        &new.dir.path().join("home/Aitvaras/Projects/Site")
    ));

    // It ends with the folder, for this project and for the pieces.
    there.set_project_folder(&project, None).await.unwrap();
    let answer = send_as(&new.mesh, mac, ask).await;
    assert!(answer.to_string().contains("notAllowed"), "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn packed_code_goes_only_to_the_device_that_asked() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Box"]).await;
    let [server, mac, other] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server, other], false).await;
    let ask = serde_json::json!({"type": "codeWanted", "project": project});
    let id = loop {
        let answer = send_as(&server.mesh, mac, ask.clone()).await;
        if let Some(id) = answer.pointer("/answer/offer/id") {
            break id.clone();
        }
        assert!(answer.to_string().contains("packing"), "{answer}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let fetch = serde_json::json!({"type": "moveFetch", "id": id, "part": "bundle", "offset": 0});
    let theirs = send_as(&other.mesh, mac, fetch.clone()).await;
    assert!(theirs.to_string().contains("notFound"), "{theirs}");
    let own = send_as(&server.mesh, mac, fetch.clone()).await;
    assert_eq!(own["type"], "chunk", "{own}");

    // Taking the permission back ends a download that is under way.
    mac.core
        .set_device_access(&server.id(), false, None)
        .await
        .unwrap();
    for _ in 0..2 {
        let after = send_as(&server.mesh, mac, fetch.clone()).await;
        assert_ne!(after["type"], "chunk", "{after}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_address_made_to_run_a_command_reaches_no_git() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let project = project(mac, &[server]).await;
    let id: ProjectId = project.parse().unwrap();
    let folder = server.folder("site");
    server.use_folder(&project, &folder).await;
    let mark = server.dir.path().join("pwned");
    for address in [
        format!("ext::sh -c touch% {}", mark.display()),
        format!("--upload-pack=touch {}", mark.display()),
        format!("ssh://-oProxyCommand=touch%20{}/x", mark.display()),
        format!("file://{}", mac.dir.path().display()),
    ] {
        let code = ProjectCode {
            address: Some(address.clone()),
            on: Some(mac.id()),
        };
        server
            .core
            .store()
            .write(move |ctx| {
                ctx.set_project_storage(id, &StorageMode::Git)?;
                ctx.set_project_code(id, &code)
            })
            .await
            .unwrap();
        server.core.set_up_project(&project).await.unwrap();
        let problem = server.reaches(&project, SetupState::WaitingForDevice).await;
        assert!(!problem.contains(&address));
    }
    assert!(!mark.exists() && untouched(&folder));
    assert!(server.log().is_empty(), "no git command ran");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_ends_when_its_device_may_no_longer_use_this_one() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, _, web) = git_project(mac, &[server], true).await;
    let web = web.unwrap();
    web.set(Access::Refused);
    // It has no code to give either.
    let away = mac.folder("away");
    mac.use_folder(&project, &away).await;
    let there = mac.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    // The Mac says it once more after it let the server have the code.
    let read = || mac.core.store().read(aitvaras_store::project_code::asks);
    eventually(|| read().unwrap().is_empty()).await;
    server.reaches(&project, SetupState::NeedsSignIn).await;
    server
        .core
        .set_device_access(&mac.id(), false, None)
        .await
        .unwrap();
    web.set(Access::Open);
    // A try that had begun already puts nothing down either.
    server.reaches(&project, SetupState::FolderEmpty).await;
    let folder = server.dir.path().join("home/Aitvaras/Projects/Site");
    eventually(|| untouched(&folder)).await;
    assert_eq!(
        server.setup(&project).unwrap().state,
        SetupState::FolderEmpty
    );
}

/// Server, Mac and Phone; the Mac lets only the Phone use it.
async fn mac_shut_to_server(net: &MemoryNetwork) -> Vec<Peer> {
    let peers = group(net, &["Server", "Mac", "Phone"]).await;
    peers[1]
        .core
        .set_device_access(&peers[0].id(), false, None)
        .await
        .unwrap();
    later(&peers);
    peers
}

/// Time goes on for everybody.
fn later(peers: &[Peer]) {
    for peer in peers {
        peer.clock.advance_ms(1000);
    }
}

async fn refused_code(from: &Peer, at: &Peer, project: &str) -> bool {
    let ask = serde_json::json!({"type": "codeWanted", "project": project});
    let answer = send_as(&from.mesh, at, ask).await;
    answer.to_string().contains("notAllowed")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_put_on_a_device_from_a_third_one_gets_its_code_until_it_is_taken_away() {
    let net = MemoryNetwork::new();
    let peers = mac_shut_to_server(&net).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server, phone], false).await;
    let there = phone.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(!refused_code(server, mac, &project).await);

    there.set_project_folder(&project, None).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !refused_code(server, mac, &project).await {
        assert!(tokio::time::Instant::now() < deadline, "still shared");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// What the user just did still counts as that when the device that has to
/// hear it was away for a moment: one it shut out before gets the code.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_put_on_a_device_reaches_one_that_was_away_for_a_moment() {
    let net = MemoryNetwork::new();
    let peers = mac_shut_to_server(&net).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server, phone], false).await;
    net.set_online(mac.mesh.local_id(), false);
    let there = phone.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    let left = || {
        let read = phone.core.store().read(aitvaras_store::project_code::asks);
        read.unwrap()
            .iter()
            .filter(|(_, ask)| ask.device == mac.id())
            .count()
    };
    assert!(left() > 0);
    back_online(&net, mac, &[server, phone]).await;
    eventually(|| left() == 0).await;
    assert!(!refused_code(server, mac, &project).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_taken_away_again_is_never_shared_by_a_device_that_was_off() {
    let net = MemoryNetwork::new();
    let peers = mac_shut_to_server(&net).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server, phone], false).await;
    net.set_online(mac.mesh.local_id(), false);
    let there = phone.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    there.set_project_folder(&project, None).await.unwrap();
    let left = |peer: &Peer| {
        let read = peer.core.store().read(aitvaras_store::project_code::asks);
        read.unwrap()
            .iter()
            .filter(|(_, ask)| ask.device == mac.id())
            .count()
    };
    assert!(left(phone) > 0);
    back_online(&net, mac, &[server, phone]).await;
    eventually(|| left(phone) == 0).await;
    assert!(refused_code(server, mac, &project).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn taking_a_permission_away_ends_what_was_shared_too() {
    let net = MemoryNetwork::new();
    let peers = mac_shut_to_server(&net).await;
    let [server, mac, _] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server], false).await;
    let there = mac.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(!refused_code(server, mac, &project).await);
    mac.core
        .set_device_access(&server.id(), false, None)
        .await
        .unwrap();
    assert!(refused_code(server, mac, &project).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_download_puts_nothing_down_once_its_device_lost_its_permission() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, _, web) = git_project(mac, &[server], true).await;
    let web = web.unwrap();
    web.set(Access::Slow);
    let there = mac.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    eventually(|| web.requests().iter().any(|path| path.contains("/objects/"))).await;
    server
        .core
        .set_device_access(&mac.id(), false, None)
        .await
        .unwrap();
    // At once, although the git server still holds everything back.
    eventually(|| web.held() == 0).await;
    eventually(|| server.log().iter().any(|entry| entry.contains("Failed"))).await;
    assert!(untouched(
        &server.dir.path().join("home/Aitvaras/Projects/Site")
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_chat_is_told_to_send_again_and_a_move_waits_for_the_download() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, _, web) = git_project(mac, &[server], true).await;
    let web = web.unwrap();
    server.use_folder(&project, &server.folder("one")).await;
    server.reaches(&project, SetupState::Ready).await;
    let chat = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Fix it")
        .await
        .unwrap();
    server.launcher.latest().await;
    eventually(|| status(server, &chat).0 == chats::ChatStatus::Running).await;
    server.core.stop_chat(&chat).await.unwrap();
    eventually(|| status(server, &chat).0 == chats::ChatStatus::Stopped).await;

    web.set(Access::Slow);
    server.use_folder(&project, &server.folder("two")).await;
    let refused = server.core.send_message(&chat, "Go on").await;
    assert!(
        matches!(&refused, Err(CoreError::Invalid { message })
            if message.contains("Send it again") && !message.contains("by itself")),
        "{refused:?}"
    );
    assert_eq!(status(server, &chat).1, 0);

    let moving = mac
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Tidy up")
        .await
        .unwrap();
    let agent = mac.launcher.latest().await;
    eventually(|| !agent.sent().is_empty()).await;
    agent.end_turn();
    eventually(|| status(mac, &moving).0 == chats::ChatStatus::Idle).await;
    let refused = mac
        .core
        .move_chat(
            &moving,
            &server.id(),
            aitvaras_viewmodels::MoveOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("being downloaded"),
        "{refused}"
    );
    web.set(Access::Open);
    server.reaches(&project, SetupState::Ready).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repository_without_a_commit_says_so_instead_of_asking_to_open_the_app() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let project = project(mac, &[server]).await;
    let site = mac.folder("site");
    git(&site, &["init", "-q"]);
    std::fs::write(site.join("a.txt"), "a").unwrap();
    mac.use_folder(&project, &site).await;
    mac.core
        .set_project_storage(&project, ProjectStorage::Git)
        .await
        .unwrap();
    eventually(|| server.settings(&project).unwrap().code.on.is_some()).await;
    server.use_folder(&project, &server.folder("site")).await;
    let problem = server.reaches(&project, SetupState::WaitingForDevice).await;
    assert!(problem.contains("commit"), "{problem}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_word_that_arrives_late_shares_nothing_again() {
    let net = MemoryNetwork::new();
    let peers = mac_shut_to_server(&net).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server, phone], false).await;
    let left = |peer: &Peer| {
        let read = peer.core.store().read(aitvaras_store::project_code::asks);
        read.unwrap().len()
    };
    net.set_online(mac.mesh.local_id(), false);
    let there = phone.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    net.set_online(phone.mesh.local_id(), false);
    // It sleeps for a while, maybe before it could tell anybody.
    phone.clock.advance_ms(60_000);
    later(&peers);
    back_online(&net, mac, &[server]).await;
    let there = mac.core.on(&server.id()).unwrap();
    there.set_project_folder(&project, None).await.unwrap();
    back_online(&net, phone, &[mac, server]).await;
    back_online(&net, mac, &[phone, server]).await;
    eventually(|| left(phone) == 0 && left(mac) == 0).await;
    assert!(refused_code(server, mac, &project).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_doesnt_answer_loses_its_permission_all_the_same() {
    let net = MemoryNetwork::new();
    let peers = mac_shut_to_server(&net).await;
    let [server, mac, _] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server], false).await;
    let there = mac.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    net.set_online(server.mesh.local_id(), false);
    there.set_project_folder(&project, None).await.unwrap_err();
    back_online(&net, server, &[mac]).await;
    assert!(refused_code(server, mac, &project).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_waits_for_the_chat_in_the_folder_and_its_agent_starts_again_there() {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, "Server").await;
    let project = server.core.create_project("Site").await.unwrap().id;
    let id: ProjectId = project.parse().unwrap();
    let folder = server.folder("site");
    server.use_folder(&project, &folder).await;
    server
        .core
        .set_project_storage(&project, ProjectStorage::Git)
        .await
        .unwrap();
    // Nobody has files yet, so a chat may begin the project here.
    let chat = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Plan it")
        .await
        .unwrap();
    let agent = server.launcher.latest().await;
    eventually(|| !agent.sent().is_empty()).await;

    // Then the word arrives that there is code.
    let maker = tempfile::tempdir().unwrap();
    let web = FakeGitServer::start(&checkout_in(maker.path())).await;
    let code = ProjectCode {
        address: Some(web.address()),
        on: None,
    };
    server
        .core
        .store()
        .write(move |ctx| ctx.set_project_code(id, &code))
        .await
        .unwrap();
    server.core.set_up_project(&project).await.unwrap();
    let busy = |peer: &Peer| peer.setup(&project).unwrap().problem;
    eventually(|| busy(&server).contains("still working")).await;
    assert!(!has_code(&folder));
    let launched = server.launcher.launched();
    agent.end_turn();
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&folder));
    eventually(|| status(&server, &chat).0 == chats::ChatStatus::Idle).await;
    server.core.send_message(&chat, "Go on").await.unwrap();
    eventually(|| server.launcher.launched() > launched).await;
}

/// Waits until everything a device had to say is said.
async fn told(peer: &Peer) {
    let read = || peer.core.store().read(aitvaras_store::project_code::asks);
    eventually(|| read().unwrap().is_empty()).await;
}

/// Clocks differ between devices, so no clock decides who said it last.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn taking_a_project_away_counts_whatever_the_clocks_say() {
    for ahead in [1, 2] {
        let net = MemoryNetwork::new();
        let peers = mac_shut_to_server(&net).await;
        let [server, mac, phone] = peers.as_slice() else {
            panic!()
        };
        let (project, _, _) = git_project(mac, &[server, phone], false).await;
        peers[ahead].clock.advance_ms(90_000);
        let there = mac.core.on(&server.id()).unwrap();
        there.create_project_folder(&project).await.unwrap();
        server.reaches(&project, SetupState::Ready).await;
        assert!(!refused_code(server, mac, &project).await);
        later(&peers);
        let there = phone.core.on(&server.id()).unwrap();
        there.set_project_folder(&project, None).await.unwrap();
        told(phone).await;
        assert!(refused_code(server, mac, &project).await, "still shared");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_word_shares_nothing_after_the_permission_was_taken_away() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Phone"]).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server, phone], false).await;
    net.set_online(mac.mesh.local_id(), false);
    let there = phone.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    net.set_online(phone.mesh.local_id(), false);
    // It sleeps for a while, maybe before it could tell anybody.
    phone.clock.advance_ms(60_000);
    back_online(&net, mac, &[server]).await;
    mac.core
        .set_device_access(&server.id(), false, None)
        .await
        .unwrap();
    back_online(&net, phone, &[mac, server]).await;
    back_online(&net, mac, &[phone, server]).await;
    told(phone).await;
    assert!(refused_code(server, mac, &project).await);

    // Letting it use the Mac and ending that again leaves no trace either.
    mac.core
        .set_device_access(&server.id(), true, None)
        .await
        .unwrap();
    assert!(!refused_code(server, mac, &project).await);
    mac.core
        .set_device_access(&server.id(), false, None)
        .await
        .unwrap();
    assert!(refused_code(server, mac, &project).await);

    // The user puts it there again, now: that counts.
    there.set_up_project(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(!refused_code(server, mac, &project).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn code_that_arrived_waits_for_a_chat_that_began_meanwhile() {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, "Server").await;
    let project = server.core.create_project("Site").await.unwrap().id;
    let id: ProjectId = project.parse().unwrap();
    let folder = server.folder("site");
    server.use_folder(&project, &folder).await;
    server
        .core
        .set_project_storage(&project, ProjectStorage::Git)
        .await
        .unwrap();
    let chat = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Plan it")
        .await
        .unwrap();
    let agent = server.launcher.latest().await;
    eventually(|| !agent.sent().is_empty()).await;
    agent.end_turn();
    eventually(|| status(&server, &chat).0 == chats::ChatStatus::Idle).await;

    let maker = tempfile::tempdir().unwrap();
    let web = FakeGitServer::start(&checkout_in(maker.path())).await;
    web.set(Access::Slow);
    let code = ProjectCode {
        address: Some(web.address()),
        on: None,
    };
    let set = |status| {
        let chat: ChatId = chat.parse().unwrap();
        server
            .core
            .store()
            .write(move |ctx| chats::set_status(ctx, chat, status, None))
    };
    server
        .core
        .store()
        .write(move |ctx| ctx.set_project_code(id, &code))
        .await
        .unwrap();
    server.core.set_up_project(&project).await.unwrap();
    eventually(|| web.requests().iter().any(|path| path.contains("/objects/"))).await;
    // Its agent goes on by itself.
    set(chats::ChatStatus::Running).await.unwrap();
    web.set(Access::Open);
    let beside = folder
        .parent()
        .unwrap()
        .join(format!(".aitvaras-download-{}", id.0));
    eventually(|| has_code(&beside)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!folder.join(".git").exists());
    set(chats::ChatStatus::Idle).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&folder));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_for_general_gives_no_permission_back() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Phone"]).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server, phone], false).await;
    net.set_online(mac.mesh.local_id(), false);
    let there = phone.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    net.set_online(phone.mesh.local_id(), false);
    // It sleeps for a while, maybe before it could tell anybody.
    phone.clock.advance_ms(60_000);
    back_online(&net, mac, &[server]).await;
    mac.core
        .set_device_access(&server.id(), false, None)
        .await
        .unwrap();
    assert!(refused_code(server, mac, &project).await);
    {
        let general = ProjectId::GENERAL.to_string();
        let folder = server.folder("general").to_string_lossy().into_owned();
        mac.core
            .on(&server.id())
            .unwrap()
            .set_project_folder(&general, Some(folder))
            .await
            .unwrap();
    }
    back_online(&net, phone, &[mac, server]).await;
    back_online(&net, mac, &[phone, server]).await;
    told(phone).await;
    assert!(refused_code(server, mac, &project).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_heard_it_was_taken_away_shares_it_nowhere_else() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Phone", "Tablet"]).await;
    let [server, mac, phone, tablet] = peers.as_slice() else {
        panic!()
    };
    mac.core
        .set_device_access(&server.id(), false, None)
        .await
        .unwrap();
    // As if the server had never been allowed.
    let id = server.id();
    mac.core
        .store()
        .write(move |ctx| {
            let sql = "DELETE FROM project_code_barred WHERE device = ?1";
            ctx.conn().execute(sql, [&id])?;
            Ok(())
        })
        .await
        .unwrap();
    let (project, _, _) = git_project(mac, &[server, phone, tablet], false).await;
    let p: ProjectId = project.parse().unwrap();
    assert!(refused_code(server, mac, &project).await);
    net.set_online(mac.mesh.local_id(), false);
    phone
        .core
        .on(&server.id())
        .unwrap()
        .create_project_folder(&project)
        .await
        .unwrap();
    // The phone tries the Mac and fails, before the tablet says otherwise.
    let waits = |peer: &Peer| {
        let read = peer.core.store().read(aitvaras_store::project_code::asks);
        let mut asks = read.unwrap().into_iter();
        asks.any(|(_, ask)| ask.device == mac.id())
    };
    assert!(waits(phone));
    tokio::time::sleep(Duration::from_millis(500)).await;
    tablet
        .core
        .on(&server.id())
        .unwrap()
        .set_project_folder(&project, None)
        .await
        .unwrap();
    let sid = server.id();
    eventually(|| {
        !phone
            .core
            .store()
            .read(|c| aitvaras_store::project_code::is_shared(c, p, &sid))
            .unwrap()
    })
    .await;
    phone.clock.advance_ms(60_000);
    net.set_online(tablet.mesh.local_id(), false);
    back_online(&net, mac, &[server, phone]).await;
    eventually(|| !waits(phone)).await;
    assert!(refused_code(server, mac, &project).await);
}

/// Asking for access gives nothing, the yes lets the code come, and its
/// end stops the download that is running.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_starts_with_the_yes_to_a_request_and_stops_with_its_end() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    server
        .core
        .set_device_access(&mac.id(), false, None)
        .await
        .unwrap();
    let (project, _, web) = git_project(mac, &[server], true).await;
    let web = web.unwrap();
    web.set(Access::Slow);
    let there = mac.core.on(&server.id()).unwrap();
    there.ask_access().await.unwrap();
    let id = mac.id();
    let ask = server
        .core
        .store()
        .read(|conn| aitvaras_store::access::ask(conn, &id, server.core.store().now_ms()));
    let Some(aitvaras_store::access::Ask::Waits { asked_ms }) = ask.unwrap() else {
        panic!("no request waits")
    };

    let site = server.dir.path().join("home/Aitvaras/Projects/Site");
    assert!(there.create_project_folder(&project).await.is_err());
    assert!(there.set_up_project(&project).await.is_err());
    assert!(refused_code(mac, server, &project).await);
    assert!(!site.exists());
    assert!(web.requests().is_empty(), "{:?}", web.requests());

    server
        .core
        .change_access(&mac.id(), true, Some(asked_ms), None)
        .await
        .unwrap();
    there.create_project_folder(&project).await.unwrap();
    eventually(|| web.held() > 0).await;
    server
        .core
        .set_device_access(&mac.id(), false, None)
        .await
        .unwrap();
    eventually(|| web.held() == 0).await;
    eventually(|| untouched(&site)).await;
}

// MARK: Only on one device (projects.md, "Copying the files to the one device")

/// A project whose files are on the Mac and which is to live on the server.
/// The Mac's folder has a commit, an ignored `.env`, unfinished work, a
/// program, a link out of the folder and a hook.
async fn project_for_server(mac: &Peer, server: &Peer) -> (String, PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let project = project(mac, &[server]).await;
    let site = checkout(mac);
    std::fs::create_dir_all(site.join("tools/deep")).unwrap();
    std::fs::write(site.join("tools/deep/run.sh"), "#!/bin/sh\n").unwrap();
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(site.join("tools/deep/run.sh"), run.clone()).unwrap();
    std::os::unix::fs::symlink(mac.dir.path(), site.join("out")).unwrap();
    let hook = site.join(".git/hooks/post-checkout");
    let ran = mac.dir.path().join("hook-ran");
    std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", ran.display())).unwrap();
    std::fs::set_permissions(&hook, run).unwrap();
    git(&site, &["config", "core.fsmonitor", "touch hook-ran"]);
    mac.use_folder(&project, &site).await;
    eventually(|| server.settings(&project).unwrap().code.on == Some(mac.id())).await;
    let only = ProjectStorage::OneDevice {
        device: server.id(),
    };
    mac.core.set_project_storage(&project, only).await.unwrap();
    let there = StorageMode::OneDevice {
        device: server.id(),
    };
    eventually(|| server.settings(&project).unwrap().storage == there).await;
    let folder = server.folder("site");
    server.use_folder(&project, &folder).await;
    (project, site, folder)
}

fn files_wanted(project: &str) -> serde_json::Value {
    serde_json::json!({"type": "filesWanted", "project": project, "again": false})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_that_is_to_live_on_one_device_gets_its_files_there_when_asked() {
    use std::os::unix::fs::PermissionsExt;
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, site, folder) = project_for_server(mac, server).await;
    // Nothing comes by itself: the row says where the files are.
    let problem = server.reaches(&project, SetupState::FolderEmpty).await;
    assert!(problem.contains("Mac"), "{problem}");
    assert!(untouched(&folder));
    assert!(server.log().is_empty() && mac.log().is_empty());

    server.core.set_up_project(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&folder));
    // What git leaves out comes too, and the work that isn't committed.
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    assert_eq!(read(".env"), "KEY=s3cret");
    assert_eq!(read("draft.html"), "not yet");
    let program = folder.join("tools/deep/run.sh").metadata().unwrap();
    assert_ne!(program.permissions().mode() & 0o100, 0);
    let time = |at: &Path| at.metadata().unwrap().modified().unwrap();
    let whole_seconds =
        |at: std::time::SystemTime| at.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert_eq!(
        whole_seconds(time(&folder.join("index.html"))),
        whole_seconds(time(&site.join("index.html")))
    );
    // The history is there, and the work is as unfinished as it was.
    let head = |at: &Path| git(at, &["rev-parse", "HEAD"]);
    assert_eq!(head(&folder), head(&site));
    assert_eq!(
        git(&folder, &["status", "--porcelain"]).trim(),
        "?? draft.html\n?? tools/"
    );
    // Links, hooks and git's settings stay behind, and no hook ran.
    assert!(folder.join("out").symlink_metadata().is_err());
    assert!(!folder.join(".git/hooks/post-checkout").exists());
    assert!(!read(".git/config").contains("fsmonitor"));
    assert!(!mac.dir.path().join("hook-ran").exists());
    assert!(!server.dir.path().join("hook-ran").exists() && !folder.join("hook-ran").exists());
    // The files on the Mac stay, and both devices logged it.
    assert!(has_code(&site));
    let (got, gave) = (server.log().join("\n"), mac.log().join("\n"));
    assert!(got.contains("project.copy_files"), "{got}");
    assert!(gave.contains("project.send_files"), "{gave}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_without_a_repository_come_as_they_are_and_a_chat_waits_for_them() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let project = project(mac, &[server]).await;
    let notes = mac.folder("notes");
    std::fs::create_dir_all(notes.join("a/b")).unwrap();
    std::fs::write(notes.join("a/b/c.md"), "deep").unwrap();
    std::fs::write(notes.join(".hidden"), "too").unwrap();
    mac.use_folder(&project, &notes).await;
    eventually(|| server.settings(&project).unwrap().code.on == Some(mac.id())).await;
    let only = ProjectStorage::OneDevice {
        device: server.id(),
    };
    mac.core.set_project_storage(&project, only).await.unwrap();
    let there = StorageMode::OneDevice {
        device: server.id(),
    };
    eventually(|| server.settings(&project).unwrap().storage == there).await;
    let folder = server.folder("notes");
    server.use_folder(&project, &folder).await;
    server.reaches(&project, SetupState::FolderEmpty).await;
    // A chat doesn't begin the copy: it says where the files are.
    let chat = server
        .core
        .start_chat(&project, ChatAgent::ClaudeCode, "Go")
        .await;
    let Err(CoreError::Invalid { message }) = chat else {
        panic!("{chat:?}")
    };
    assert!(message.contains("files are on Mac"), "{message}");
    assert!(untouched(&folder));

    // From the Mac, which may use the server.
    let there = mac.core.on(&server.id()).unwrap();
    there.set_up_project(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    assert_eq!(
        (read("a/b/c.md"), read(".hidden")),
        ("deep".into(), "too".into())
    );
    assert!(!folder.join(".git").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn all_files_go_only_to_the_device_the_project_is_to_live_on_while_it_may_have_them() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Box"]).await;
    let [server, mac, other] = peers.as_slice() else {
        panic!()
    };
    let (project, _, folder) = project_for_server(mac, server).await;
    let refused = |answer: &serde_json::Value| answer.to_string().contains("notAllowed");
    // Another device may use the Mac, but the project isn't to live on it.
    let answer = send_as(&other.mesh, mac, files_wanted(&project)).await;
    assert!(refused(&answer), "{answer}");
    let unknown = files_wanted(&uuid::Uuid::nil().to_string());
    assert_eq!(send_as(&other.mesh, mac, unknown).await, answer);

    // The server may no longer use the Mac, and nobody put the project there
    // from the Mac.
    mac.core
        .set_device_access(&server.id(), false, None)
        .await
        .unwrap();
    let answer = send_as(&server.mesh, mac, files_wanted(&project)).await;
    assert!(refused(&answer), "{answer}");
    server.core.set_up_project(&project).await.unwrap();
    let problem = server.reaches(&project, SetupState::Failed).await;
    assert!(problem.contains("doesn't give"), "{problem}");
    assert!(untouched(&folder));
    assert!(mac.log().is_empty());

    // Allowed again, it gets an offer, whose pieces end with the setting.
    mac.core
        .set_device_access(&server.id(), true, None)
        .await
        .unwrap();
    let offer = loop {
        let answer = send_as(&server.mesh, mac, files_wanted(&project)).await;
        if answer["answer"]["files"] == "ready" {
            break answer["answer"]["offer"]["id"].as_str().unwrap().to_owned();
        }
        assert_eq!(answer["answer"]["files"], "packing", "{answer}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let piece = serde_json::json!({
        "type": "moveFetch", "id": offer, "part": "attachments", "offset": 0,
    });
    let answer = send_as(&server.mesh, mac, piece.clone()).await;
    assert_eq!(answer["type"], "chunk", "{answer}");
    // Not for another device, whatever it may do.
    let answer = send_as(&other.mesh, mac, piece.clone()).await;
    assert_ne!(answer["type"], "chunk", "{answer}");
    mac.core
        .set_project_storage(&project, ProjectStorage::LinkedFolder)
        .await
        .unwrap();
    let answer = send_as(&server.mesh, mac, piece).await;
    assert!(refused(&answer), "{answer}");
    let answer = send_as(&server.mesh, mac, files_wanted(&project)).await;
    assert!(refused(&answer), "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_changes_meanwhile_ends_the_copy_which_works_when_tried_again() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, site, folder) = project_for_server(mac, server).await;
    // The Mac lists its files for the server, and then one changes.
    loop {
        let answer = send_as(&server.mesh, mac, files_wanted(&project)).await;
        if answer["answer"]["files"] == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    std::fs::write(site.join("draft.html"), "changed, and longer").unwrap();
    let asks = serde_json::json!({"type": "filesWanted", "project": project, "again": false});
    let stale = send_as(&server.mesh, mac, asks).await["answer"]["offer"].clone();
    let list = stale["list"].clone();
    // Fetched by hand as the old list says, the file doesn't fit it.
    let names = send_as(
        &server.mesh,
        mac,
        serde_json::json!({
            "type": "moveFetch", "id": stale["id"], "part": "attachments", "offset": 0,
        }),
    )
    .await;
    assert_eq!(names["total"], list["bytes"], "{names}");
    use base64::Engine as _;
    let names = base64::engine::general_purpose::STANDARD
        .decode(names["data"].as_str().unwrap())
        .unwrap();
    let names: Vec<serde_json::Value> = serde_json::from_slice(&names).unwrap();
    let draft = names.iter().position(|file| file["path"] == "draft.html");
    let piece = serde_json::json!({
        "type": "moveFetch", "id": stale["id"],
        "part": {"attachmentFile": draft.unwrap()}, "offset": 0,
    });
    let answer = send_as(&server.mesh, mac, piece).await;
    assert!(answer.to_string().contains("changed"), "{answer}");
    // Asked for by the user, the Mac lists anew and everything arrives.
    server.core.set_up_project(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    let draft = std::fs::read_to_string(folder.join("draft.html")).unwrap();
    assert_eq!(draft, "changed, and longer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_waits_for_the_device_with_the_files_and_never_becomes_a_download() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, site, folder) = project_for_server(mac, server).await;
    let web = FakeGitServer::start(&site).await;
    git(
        &site,
        &[
            "remote",
            "add",
            "origin",
            &web.address_with("alex", "s3cret"),
        ],
    );
    net.set_online(mac.mesh.local_id(), false);
    server.core.set_up_project(&project).await.unwrap();
    let problem = server.reaches(&project, SetupState::WaitingForDevice).await;
    assert!(problem.contains("Mac"), "{problem}");

    // While it waits, the project becomes a git one by sync, with an address
    // that works: the copy the user asked for is no download.
    let server_id: ProjectId = project.parse().unwrap();
    let address = web.address();
    server
        .core
        .store()
        .write(move |ctx| {
            ctx.set_project_storage(server_id, &StorageMode::Git)?;
            ctx.set_project_code(
                server_id,
                &ProjectCode {
                    address: Some(address),
                    on: None,
                },
            )
        })
        .await
        .unwrap();
    server.reaches(&project, SetupState::FolderEmpty).await;
    later(&peers);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(untouched(&folder));
    assert!(server.log().is_empty(), "{:?}", server.log());
}

/// A copy that was asked for goes on after the device started again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_that_waits_goes_on_after_a_restart() {
    let net = MemoryNetwork::new();
    let mut peers = group(&net, &["Server", "Mac"]).await;
    let (project, _, folder) = project_for_server(&peers[1], &peers[0]).await;
    net.set_online(peers[1].mesh.local_id(), false);
    peers[0].core.set_up_project(&project).await.unwrap();
    peers[0]
        .reaches(&project, SetupState::WaitingForDevice)
        .await;

    let server = peers.remove(0).restart(&net).await;
    let mac = &peers[0];
    back_online(&net, mac, &[&server]).await;
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&folder));
}

/// What the Mac's user said about who gets every file ends when the setting
/// changes on any device, also when both changes arrive together.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_yes_to_every_file_ends_when_another_device_changes_the_setting() {
    let net = MemoryNetwork::new();
    let peers = mac_shut_to_server(&net).await;
    let [server, mac, phone] = peers.as_slice() else {
        panic!()
    };
    let project = project(mac, &[server, phone]).await;
    mac.use_folder(&project, &checkout(mac)).await;
    let only = ProjectStorage::OneDevice {
        device: server.id(),
    };
    let its = || StorageMode::OneDevice {
        device: server.id(),
    };
    mac.core.set_project_storage(&project, only).await.unwrap();
    let answer = send_as(&server.mesh, mac, files_wanted(&project)).await;
    assert!(!answer.to_string().contains("notAllowed"), "{answer}");
    eventually(|| phone.settings(&project).unwrap().storage == its()).await;
    eventually(|| server.settings(&project).unwrap().storage == its()).await;

    // While the Mac is away, the phone takes it back and the server writes
    // itself in again.
    net.set_online(mac.mesh.local_id(), false);
    phone
        .core
        .set_project_storage(&project, ProjectStorage::LinkedFolder)
        .await
        .unwrap();
    eventually(|| server.settings(&project).unwrap().storage == StorageMode::LinkedFolder).await;
    later(&peers);
    let id: ProjectId = project.parse().unwrap();
    let theirs = its();
    server
        .core
        .store()
        .write(move |ctx| ctx.set_project_storage(id, &theirs))
        .await
        .unwrap();
    // Written last, so the Mac has both changes once it has this.
    server
        .core
        .set_project_instructions(&project, "after")
        .await
        .unwrap();
    back_online(&net, mac, &[server, phone]).await;
    eventually(|| mac.settings(&project).unwrap().instructions == "after").await;
    assert_eq!(mac.settings(&project).unwrap().storage, its());
    let answer = send_as(&server.mesh, mac, files_wanted(&project)).await;
    assert!(answer.to_string().contains("notAllowed"), "{answer}");
}

/// A folder with other files, chosen by mistake, doesn't make the device
/// the one that has the project's files.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wrong_folder_chosen_first_keeps_the_copy_on_offer() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, _, folder) = project_for_server(mac, server).await;
    let wrong = server.folder("wrong");
    std::fs::write(wrong.join("other.txt"), "something else").unwrap();
    server.use_folder(&project, &wrong).await;
    server.reaches(&project, SetupState::Ready).await;
    server.use_folder(&project, &folder).await;
    let problem = server.reaches(&project, SetupState::FolderEmpty).await;
    assert!(problem.contains("Mac"), "{problem}");
    server.core.set_up_project(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    assert!(has_code(&folder));
}

/// A device that was only given a project's code writes into the synced
/// settings that the project is to live on it: the device with the files
/// decides, and nobody said so there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_got_the_code_cant_make_itself_the_one_that_gets_every_file() {
    let net = MemoryNetwork::new();
    let peers = mac_shut_to_server(&net).await;
    let [server, mac, _] = peers.as_slice() else {
        panic!()
    };
    let (project, _, _) = git_project(mac, &[server], false).await;
    let there = mac.core.on(&server.id()).unwrap();
    there.create_project_folder(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    let folder = server.dir.path().join("home/Aitvaras/Projects/Site");
    assert!(!folder.join(".env").exists());

    let only = || ProjectStorage::OneDevice {
        device: server.id(),
    };
    let its = || StorageMode::OneDevice {
        device: server.id(),
    };
    server
        .core
        .set_project_storage(&project, only())
        .await
        .unwrap();
    eventually(|| mac.settings(&project).unwrap().storage == its()).await;
    let answer = send_as(&server.mesh, mac, files_wanted(&project)).await;
    assert!(answer.to_string().contains("notAllowed"), "{answer}");

    // Said on the Mac, it counts, until the Mac's user says something else.
    mac.core
        .set_project_storage(&project, only())
        .await
        .unwrap();
    let answer = send_as(&server.mesh, mac, files_wanted(&project)).await;
    assert!(!answer.to_string().contains("notAllowed"), "{answer}");
    mac.core
        .set_project_storage(&project, ProjectStorage::Git)
        .await
        .unwrap();
    eventually(|| server.settings(&project).unwrap().storage == StorageMode::Git).await;
    let id: ProjectId = project.parse().unwrap();
    let theirs = its();
    server
        .core
        .store()
        .write(move |ctx| ctx.set_project_storage(id, &theirs))
        .await
        .unwrap();
    eventually(|| mac.settings(&project).unwrap().storage == its()).await;
    let answer = send_as(&server.mesh, mac, files_wanted(&project)).await;
    assert!(answer.to_string().contains("notAllowed"), "{answer}");
}

/// The files come from the device the project lived on last, not from the
/// one that had them first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_that_moves_on_takes_the_files_of_the_device_it_lived_on() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Box"]).await;
    let [server, mac, other] = peers.as_slice() else {
        panic!()
    };
    let (project, _, folder) = project_for_server(mac, server).await;
    server.core.set_up_project(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    std::fs::write(folder.join("index.html"), "weeks of work").unwrap();

    let only = ProjectStorage::OneDevice { device: other.id() };
    server
        .core
        .set_project_storage(&project, only)
        .await
        .unwrap();
    let there = StorageMode::OneDevice { device: other.id() };
    eventually(|| other.settings(&project).unwrap().storage == there).await;
    let new = other.folder("site");
    other.use_folder(&project, &new).await;
    other.reaches(&project, SetupState::FolderEmpty).await;
    eventually(|| {
        let setup = other.setup(&project);
        setup.is_some_and(|setup| setup.problem.contains("Server"))
    })
    .await;
    other.core.set_up_project(&project).await.unwrap();
    other.reaches(&project, SetupState::Ready).await;
    let index = std::fs::read_to_string(new.join("index.html")).unwrap();
    assert_eq!(index, "weeks of work");
}

/// What can't be copied is said, with the file's name; a tracked link comes
/// back from the history, and a file only its owner reads stays that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_says_which_file_cant_be_read_and_keeps_tracked_links_and_private_files() {
    use std::os::unix::fs::PermissionsExt;
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, site, folder) = project_for_server(mac, server).await;
    // This test's own git would run it.
    git(&site, &["config", "--unset", "core.fsmonitor"]);
    std::os::unix::fs::symlink("index.html", site.join("home.html")).unwrap();
    git(&site, &["add", "home.html"]);
    git(&site, &["commit", "-q", "-m", "A link"]);
    let mode =
        |at: &Path, mode| std::fs::set_permissions(at, std::fs::Permissions::from_mode(mode));
    mode(&site.join(".env"), 0o600).unwrap();
    std::fs::write(site.join("locked.txt"), "no").unwrap();
    mode(&site.join("locked.txt"), 0o000).unwrap();

    server.core.set_up_project(&project).await.unwrap();
    let problem = server.reaches(&project, SetupState::Failed).await;
    assert!(problem.contains("locked.txt"), "{problem}");
    assert!(untouched(&folder));

    mode(&site.join("locked.txt"), 0o644).unwrap();
    server.core.set_up_project(&project).await.unwrap();
    server.reaches(&project, SetupState::Ready).await;
    let link = std::fs::read_link(folder.join("home.html")).unwrap();
    assert_eq!(link, Path::new("index.html"));
    assert_eq!(
        git(&folder, &["status", "--porcelain"]).trim(),
        "?? draft.html\n?? locked.txt\n?? tools/"
    );
    let env = folder.join(".env").metadata().unwrap().permissions().mode();
    assert_eq!(env & 0o077, 0, "{env:o}");
}

/// The device that asked for the copy loses its permission while the files
/// are on their way: nothing is put down.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_copy_puts_nothing_down_once_its_device_lost_its_permission() {
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac"]).await;
    let [server, mac] = peers.as_slice() else {
        panic!()
    };
    let (project, site, folder) = project_for_server(mac, server).await;
    for file in 0..4000 {
        std::fs::write(site.join(format!("tools/deep/{file}.txt")), "x").unwrap();
    }
    let there = mac.core.on(&server.id()).unwrap();
    there.set_up_project(&project).await.unwrap();
    let arriving = || {
        let beside = folder.parent().unwrap().read_dir().unwrap();
        beside
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".aitvaras-")
            })
            .any(|entry| entry.path().join("tools/deep").is_dir())
    };
    eventually(arriving).await;
    server
        .core
        .set_device_access(&mac.id(), false, None)
        .await
        .unwrap();
    eventually(|| !arriving()).await;
    server.reaches(&project, SetupState::FolderEmpty).await;
    assert!(untouched(&folder));
    let got = server.log().join("\n");
    assert!(got.contains("Failed"), "{got}");
}

// MARK: Viewing (projects.md, "Viewing files on another device")

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_may_use_another_views_a_projects_files_there_and_nothing_else() {
    use std::os::unix::fs::PermissionsExt;
    let net = MemoryNetwork::new();
    let peers = group(&net, &["Server", "Mac", "Box"]).await;
    let [server, mac, other] = peers.as_slice() else {
        panic!()
    };
    let project = project(server, &[mac, other]).await;
    let site = checkout(server);
    std::fs::create_dir_all(site.join("docs")).unwrap();
    std::fs::write(site.join("docs/Plan.md"), "the plan").unwrap();
    std::fs::write(server.dir.path().join("private.txt"), "not yours").unwrap();
    std::os::unix::fs::symlink(server.dir.path(), site.join("out")).unwrap();
    std::os::unix::fs::symlink(server.dir.path().join("private.txt"), site.join("link.txt"))
        .unwrap();
    server.use_folder(&project, &site).await;
    let there = mac.core.on(&server.id()).unwrap();
    eventually(|| {
        mac.core
            .store()
            .read(|c| ops::project_is_live(c, project.parse().unwrap()))
            .unwrap()
    })
    .await;

    let names = |files: aitvaras_viewmodels::ProjectFiles| -> Vec<String> {
        files.entries.into_iter().map(|file| file.path).collect()
    };
    let top = there.list_project_files(&project, "", false).await.unwrap();
    assert_eq!(names(top), ["docs", "draft.html", "index.html"]);
    let all = there.list_project_files(&project, "", true).await.unwrap();
    assert_eq!(
        names(all),
        ["docs", ".env", ".gitignore", "draft.html", "index.html"]
    );
    let docs = there
        .list_project_files(&project, "docs", false)
        .await
        .unwrap();
    assert_eq!(
        (docs.entries[0].bytes, docs.entries[0].is_folder),
        (8, false)
    );

    let copy = there
        .open_project_file(&project, "docs/Plan.md")
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "the plan");
    assert!(copy.ends_with("/Plan.md"), "{copy}");
    assert_eq!(
        std::fs::metadata(&copy).unwrap().permissions().mode() & 0o222,
        0
    );
    assert!(
        copy.starts_with(&*mac.dir.path().canonicalize().unwrap().to_string_lossy())
            || copy.starts_with(&*mac.dir.path().to_string_lossy())
    );
    // The same file again is the same copy; both devices logged the first.
    assert_eq!(
        there
            .open_project_file(&project, "docs/Plan.md")
            .await
            .unwrap(),
        copy
    );
    let (gave, got) = (server.log().join("\n"), mac.log().join("\n"));
    assert_eq!(gave.matches("project.file.share").count(), 2, "{gave}");
    assert_eq!(got.matches("project.file.view").count(), 1, "{got}");

    // Nothing outside the folder, through no link, and not git's own files.
    for path in [
        "..",
        "../private.txt",
        "docs/../../private.txt",
        "/etc/hosts",
        "out",
        "out/private.txt",
        "link.txt",
        ".git",
        ".git/config",
        ".GIT/config",
        "docs/Plan.md/..",
        "",
    ] {
        let opened = there.open_project_file(&project, path).await;
        assert!(opened.is_err(), "{path}: {opened:?}");
    }
    for path in ["..", "out", ".git", "/", "docs/../.."] {
        let listed = there.list_project_files(&project, path, true).await;
        assert!(listed.is_err(), "{path}: {listed:?}");
    }
    let unknown = uuid::Uuid::nil().to_string();
    assert!(there.list_project_files(&unknown, "", false).await.is_err());

    // A lease is the device's own, and ends with its permission.
    let act = |action: serde_json::Value| serde_json::json!({"type": "action", "action": action});
    let open = act(
        serde_json::json!({"type": "openProjectFile", "project": project, "path": "index.html"}),
    );
    let lease = send_as(&mac.mesh, server, open.clone()).await;
    assert_eq!(lease["type"], "projectFile", "{lease}");
    let piece =
        act(serde_json::json!({"type": "projectFileChunk", "lease": lease["lease"], "offset": 0}));
    let answer = send_as(&other.mesh, server, piece.clone()).await;
    assert_ne!(answer["type"], "chunk", "{answer}");
    let answer = send_as(&mac.mesh, server, piece.clone()).await;
    assert_eq!(answer["type"], "chunk", "{answer}");
    // A link put in the file's place since is not followed.
    std::fs::remove_file(site.join("index.html")).unwrap();
    let outside = server.dir.path().join("private.txt");
    std::os::unix::fs::symlink(outside, site.join("index.html")).unwrap();
    let answer = send_as(&mac.mesh, server, piece.clone()).await;
    assert_ne!(answer["type"], "chunk", "{answer}");
    server
        .core
        .set_device_access(&mac.id(), false, None)
        .await
        .unwrap();
    for refused in [
        piece,
        open,
        act(
            serde_json::json!({"type": "listProjectFiles", "project": project, "path": "", "hidden": false}),
        ),
    ] {
        let answer = send_as(&mac.mesh, server, refused).await;
        assert!(answer.to_string().contains("notAllowed"), "{answer}");
    }
}
