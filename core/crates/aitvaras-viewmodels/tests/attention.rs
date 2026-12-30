//! Which device notifies (D39): the one in use shows what came up, the
//! others wait a moment. A server runs the chat; a Mac and a phone use it.
#![allow(clippy::unwrap_used)]

mod approving;
mod common;

use std::sync::Arc;
use std::time::Duration;

use aitvaras_mesh::{MemoryMesh, MemoryNetwork, Mesh};
use aitvaras_model::ProjectId;
use aitvaras_peer::{PeerClient, PeerHost, StatusReport};
use aitvaras_testkit::{ManualClock, RecordingNotifier, SequentialIds};
use aitvaras_viewmodels::{
    AgentSource, AttentionPace, ChatAgent, Core, CoreConfig, DeviceRole, MeshSetup, TranscriptItem,
};
use common::chat::{FakeLauncher, SubchatsMirror};
use tokio::time::Instant;

/// Far longer than a test takes.
const LONG: Duration = Duration::from_secs(600);
/// A hold that doesn't end within a test, asking again quickly.
const PATIENT: AttentionPace = AttentionPace {
    recent: LONG,
    hold: LONG,
    again: Duration::from_millis(20),
    answer: Duration::from_secs(5),
};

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

struct Device {
    core: Arc<Core>,
    mesh: MemoryMesh,
    notifier: Arc<RecordingNotifier>,
    launcher: Arc<FakeLauncher>,
    _dir: tempfile::TempDir,
}

impl Device {
    fn id(&self) -> String {
        self.core.device_id().unwrap()
    }

    /// The cards it notified about, without the news about devices.
    fn notified(&self) -> Vec<String> {
        let posted = self.notifier.posted().into_iter();
        posted.filter(|n| n.chat.is_some()).map(|n| n.id).collect()
    }
}

async fn device(net: &MemoryNetwork, n: u8, name: &'static str) -> Device {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let notifier = RecordingNotifier::new();
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.frame = Duration::from_millis(1);
    config.clock = Some(ManualClock::new());
    config.ids = Some(SequentialIds::with_prefix(u64::from(n)));
    config.agents = AgentSource::Custom {
        launcher: launcher.clone(),
        input_ids: SequentialIds::with_prefix(100 + u64::from(n)),
    };
    config.home = Some(dir.path().join("home"));
    let core = Core::open(config, notifier.clone()).await.unwrap();
    core.set_attention_pace(PATIENT);
    let secrets = aitvaras_mesh::MemorySecretStore::default();
    let identity = aitvaras_mesh::DeviceIdentity::load_or_create(&secrets).unwrap();
    let (mesh, inbox) = net.join_identity(identity);
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file: dir.path().join("peers.json"),
        info: Arc::new(Info(name)),
        role: if name == "server" {
            DeviceRole::Server
        } else {
            DeviceRole::Screen
        },
        serve_screens: name != "phone",
    })
    .unwrap();
    Device {
        core,
        mesh,
        notifier,
        launcher,
        _dir: dir,
    }
}

struct Home {
    net: MemoryNetwork,
    server: Device,
    mac: Device,
    phone: Device,
}

/// All three are connected, and the Mac and the phone may use the server.
async fn home() -> Home {
    let net = MemoryNetwork::new();
    let server = device(&net, 1, "server").await;
    let mac = device(&net, 2, "mac").await;
    let phone = device(&net, 3, "phone").await;
    let link = server.mesh.open_pairing().encode();
    mac.core.pair(&link).await.unwrap();
    let link = server.mesh.open_pairing().encode();
    phone.core.pair(&link).await.unwrap();
    approving::let_in_by_any(&[&mac.core], &phone.core).await;
    for user in [&mac, &phone] {
        allow(&server, user, true).await;
    }
    // Until the server knows both as online, and they know they may use it.
    mac.core.user_is_here();
    until(|| async { holds(&phone, &server).await }).await;
    mac.core.user_left();
    phone.core.user_is_here();
    until(|| async { holds(&mac, &server).await }).await;
    phone.core.user_left();
    Home {
        net,
        server,
        mac,
        phone,
    }
}

async fn allow(used: &Device, user: &Device, allowed: bool) {
    let id = user.id();
    until(|| async {
        used.core
            .set_device_access(&id, allowed, None)
            .await
            .is_ok()
    })
    .await;
}

async fn start(device: &Device) -> String {
    let general = ProjectId::GENERAL.to_string();
    let start = device
        .core
        .start_chat(&general, ChatAgent::ClaudeCode, "Go");
    start.await.unwrap()
}

/// The approval the first waiting chat shows.
fn card_of(waiting: &SubchatsMirror) -> Option<String> {
    let rows = waiting.rows();
    let cards = rows.iter().flat_map(|row| &row.cards);
    cards.into_iter().find_map(|row| match &row.item {
        TranscriptItem::Approval { card_id, .. } => card_id.clone(),
        _ => None,
    })
}

async fn until<F: Future<Output = bool>>(mut done: impl FnMut() -> F) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done().await {
        assert!(Instant::now() < deadline, "timed out");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Whether `device` would wait now with news of a chat on `owner`.
async fn holds(device: &Device, owner: &Device) -> bool {
    let when = device.core.time_to_notify(Some(owner.id()));
    tokio::time::timeout(Duration::from_millis(300), when)
        .await
        .is_err()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_phone_waits_while_the_user_is_at_the_mac_and_not_longer() {
    let Home {
        server, mac, phone, ..
    } = home().await;
    // Nobody is anywhere: at once.
    assert!(phone.core.time_to_notify(Some(server.id())).await);

    mac.core.user_is_here();
    let when = tokio::spawn(phone.core.time_to_notify(Some(server.id())));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!when.is_finished(), "the Mac shows it");
    // The user leaves the Mac: now, long before the two minutes.
    mac.core.user_left();
    let said = tokio::time::timeout(Duration::from_secs(5), when).await;
    assert!(said.unwrap().unwrap());
}

/// The device in use never waits, also when another one is in use too: then
/// both show it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_in_use_notifies_at_once() {
    let Home {
        server, mac, phone, ..
    } = home().await;
    mac.core.user_is_here();
    phone.core.user_is_here();
    assert!(!holds(&phone, &server).await);
    assert!(!holds(&mac, &server).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_input_doesnt_count() {
    let Home {
        server, mac, phone, ..
    } = home().await;
    mac.core.set_attention_pace(AttentionPace {
        recent: Duration::from_millis(50),
        ..PATIENT
    });
    mac.core.user_is_here();
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(!holds(&phone, &server).await);
}

/// Attack: a device claims to be in use for good. It delays, by this
/// device's own clock, and suppresses nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_is_always_in_use_only_delays() {
    let Home {
        server, mac, phone, ..
    } = home().await;
    mac.core.user_is_here();
    phone.core.set_attention_pace(AttentionPace {
        hold: Duration::from_millis(400),
        ..PATIENT
    });
    let started = Instant::now();
    let when = phone.core.time_to_notify(Some(server.id()));
    let said = tokio::time::timeout(Duration::from_secs(10), when).await;
    assert!(said.unwrap());
    assert!(started.elapsed() >= Duration::from_millis(400));
    // The real wait is the two minutes of the decision.
    assert_eq!(AttentionPace::default().hold, Duration::from_secs(120));
}

/// Attack: a device that may no longer use the server says it is in use. It
/// can't show the server's chats, so it keeps nobody quiet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_devices_that_may_use_the_chats_device_count() {
    let Home {
        server, mac, phone, ..
    } = home().await;
    mac.core.user_is_here();
    assert!(holds(&phone, &server).await);
    allow(&server, &mac, false).await;
    assert!(!holds(&phone, &server).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_counts_for_nothing() {
    let Home {
        server, mac, phone, ..
    } = home().await;
    mac.core.user_is_here();
    server.core.unpair(&mac.id()).await.unwrap();
    until(|| async { !holds(&phone, &server).await }).await;
}

/// Asleep, disconnected or off: no answer means nobody is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn devices_that_cant_answer_keep_nobody_quiet() {
    let Home {
        net,
        server,
        mac,
        phone,
    } = home().await;
    mac.core.user_is_here();
    // The Mac says it rests: it isn't even asked.
    mac.core.set_resting(true);
    until(|| async { !holds(&phone, &server).await }).await;
    mac.core.set_resting(false);
    until(|| async { holds(&phone, &server).await }).await;
    // The chat's own device goes away while the phone waits.
    let when = tokio::spawn(phone.core.time_to_notify(Some(server.id())));
    tokio::time::sleep(Duration::from_millis(100)).await;
    net.set_online(server.mesh.local_id(), false);
    let said = tokio::time::timeout(Duration::from_secs(10), when).await;
    assert!(said.unwrap().unwrap());
    // A device nobody knows.
    assert!(phone.core.time_to_notify(Some("00".repeat(32))).await);
    assert!(phone.core.time_to_notify(Some("nonsense".into())).await);
}

/// A chat on the Mac itself: its own card waits while the user is on the
/// phone, and never comes once it was answered there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_card_answered_elsewhere_never_notifies() {
    let Home { mac, phone, .. } = home().await;
    allow(&mac, &phone, true).await;
    phone.core.user_is_here();
    until(|| async { holds(&mac, &mac).await }).await;

    let cards = SubchatsMirror::new();
    let _sub = mac.core.subscribe_waiting(cards.clone());
    let ask = async |request: &str| {
        let before = mac.launcher.launched();
        start(&mac).await;
        until(|| async { mac.launcher.launched() > before }).await;
        mac.launcher.latest().await.request(request, "Bash");
        cards.deliveries.until(|| card_of(&cards).is_some()).await;
        card_of(&cards).unwrap()
    };
    let card = ask("r1").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(mac.notified(), [] as [String; 0], "the phone shows it");
    let remote = phone.core.on(&mac.id()).unwrap();
    remote.deny(&card, None).await.unwrap();
    cards.deliveries.until(|| card_of(&cards).is_none()).await;
    phone.core.user_left();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(mac.notified(), [] as [String; 0], "it was answered");

    // One that still waits when the user leaves the phone does.
    phone.core.user_is_here();
    let card = ask("r2").await;
    phone.core.user_left();
    until(|| async { !mac.notified().is_empty() }).await;
    assert_eq!(mac.notified(), [card]);
}

/// Whether someone is active is told only to a device whose chats this one
/// shows, and only as a yes or no.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_may_ask_is_checked() {
    let Home {
        server, mac, phone, ..
    } = home().await;
    mac.core.user_is_here();
    let ask = async |from: &Device, to: &Device, what: &str| {
        let network: Arc<dyn Mesh> = Arc::new(from.mesh.clone());
        let client = PeerClient::new(network, to.mesh.local_id(), Duration::from_secs(5));
        client
            .app(serde_json::json!({ "type": what }))
            .await
            .unwrap()
    };
    let yes = serde_json::json!({ "type": "inUse", "inUse": true });
    let no = serde_json::json!({ "type": "inUse", "inUse": false });
    assert_eq!(ask(&server, &mac, "userThere").await, yes);
    // The Mac doesn't show any chats of the phone.
    assert_eq!(ask(&phone, &mac, "userThere").await, no);
    // The phone may use the server, so it may ask there; not the Mac.
    assert_eq!(ask(&phone, &server, "someoneThere").await, yes);
    assert_eq!(ask(&phone, &mac, "someoneThere").await["type"], "failed");
    // The asker itself doesn't count.
    assert_eq!(ask(&mac, &server, "someoneThere").await, no);
}

/// The phone answers the server's chats from any of its own screens, and
/// only while it may use the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waiting_cards_of_another_device_are_answered_there() {
    let Home {
        server, mac, phone, ..
    } = home().await;
    let remote = phone.core.on(&server.id()).unwrap();
    let waiting = SubchatsMirror::new();
    let _sub = remote.subscribe_waiting(waiting.clone());
    let chat = start(&server).await;
    let agent = server.launcher.latest().await;
    agent.request("r1", "Bash");
    waiting
        .deliveries
        .until(|| card_of(&waiting).is_some())
        .await;
    assert_eq!(waiting.rows()[0].chat.id, chat);
    let card = card_of(&waiting).unwrap();

    // Answered on the Mac: it goes here, and a late answer changes nothing.
    let from_mac = mac.core.on(&server.id()).unwrap();
    from_mac.deny(&card, None).await.unwrap();
    waiting.deliveries.until(|| waiting.rows().is_empty()).await;
    assert!(remote.approve(&card, false).await.is_err());
    assert_eq!(agent.answers().len(), 1);

    // Attack: the phone loses its access while the card is open.
    agent.request("r2", "Bash");
    waiting
        .deliveries
        .until(|| card_of(&waiting).is_some())
        .await;
    let card = card_of(&waiting).unwrap();
    allow(&server, &phone, false).await;
    assert!(remote.approve(&card, false).await.is_err());
    assert_eq!(agent.answers().len(), 1);
    // And a new subscription shows it nothing.
    let after = SubchatsMirror::new();
    let _sub = remote.subscribe_waiting(after.clone());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(after.rows(), []);
}

/// A question that ended can't be answered, also when the next one asks the
/// same thing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_to_an_ended_card_reaches_nobody() {
    let Home { server, phone, .. } = home().await;
    let remote = phone.core.on(&server.id()).unwrap();
    let waiting = SubchatsMirror::new();
    let _sub = remote.subscribe_waiting(waiting.clone());
    let chat = start(&server).await;
    let agent = server.launcher.latest().await;
    agent.request("r1", "Bash");
    waiting
        .deliveries
        .until(|| card_of(&waiting).is_some())
        .await;
    let old = card_of(&waiting).unwrap();
    server.core.stop_chat(&chat).await.unwrap();
    waiting.deliveries.until(|| waiting.rows().is_empty()).await;
    assert!(remote.approve(&old, false).await.is_err());
    let answers = agent.answers();
    assert!(
        answers
            .iter()
            .all(|(_, answer)| !matches!(answer, aitvaras_agents::Answer::Allow { .. })),
        "{answers:?}"
    );
}

/// A phone in the pocket: it still waits with its notification, and the
/// cards for its screens don't wake it. They are there when it is used again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resting_phone_waits_too_and_its_cards_come_later() {
    let Home {
        server, mac, phone, ..
    } = home().await;
    let remote = phone.core.on(&server.id()).unwrap();
    let waiting = SubchatsMirror::new();
    let _sub = remote.subscribe_waiting(waiting.clone());
    phone.core.set_resting(true);
    let id = phone.mesh.local_id();
    until(|| async { server.mesh.resting().borrow().contains(&id) }).await;
    mac.core.user_is_here();
    assert!(holds(&phone, &server).await);

    let on_mac = SubchatsMirror::new();
    let _on_mac = mac
        .core
        .on(&server.id())
        .unwrap()
        .subscribe_waiting(on_mac.clone());
    start(&server).await;
    server.launcher.latest().await.request("r1", "Bash");
    on_mac.deliveries.until(|| card_of(&on_mac).is_some()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(waiting.rows(), [], "nobody looks at the phone");
    phone.core.set_resting(false);
    waiting
        .deliveries
        .until(|| card_of(&waiting).is_some())
        .await;
}
