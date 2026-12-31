//! Running suggested commands of a chat on another device (D43): a "Mac"
//! and a "phone" use a "server", and the attacks on that path fail.
#![cfg(any(target_os = "macos", target_os = "linux"))]
#![allow(clippy::unwrap_used)]

mod approving;
mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::transcript::Row;
use aitvaras_mesh::{DeviceId, DeviceIdentity, MemoryMesh, MemoryNetwork, MemorySecretStore, Mesh};
use aitvaras_model::{ActivityEntry, ChatId, ProjectId};
use aitvaras_peer::protocol::{Envelope, Request, Response};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::{activity, chats};
use aitvaras_testkit::{RecordingNotifier, SequentialIds};
use aitvaras_viewmodels::{
    AgentSource, CommandRow, CommandStart, CommandState, CommandStop, CommandsListener, Core,
    CoreConfig, CoreError, DeviceRole, MeshSetup, RemoteDevice, RunCommand, Subscription,
    TerminalInput, TerminalKey, TerminalLine, TerminalListener, TerminalPatch, WindowRequest,
};
use common::Deliveries;
use common::chat::TranscriptMirror;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug)]
struct Info;

impl PeerHost for Info {
    fn app_version(&self) -> String {
        "1.0.0".into()
    }
    fn status(&self) -> StatusReport {
        StatusReport::default()
    }
}

/// What reaches a device, and whether its answers are lost.
#[derive(Default)]
struct Wire {
    seen: Mutex<Vec<Vec<u8>>>,
    /// Requests for a command go in, their answers don't come out.
    deaf: AtomicBool,
    /// Like `deaf`, but the asking side waits for as long as this is on.
    held: AtomicBool,
}

impl Wire {
    /// The requests that contain `part`, as they came.
    fn with(&self, part: &str) -> Vec<Vec<u8>> {
        let seen = self.seen.lock().unwrap();
        let has = |body: &&Vec<u8>| String::from_utf8_lossy(body).contains(part);
        seen.iter().filter(has).cloned().collect()
    }
}

struct Peer {
    core: Arc<Core>,
    mesh: MemoryMesh,
    id: DeviceId,
    dir: tempfile::TempDir,
    wire: Arc<Wire>,
}

async fn peer(net: &MemoryNetwork, n: u64, role: DeviceRole) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.ids = Some(SequentialIds::with_prefix(n));
    config.agents = AgentSource::Disabled;
    // Never the shell files of whoever runs the tests.
    config.home = Some(dir.path().to_path_buf());
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    let key = DeviceIdentity::load_or_create(&MemorySecretStore::default()).unwrap();
    let id = key.id();
    let (mesh, mut all) = net.join_identity(key);
    let wire = Arc::new(Wire::default());
    let (forward, inbox) = tokio::sync::mpsc::channel(32);
    let seen = wire.clone();
    tokio::spawn(async move {
        while let Some(incoming) = all.recv().await {
            seen.seen.lock().unwrap().push(incoming.body.clone());
            let command = String::from_utf8_lossy(&incoming.body).contains(r#""type":"command""#);
            if command && seen.deaf.load(Ordering::SeqCst) {
                // Held until the asking side gives up.
                drop(incoming);
                continue;
            }
            if command && seen.held.load(Ordering::SeqCst) {
                let seen = seen.clone();
                tokio::spawn(async move {
                    while seen.held.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    drop(incoming);
                });
                continue;
            }
            if forward.send(incoming).await.is_err() {
                return;
            }
        }
    });
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file: dir.path().join("peers.json"),
        info: Arc::new(Info),
        role,
        serve_screens: true,
    })
    .unwrap();
    Peer {
        core,
        mesh,
        id,
        dir,
        wire,
    }
}

/// A server with a chat whose agent answered with `blocks`, one answer
/// each from row 1, and a Mac that may use it.
struct Setup {
    server: Peer,
    mac: Peer,
    chat: String,
    net: MemoryNetwork,
}

fn answer(command: &str) -> String {
    serde_json::to_string(&Row::Assistant {
        item: "a".into(),
        text: format!("Run this:\n\n```bash\n{command}\n```\n"),
        commentary: false,
    })
    .unwrap()
}

async fn add_chat(peer: &Peer, blocks: &[&str]) -> String {
    let chat = ChatId(Uuid::new_v4());
    let rows: Vec<(u64, String)> = blocks
        .iter()
        .zip(1..)
        .map(|(block, seq)| (seq, answer(block)))
        .collect();
    peer.core
        .store()
        .write(move |ctx| {
            let new = chats::NewChat::by_user(chat, ProjectId::GENERAL, "claude", "Site");
            chats::create(ctx, &new)?;
            chats::write_rows(ctx, chat, &rows)?;
            Ok(())
        })
        .await
        .unwrap();
    chat.to_string()
}

async fn setup(blocks: &[&str]) -> Setup {
    let net = MemoryNetwork::new();
    let server = peer(&net, 1, DeviceRole::Server).await;
    let mac = peer(&net, 2, DeviceRole::Screen).await;
    let link = server.mesh.open_pairing().encode();
    mac.core.pair(&link).await.unwrap();
    approving::may_use_each_other(&[&server.core, &mac.core]).await;
    let folder = server.dir.path().join("site");
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.to_string_lossy().into_owned();
    server
        .core
        .set_project_folder(&ProjectId::GENERAL.to_string(), Some(folder))
        .await
        .unwrap();
    let chat = add_chat(&server, blocks).await;
    Setup {
        server,
        mac,
        chat,
        net,
    }
}

impl Setup {
    /// The server as the Mac's app has it.
    fn remote(&self) -> RemoteDevice {
        self.mac.core.on(&self.server.id.to_hex()).unwrap()
    }

    fn click(&self, seq: u64, command: &str) -> RunCommand {
        RunCommand {
            chat: self.chat.clone(),
            seq,
            command: command.into(),
            click: Uuid::new_v4().to_string(),
            confirmed: true,
            columns: 80,
            rows: 24,
        }
    }

    async fn run(&self, seq: u64, command: &str) -> String {
        started(
            self.remote()
                .run_command(self.click(seq, command))
                .await
                .unwrap(),
        )
    }

    fn ran(&self) -> PathBuf {
        self.server.dir.path().join("site/ran")
    }

    fn lines(&self) -> usize {
        std::fs::read_to_string(self.ran()).map_or(0, |text| text.lines().count())
    }

    /// The commands as the server's own list has them.
    fn on_server(&self) -> Lists {
        Lists::of(|listener| self.server.core.subscribe_commands(listener))
    }

    async fn allow(&self, peer: &Peer, allowed: bool) {
        self.server
            .core
            .set_device_access(&peer.id.to_hex(), allowed, None)
            .await
            .unwrap();
    }
}

fn started(start: CommandStart) -> String {
    match start {
        CommandStart::Runs { run } => run,
        CommandStart::Asks { .. } => panic!("asks"),
    }
}

fn entries(peer: &Peer) -> Vec<ActivityEntry> {
    peer.core
        .store()
        .read(|conn| activity::range(conn, 1, 1000))
        .unwrap()
        .into_iter()
        .filter(|entry| entry.tool == "terminal.run")
        .collect()
}

/// Whether `word` is in the database of `peer`.
async fn stored(peer: &Peer, word: &str) -> bool {
    peer.core.store().write(|_| Ok(())).await.unwrap();
    ["core.sqlite", "core.sqlite-wal"].iter().any(|file| {
        std::fs::read(peer.dir.path().join(file))
            .unwrap_or_default()
            .windows(word.len())
            .any(|part| part == word.as_bytes())
    })
}

/// A list of commands as an app has it.
struct Lists {
    rows: Arc<Mutex<Option<Vec<CommandRow>>>>,
    deliveries: Deliveries,
    _screen: Subscription,
}

struct ListsListener(Arc<Mutex<Option<Vec<CommandRow>>>>, Deliveries);

impl CommandsListener for ListsListener {
    fn on_commands(&self, commands: Vec<CommandRow>) {
        *self.0.lock().unwrap() = Some(commands);
        self.1.bump();
    }
}

impl Lists {
    fn of(subscribe: impl FnOnce(Arc<dyn CommandsListener>) -> Subscription) -> Self {
        let (rows, deliveries) = (Arc::default(), Deliveries::new());
        let listener = ListsListener(Arc::clone(&rows), deliveries.clone());
        Lists {
            rows,
            deliveries,
            _screen: subscribe(Arc::new(listener)),
        }
    }

    fn row(&self, run: &str) -> Option<CommandRow> {
        let rows = self.rows.lock().unwrap();
        rows.iter().flatten().find(|row| row.id == run).cloned()
    }

    async fn until(&self, run: &str, state: CommandState) {
        self.deliveries
            .until(|| self.row(run).is_some_and(|row| row.state == state))
            .await;
    }
}

/// A panel's lines as an app has them.
struct Panel {
    first: Mutex<u64>,
    lines: Mutex<Vec<TerminalLine>>,
    deliveries: Deliveries,
}

impl TerminalListener for Panel {
    fn on_patches(&self, patches: Vec<TerminalPatch>) {
        let mut first = self.first.lock().unwrap();
        let mut shown = self.lines.lock().unwrap();
        for patch in patches {
            match patch {
                TerminalPatch::Reset {
                    first: from, lines, ..
                } => {
                    *first = from;
                    *shown = lines;
                }
                TerminalPatch::Lines { from, lines } => {
                    let at = usize::try_from(from - *first).unwrap();
                    assert!(at <= shown.len(), "a gap");
                    shown.truncate(at);
                    shown.extend(lines);
                }
                TerminalPatch::Trim { first: from } if from > *first => {
                    let gone = usize::try_from(from - *first).unwrap().min(shown.len());
                    shown.drain(..gone);
                    *first = from;
                }
                _ => {}
            }
        }
        drop(shown);
        self.deliveries.bump();
    }
}

impl Panel {
    fn new() -> Arc<Self> {
        Arc::new(Panel {
            first: Mutex::default(),
            lines: Mutex::default(),
            deliveries: Deliveries::new(),
        })
    }

    fn text(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap();
        lines
            .iter()
            .map(|line| line.spans.iter().map(|span| span.text.as_str()).collect())
            .collect()
    }

    async fn until(&self, part: &str) {
        self.deliveries
            .until(|| self.text().iter().any(|line| line.contains(part)))
            .await;
    }
}

fn text(text: &str) -> TerminalInput {
    TerminalInput::Text { text: text.into() }
}

const ENTER: TerminalInput = TerminalInput::Key {
    key: TerminalKey::Enter,
};

/// Sends an app message as `from`'s own key would, past its core.
async fn raw(from: &Peer, to: &Peer, body: Value) -> Option<Value> {
    send_again(from, to, Envelope::new(Request::App { body }).encode()).await
}

async fn send_again(from: &Peer, to: &Peer, request: Vec<u8>) -> Option<Value> {
    let answer = from.mesh.request(to.id, request, Duration::from_secs(20));
    let answer: Envelope<Response> = serde_json::from_slice(&answer.await.ok()?).unwrap();
    match answer.body {
        Response::App { body } => Some(body),
        other => Some(json!({ "type": format!("{other:?}") })),
    }
}

fn command(action: Value) -> Value {
    json!({"type": "action", "action": {"type": "command", "action": action}})
}

fn failed(answer: &Option<Value>) -> bool {
    answer
        .as_ref()
        .is_none_or(|answer| answer["type"] != "command" && answer["type"] != "done")
}

/// The button, the click, a prompt, the end and the log: everything is on
/// the device with the chat, and what is typed is nowhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_command_runs_where_its_chat_is() {
    let ask = "printf 'Go on? '; read -r a; echo \"got ${#a}\"; echo x >> ran; exit 3";
    let s = setup(&[ask]).await;
    let remote = s.remote();
    let transcript = TranscriptMirror::new();
    let tail = WindowRequest::Tail { rows: 50 };
    let _transcript = remote.subscribe_transcript(&s.chat, tail, transcript.clone());
    let has_button = || {
        serde_json::to_string(&transcript.window().rows)
            .unwrap()
            .contains("\"runs\":true")
    };
    transcript.deliveries.until(has_button).await;

    let lists = Lists::of(|listener| remote.subscribe_commands(listener));
    let run = s.run(1, ask).await;
    lists.until(&run, CommandState::Running).await;
    let row = lists.row(&run).unwrap();
    assert_eq!((row.command.as_str(), row.folder.as_str()), (ask, "site"));
    let panel = Panel::new();
    let _panel = remote
        .subscribe_command_output(&run, panel.clone())
        .unwrap();
    panel.until("Go on?").await;
    remote.resize_command(&run, 100, 30).unwrap();
    for letter in "example-secret".chars() {
        remote
            .type_into_command(&run, text(&letter.to_string()))
            .unwrap();
    }
    remote.type_into_command(&run, ENTER).unwrap();
    panel.until("got 14").await;
    lists
        .until(&run, CommandState::Ended { code: Some(3) })
        .await;
    assert_eq!(s.lines(), 1);

    let entries_there = entries(&s.server);
    assert_eq!(entries_there.len(), 1);
    let asked_by = format!("request from device {}", &s.mac.id.to_hex()[..12]);
    let said = entries_there[0].provenance.input.clone().unwrap();
    assert!(said.contains(&asked_by), "{said}");
    assert!(entries(&s.mac).is_empty(), "nothing ran on the Mac");
    for peer in [&s.server, &s.mac] {
        assert!(!stored(peer, "example-secret").await);
        assert!(!stored(peer, "got 14").await, "the output stays private");
    }

    remote.send_command_output(&run).await.unwrap();
    assert!(stored(&s.server, "got 14").await, "the user sent it");
    remote.forget_command(&run).unwrap();
    lists.deliveries.until(|| lists.row(&run).is_none()).await;
}

/// The device with the chat decides what needs a second look.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_risky_command_shows_in_full_first() {
    let s = setup(&["rm -rf ../other"]).await;
    let mut click = s.click(1, "rm -rf ../other");
    click.confirmed = false;
    let asks = s.remote().run_command(click).await.unwrap();
    assert!(
        matches!(asks, CommandStart::Asks { warnings, folder } if !warnings.is_empty() && folder == "site")
    );
    assert!(entries(&s.server).is_empty());
}

/// A click for another chat, another answer or other words than the ones
/// that are there runs nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_shown_command_of_that_chat_runs() {
    let s = setup(&["echo x >> ran", "echo y >> ran"]).await;
    let other = add_chat(&s.server, &["echo z >> ran"]).await;
    let mine = add_chat(&s.mac, &["echo here >> ran"]).await;
    let mut clicks = vec![
        s.click(1, "echo x >> ran; id"),
        s.click(2, "echo x >> ran"),
        s.click(9, "echo x >> ran"),
        s.click(1, "echo z >> ran"),
    ];
    for chat in [other, mine, Uuid::new_v4().to_string()] {
        let mut click = s.click(1, "echo x >> ran");
        click.chat = chat;
        clicks.push(click);
    }
    for click in clicks {
        let result = s.remote().run_command(click.clone()).await;
        assert!(result.is_err(), "{click:?}");
    }
    assert_eq!(s.lines(), 0);
    assert!(entries(&s.server).is_empty());
}

/// A device that may not use the server gets no list, no output, and can't
/// start, stop, type into or send a command. One that never paired doesn't
/// even get an answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_may_not_use_it_gets_nothing() {
    let s = setup(&["read -r a; echo $a >> ran", "echo x >> ran"]).await;
    // The server's own user runs one.
    let run = started(
        s.server
            .core
            .run_command(s.click(1, "read -r a; echo $a >> ran"))
            .await
            .unwrap(),
    );
    s.allow(&s.mac, false).await;
    let stranger = peer(&s.net, 9, DeviceRole::Screen).await;
    let click = serde_json::to_value(s.click(2, "echo x >> ran")).unwrap();
    let tries = [
        command(json!({"type": "run", "click": click})),
        command(json!({"type": "stop", "run": run})),
        command(json!({"type": "forget", "run": run})),
        command(json!({"type": "send", "run": run})),
        command(json!({
            "type": "type", "run": run, "writer": Uuid::new_v4(), "number": 1, "size": null,
            "inputs": [{"kind": "text", "text": "injected\r"}]
        })),
        json!({"type": "subscribe", "sub": 1, "screen": {"type": "commands"}}),
        json!({"type": "subscribe", "sub": 2, "screen": {"type": "commandOutput", "run": run}}),
    ];
    for body in tries {
        for from in [&s.mac, &stranger] {
            let answer = raw(from, &s.server, body.clone()).await;
            assert!(failed(&answer), "{body} got {answer:?}");
        }
    }
    let here = s.on_server();
    here.until(&run, CommandState::Running).await;
    assert_eq!(s.lines(), 0);
    assert_eq!(entries(&s.server).len(), 1, "only the user's own");
}

/// Taking the permission back, or removing the device, ends what was
/// started from it, and what its panel showed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_devices_commands_end() {
    for remove in [false, true] {
        let talks = "while read -r a; do echo \"got $a\"; done";
        let s = setup(&["sleep 300", talks]).await;
        let here = s.on_server();
        let run = s.run(1, "sleep 300").await;
        let own = started(s.server.core.run_command(s.click(2, talks)).await.unwrap());
        here.until(&run, CommandState::Running).await;
        let (seen, theirs) = (Panel::new(), Panel::new());
        let core = &s.server.core;
        let _seen = core.subscribe_command_output(&own, seen.clone()).unwrap();
        let _theirs = s
            .remote()
            .subscribe_command_output(&own, theirs.clone())
            .unwrap();
        let say = |word: &str| {
            core.type_into_command(&own, text(word)).unwrap();
            core.type_into_command(&own, ENTER).unwrap();
        };
        say("before");
        theirs.until("got before").await;
        if remove {
            s.server.core.unpair(&s.mac.id.to_hex()).await.unwrap();
        } else {
            s.allow(&s.mac, false).await;
        }
        here.until(&run, CommandState::StoppedByUser).await;
        here.until(&own, CommandState::Running).await;
        let again = s.remote().run_command(s.click(1, "sleep 300")).await;
        assert!(again.is_err());
        assert!(
            s.remote().type_into_command(&own, text("x")).is_ok(),
            "sent"
        );
        // More than one frame apart, so the first would have been sent.
        say("after");
        seen.until("got after").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        say("later");
        seen.until("got later").await;
        assert!(!theirs.text().concat().contains("after"), "still sees it");
        s.server.core.shutdown().await;
    }
}

/// A server has no screen, so nobody clicks there. A hacked one that may
/// use a Mac runs nothing on it as the user.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_cant_click() {
    let s = setup(&["true"]).await;
    let chat = add_chat(&s.mac, &["echo x >> ran"]).await;
    let mut click = s.click(1, "echo x >> ran");
    click.chat = chat;
    let on_mac = s.server.core.on(&s.mac.id.to_hex()).unwrap();
    assert!(matches!(
        on_mac.run_command(click.clone()).await,
        Err(CoreError::NotAllowed { .. })
    ));
    let subscribe = json!({"type": "subscribe", "sub": 1, "screen": {"type": "commands"}});
    assert!(failed(&raw(&s.server, &s.mac, subscribe).await));
    assert!(entries(&s.mac).is_empty());
}

/// The same bytes once more: a click runs once, and keys arrive once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replayed_clicks_and_keys_do_nothing() {
    let command = "echo x >> ran; read -r a; echo $a >> ran";
    let s = setup(&[command]).await;
    let here = s.on_server();
    let run = s.run(1, command).await;
    let click = s.server.wire.with(r#""type":"run""#).remove(0);
    let again = send_again(&s.mac, &s.server, click.clone()).await.unwrap();
    assert_eq!(again["start"]["run"], json!(run), "the one that runs");

    s.remote().type_into_command(&run, text("ab")).unwrap();
    while s.server.wire.with(r#""type":"type""#).is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let keys = s.server.wire.with(r#""type":"type""#).remove(0);
    // Once it was typed.
    assert!(failed(&send_again(&s.mac, &s.server, keys.clone()).await));
    s.remote().type_into_command(&run, ENTER).unwrap();
    here.until(&run, CommandState::Ended { code: Some(0) })
        .await;
    assert_eq!(std::fs::read_to_string(s.ran()).unwrap(), "x\nab\n");
    s.server.core.forget_command(&run).unwrap();
    assert!(failed(&send_again(&s.mac, &s.server, click).await));
    assert!(failed(&send_again(&s.mac, &s.server, keys).await));
    assert_eq!(s.lines(), 2);
    assert_eq!(entries(&s.server).len(), 1);
}

/// The answer to a click got lost, so the app says that it doesn't know.
/// Pressing again is the same click: the command never runs twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_without_an_answer_is_the_same_click_again() {
    let s = setup(&["echo x >> ran"]).await;
    let here = s.on_server();
    s.server.wire.deaf.store(true, Ordering::SeqCst);
    let lost = s.remote().run_command(s.click(1, "echo x >> ran")).await;
    assert!(matches!(lost, Err(CoreError::Unreachable { .. })));
    s.server.wire.deaf.store(false, Ordering::SeqCst);
    // It did arrive.
    let click = s.server.wire.with(r#""type":"run""#).remove(0);
    let first = send_again(&s.mac, &s.server, click).await.unwrap();
    let first = first["start"]["run"].as_str().unwrap().to_owned();
    here.until(&first, CommandState::Ended { code: Some(0) })
        .await;
    assert_eq!(s.run(1, "echo x >> ran").await, first);
    assert_eq!(s.lines(), 1);
    // Answered now, so the next press is a new one.
    assert_ne!(s.run(1, "echo x >> ran").await, first);
}

/// Without a connection the command goes on. Stop waits for the device and
/// ends the command as soon as it is back; keys typed meanwhile are gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_without_a_connection_arrives_later_and_keys_dont() {
    let command = "read -r a; echo $a >> ran";
    let s = setup(&[command]).await;
    let here = s.on_server();
    let run = s.run(1, command).await;
    here.until(&run, CommandState::Running).await;
    s.net.set_online(s.server.id, false);
    s.remote().type_into_command(&run, text("late")).unwrap();
    // Until the app hears that it didn't arrive.
    while s.remote().type_into_command(&run, ENTER).is_ok() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    for _ in 0..2 {
        let stop = s.remote().stop_command(&run).await.unwrap();
        assert_eq!(stop, CommandStop::Waits);
    }
    assert!(here.row(&run).unwrap().running);
    s.net.set_online(s.server.id, true);
    here.until(&run, CommandState::StoppedByUser).await;
    assert_eq!(s.lines(), 0, "nothing was typed");
}

/// What waited behind a key that got no answer is dropped with it, and what
/// is typed after the user heard of that arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keys_behind_a_lost_one_are_dropped() {
    let command = "read -r a; echo $a >> ran";
    let s = setup(&[command]).await;
    let here = s.on_server();
    let run = s.run(1, command).await;
    let (remote, wire) = (s.remote(), &s.server.wire);
    wire.held.store(true, Ordering::SeqCst);
    remote.type_into_command(&run, text("lost")).unwrap();
    while wire.with(r#""type":"type""#).is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    remote.type_into_command(&run, text("behind")).unwrap();
    wire.held.store(false, Ordering::SeqCst);
    while remote.type_into_command(&run, text("behind")).is_ok() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Ctrl with a letter that has no such key takes nothing else with it.
    let odd = TerminalInput::Control {
        character: "ü".into(),
    };
    for input in [text("ne"), odd, text("w"), ENTER] {
        remote.type_into_command(&run, input).unwrap();
    }
    here.until(&run, CommandState::Ended { code: Some(0) })
        .await;
    assert_eq!(std::fs::read_to_string(s.ran()).unwrap(), "new\n");
}

/// The answer to a click got lost, but the command is in the list. Pressing
/// again is the same click until the user was shown that command.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_is_answered_once_its_command_was_shown() {
    let s = setup(&["echo x >> ran"]).await;
    let remote = s.remote();
    let lists = Lists::of(|listener| remote.subscribe_commands(listener));
    lists
        .deliveries
        .until(|| lists.rows.lock().unwrap().is_some())
        .await;
    s.server.wire.deaf.store(true, Ordering::SeqCst);
    let lost = remote.run_command(s.click(1, "echo x >> ran")).await;
    assert!(matches!(lost, Err(CoreError::Unreachable { .. })));
    s.server.wire.deaf.store(false, Ordering::SeqCst);
    let click = s.server.wire.with(r#""type":"run""#).remove(0);
    let first = send_again(&s.mac, &s.server, click).await.unwrap();
    let first = first["start"]["run"].as_str().unwrap().to_owned();
    let ended = CommandState::Ended { code: Some(0) };
    lists.until(&first, ended).await;
    assert_eq!(s.lines(), 1, "seen in the list, not on the screen");
    let _shown = remote
        .subscribe_command_output(&first, Panel::new())
        .unwrap();
    let second = s.run(1, "echo x >> ran").await;
    assert_ne!(second, first);
    lists.until(&second, ended).await;
    assert_eq!(s.lines(), 2);
}

/// Another of the user's devices sees the command and can stop it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_device_that_may_use_it_can_stop_it() {
    let s = setup(&["sleep 300"]).await;
    let phone = peer(&s.net, 3, DeviceRole::Screen).await;
    let link = s.server.mesh.open_pairing().encode();
    phone.core.pair(&link).await.unwrap();
    approving::let_in_by_any(&[&s.mac.core], &phone.core).await;
    s.mac
        .core
        .on(&s.server.id.to_hex())
        .unwrap()
        .change_access(&phone.id.to_hex(), true, None)
        .await
        .unwrap();
    let on_phone = phone.core.on(&s.server.id.to_hex()).unwrap();
    let lists = Lists::of(|listener| on_phone.subscribe_commands(listener));
    let run = s.run(1, "sleep 300").await;
    lists.until(&run, CommandState::Running).await;
    assert_eq!(
        on_phone.stop_command(&run).await.unwrap(),
        CommandStop::Asked
    );
    lists.until(&run, CommandState::StoppedByUser).await;
}

/// Much output, in color, over the mesh's message limit: the panel has the
/// same lines as one on the device itself, at least the last ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn much_output_arrives_with_its_end() {
    let command = "for i in $(seq 1 4500); do printf '\\033[31m%s\\033[0m%s\\033[1mx\\033[0m\\n' \
                   \"$i\" \"$(printf '%040d' $i)\"; done; echo done; read -r a";
    let command = command.replace(
        "$(printf '%040d' $i)",
        "0123456789012345678901234567890123456789",
    );
    let s = setup(&[&command]).await;
    let run = s.run(1, &command).await;
    let (here, there, late) = (Panel::new(), Panel::new(), Panel::new());
    let remote = s.remote();
    let _here = s
        .server
        .core
        .subscribe_command_output(&run, here.clone())
        .unwrap();
    let _there = remote
        .subscribe_command_output(&run, there.clone())
        .unwrap();
    here.until("done").await;
    there.until("done").await;
    let _late = remote.subscribe_command_output(&run, late.clone()).unwrap();
    late.until("done").await;
    let all = here.text();
    let size = serde_json::to_vec(&*here.lines.lock().unwrap())
        .unwrap()
        .len();
    assert!(size > 1024 * 1024, "over the limit: {size}");
    for panel in [&there, &late] {
        let shown = panel.text();
        assert!(shown.len() > 1000, "{}", shown.len());
        assert!(all.ends_with(&shown));
        let lines = here.lines.lock().unwrap();
        assert!(lines.ends_with(&panel.lines.lock().unwrap()), "with colors");
    }
    s.server.core.shutdown().await;
}
