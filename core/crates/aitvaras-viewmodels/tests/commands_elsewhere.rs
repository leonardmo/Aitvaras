//! Running suggested commands of a chat on another device (D43): a "Mac"
//! and a "phone" use a "server", and the attacks on that path fail.
#![cfg(any(target_os = "macos", target_os = "linux"))]
#![allow(clippy::unwrap_used)]

mod approving;
mod common;
mod elsewhere;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_model::ActivityEntry;
use aitvaras_store::activity;
use aitvaras_viewmodels::{
    CommandRow, CommandStart, CommandState, CommandStop, CommandsListener, CoreError, DeviceRole,
    RunCommand, Subscription, TerminalInput, TerminalKey, TerminalLine, TerminalListener,
    TerminalPatch, WindowRequest,
};
use common::Deliveries;
use common::chat::TranscriptMirror;
use elsewhere::{Devices, Peer, devices, peer, raw, send_again, suggests};
use serde_json::{Value, json};
use uuid::Uuid;

/// The two devices, and what the user's Mac clicks there.
struct Setup(Devices);

impl std::ops::Deref for Setup {
    type Target = Devices;
    fn deref(&self) -> &Devices {
        &self.0
    }
}

/// The agent of the server's chat suggests `commands`, one per row.
async fn setup(commands: &[&str]) -> Setup {
    let answers: Vec<_> = commands.iter().map(|command| suggests(command)).collect();
    Setup(devices(&answers).await)
}

async fn add_chat(peer: &Peer, commands: &[&str]) -> String {
    let answers: Vec<_> = commands.iter().map(|command| suggests(command)).collect();
    elsewhere::add_chat(peer, &answers).await
}

impl Setup {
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

    let panel = Panel::new();
    let _panel = s
        .remote()
        .subscribe_command_output(&run, panel.clone())
        .unwrap();
    s.remote().type_into_command(&run, text("ab")).unwrap();
    // Once it was typed: a copy that overtakes the first is the first.
    panel.until("ab").await;
    let keys = s.server.wire.with(r#""type":"type""#).remove(0);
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
    assert_eq!(s.run(1, "echo x >> ran").await, first);
    assert_eq!(s.lines(), 1, "seen in the list, not on the screen");
}

/// Runs what the click asked for although its answer never came back.
async fn lost_click(s: &Setup, seq: u64, command: &str) -> String {
    s.server.wire.deaf.store(true, Ordering::SeqCst);
    let lost = s.remote().run_command(s.click(seq, command)).await;
    assert!(matches!(lost, Err(CoreError::Unreachable { .. })));
    s.server.wire.deaf.store(false, Ordering::SeqCst);
    let click = s.server.wire.with(r#""type":"run""#).pop().unwrap();
    let start = send_again(&s.mac, &s.server, click).await.unwrap();
    start["start"]["run"].as_str().unwrap().to_owned()
}

/// Once the user was shown the command, pressing again is a new click, but
/// only for that command.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shown_command_forgets_only_its_own_click() {
    let s = setup(&["echo x >> ran", "echo y >> ran"]).await;
    let remote = s.remote();
    let lists = Lists::of(|listener| remote.subscribe_commands(listener));
    let shown = lost_click(&s, 1, "echo x >> ran").await;
    let other = lost_click(&s, 2, "echo y >> ran").await;
    let ended = CommandState::Ended { code: Some(0) };
    lists.until(&shown, ended).await;
    lists.until(&other, ended).await;
    let _shown = remote
        .subscribe_command_output(&shown, Panel::new())
        .unwrap();
    assert_eq!(s.run(2, "echo y >> ran").await, other);
    let again = s.run(1, "echo x >> ran").await;
    assert_ne!(again, shown);
    lists.until(&again, ended).await;
    assert_eq!(s.lines(), 3);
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
