//! The real mesh: QUIC (`quinn`) with mutual TLS 1.3 between pinned devices.
//!
//! Connections are symmetric once open: a phone connects out to the server
//! (phones never listen), and the server sends its own requests back over
//! the same connection. Each request is one bidirectional stream: a kind
//! byte and the body, then the reply, delimited by the stream's end.

use aitvaras_contain::{lock, supervised};
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{Connection, ConnectionError, Endpoint, TransportConfig, VarInt};
use rustls::pki_types::CertificateDer;
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tokio::time::{Instant, timeout, timeout_at};

use crate::mesh::check_size;
use crate::offline::OfflineTracker;
use crate::pairing::{EXPORTER_LABEL, PairingState, Role, proof, verify_proof};
use crate::{
    CONNECT_TIMEOUT, DeviceId, DeviceIdentity, Dismissal, Farewell, Incoming, MAX_MESSAGE_BYTES,
    Mesh, MeshError, PairingError, PairingLink, TrustStore, VersionCheck, local_addresses, port,
    tls,
};

const KIND_REQUEST: u8 = 0;
const KIND_ONE_WAY: u8 = 1;
const KIND_PAIR: u8 = 2;
/// One more byte: 1 when the sender rests, 0 when it's in use again. An
/// older version resets the stream, as for every kind it doesn't know.
const KIND_REST: u8 = 3;

const CLOSE_NOT_PAIRED: u32 = 1;
const CLOSE_PAIRING_FAILED: u32 = 2;
const CLOSE_REVOKED: u32 = 3;
const CLOSE_SHUTDOWN: u32 = 4;
const RESET_PROTOCOL: u32 = 5;
const CLOSE_DUPLICATE: u32 = 6;
/// The joiner proved the pairing secret with a key removed for good.
const CLOSE_REMOVED: u32 = 7;
/// The user removed this device; the reason names the device it was done on.
const CLOSE_DISMISSED: u32 = 8;
/// The other device didn't answer any more.
const CLOSE_SILENT: u32 = 9;
/// The longest such name, in characters: it fits one packet.
const MAX_FAREWELL: usize = 64;

/// A server-side handshake that takes longer than this is dropped.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// The whole pairing exchange after the handshake, on the joining side.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the listener waits for the joiner's proof. The joiner sends it
/// right after the handshake, so this is short: an unpaired connection
/// that sends nothing holds a pairing slot only this long.
const PROOF_WAIT: Duration = Duration::from_secs(3);
/// When QUIC itself gives up on a silent connection. Only a backstop:
/// [`keep`] ends a dead one long before. An older version still
/// brings its own 15 s, and the smaller of the two counts.
const IDLE_TIMEOUT_MS: u32 = 10 * 60 * 1000;
/// How long [`Mesh::check_connections`] waits for each device.
const CHECK_WITHIN: Duration = Duration::from_secs(4);
/// How long an older connection is asked whether it's still there before
/// the new one counts.
const SETTLE_WITHIN: Duration = Duration::from_secs(15);
const MAX_STREAMS: u32 = 32;
const INBOX: usize = 256;
const MAX_PAIRING_CONNECTIONS: usize = 8;
/// Handshakes in flight from one source address. Retry has proven the
/// address is real, so this keeps one host on the network from taking
/// every handshake slot.
const MAX_HANDSHAKES_PER_IP: usize = 4;
/// How long a connection attempt runs alone before the next address is
/// tried too (RFC 8305's recommended delay).
const CONNECT_STAGGER: Duration = Duration::from_millis(250);
/// How long a duplicate connection stays open in any case, for requests
/// that are on their way to either side.
const DUPLICATE_GRACE: Duration = Duration::from_secs(2);
/// How much longer it stays while a request on it is open: longer than any
/// request may take (moving a chat, 15 min). One that never ends doesn't
/// keep it.
const DUPLICATE_LIMIT: Duration = Duration::from_secs(20 * 60);
/// How long a pairing waits for the joiner to have its answer.
const PAIRED_WAIT: Duration = Duration::from_secs(2);
/// How long requests wait to hear whether an older connection is still
/// there. Below the grace period, so what goes out on the new one before
/// has time to finish.
const ANSWER_WAIT: Duration = Duration::from_secs(1);

/// Where and whether to listen.
#[derive(Debug, Clone)]
pub struct QuicConfig {
    /// Default `[::]:0`: every network, with a port the OS picks at random.
    /// Restricting it to one address (a VPN address) is the user's choice;
    /// persisting the port so it stays the same is the app's job.
    pub bind: SocketAddr,
    /// Phones don't listen (D9): they only connect out.
    pub listen: bool,
    /// It listens only while the app says so ([`QuicMesh::set_listening`]):
    /// a Mac, which needs it only now and then (D9).
    pub on_demand: bool,
    /// The port was given for this run: [`QuicMesh::set_port`] refuses.
    pub fixed_port: bool,
    /// Handshakes in flight at once; more are refused.
    pub max_handshakes: usize,
    /// How connections are kept up. Tests shorten it.
    pub pace: Pace,
}

/// How often a quiet connection is checked, and how long the other device
/// may take to answer.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// While both devices are in use.
    pub every: Duration,
    pub within: Duration,
    /// While the other device rests. Its own timers stand still while it
    /// sleeps, so it can't check; each check wakes it.
    pub resting_every: Duration,
    pub resting_within: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Pace {
            every: Duration::from_secs(5),
            within: Duration::from_secs(10),
            // Below the two minutes after which some routers forget a
            // silent UDP connection.
            resting_every: Duration::from_secs(110),
            resting_within: Duration::from_secs(45),
        }
    }
}

impl QuicConfig {
    pub fn listener(bind: SocketAddr) -> Self {
        Self {
            bind,
            listen: true,
            on_demand: false,
            fixed_port: false,
            max_handshakes: 32,
            pace: Pace::default(),
        }
    }

    /// Doesn't listen until [`QuicMesh::set_listening`] says so.
    pub fn on_demand(bind: SocketAddr) -> Self {
        Self {
            listen: false,
            on_demand: true,
            ..Self::listener(bind)
        }
    }

    pub fn outgoing_only(bind: SocketAddr) -> Self {
        Self {
            listen: false,
            ..Self::listener(bind)
        }
    }
}

impl Default for QuicConfig {
    fn default() -> Self {
        Self::listener(SocketAddr::from(([0u16; 8], 0)))
    }
}

/// Counted events, for tests and the devices screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuicStats {
    /// Authenticated connections to pinned devices (both directions).
    pub connections: u64,
    /// Handshakes refused because too many were in flight.
    pub handshakes_refused: u64,
    /// Handshakes that failed or timed out (unknown keys land here).
    pub handshakes_failed: u64,
    pub pairing_failures: u64,
    /// Outgoing connection attempts (one per address tried).
    pub connect_attempts: u64,
    /// Streams reset for being malformed or too large.
    pub frames_rejected: u64,
}

#[derive(Debug, Default)]
struct Counters {
    connections: AtomicU64,
    handshakes_refused: AtomicU64,
    handshakes_failed: AtomicU64,
    pairing_failures: AtomicU64,
    connect_attempts: AtomicU64,
    frames_rejected: AtomicU64,
}

fn bump(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

/// The connection used with a device.
struct Used {
    link: Link,
    /// The device that opened it.
    opener: DeviceId,
    /// Set while an older connection is asked whether it's still there:
    /// ends when that's settled, and how long requests wait for it.
    asking: Option<(watch::Receiver<()>, Instant)>,
}

/// A connection, and whether this device checked the other's version on it.
#[derive(Clone)]
struct Link {
    conn: Connection,
    check: VersionCheck,
    requests: Requests,
}

impl Link {
    fn new(conn: Connection) -> Self {
        Self {
            conn,
            check: VersionCheck::default(),
            requests: Requests::default(),
        }
    }
}

/// The requests open on a connection, from either side.
#[derive(Clone, Default)]
struct Requests(Arc<watch::Sender<usize>>);

impl Requests {
    /// Counts one until the result is dropped.
    fn begin(&self) -> OpenRequest {
        self.0.send_modify(|open| *open += 1);
        OpenRequest(self.clone())
    }

    #[cfg(test)]
    async fn none_open(&self) {
        let _ = self.0.subscribe().wait_for(|open| *open == 0).await;
    }
}

struct OpenRequest(Requests);

impl Drop for OpenRequest {
    fn drop(&mut self) {
        self.0.0.send_modify(|open| *open -= 1);
    }
}

/// A request on its way. When nobody waits for the answer any more, its
/// stream is taken back: QUIC would go on sending what got lost, and the
/// other device would do it after the user was told that it failed.
struct Unanswered(Option<quinn::SendStream>);

impl Drop for Unanswered {
    fn drop(&mut self) {
        if let Some(send) = &mut self.0 {
            let _ = send.reset(VarInt::from_u32(0));
        }
    }
}

struct Inner {
    /// The accept loop panics at the next device that connects.
    #[cfg(test)]
    panics: std::sync::atomic::AtomicBool,
    endpoint: Endpoint,
    /// Replaced when this device gets a new key ([`QuicMesh::replace_identity`]).
    identity: RwLock<Arc<DeviceIdentity>>,
    fixed_port: bool,
    /// Ports added since the start ([`QuicMesh::set_port`]), newest last.
    /// The first one keeps answering, for devices that don't know the new
    /// one yet, and makes every outgoing connection.
    added: Mutex<Vec<Endpoint>>,
    /// The only addresses that answer; empty for all ("Reachable on", D9).
    reach: RwLock<Vec<IpAddr>>,
    /// Whether it listens now. Held while the endpoint's server side is
    /// replaced, so a new key and a change of this can't cross.
    listen: Mutex<bool>,
    on_demand: bool,
    trust: TrustStore,
    pairing: PairingState,
    peers: Mutex<HashMap<DeviceId, Vec<SocketAddr>>>,
    /// The one connection per device that requests go out on.
    conns: Mutex<HashMap<DeviceId, Used>>,
    /// Every connection that is served, duplicates about to close included.
    open: Mutex<Vec<(DeviceId, Connection)>>,
    /// The duplicate of each device that waits for its open requests. Only
    /// the newest does, so a device that dials over and over can't pile
    /// them up.
    waiting: Mutex<HashMap<DeviceId, Connection>>,
    /// One outgoing dial per device at a time.
    dials: Mutex<HashMap<DeviceId, Arc<tokio::sync::Mutex<()>>>>,
    handshakes_by_ip: Arc<Mutex<HashMap<IpAddr, usize>>>,
    offline: OfflineTracker,
    inbox: mpsc::Sender<Incoming>,
    transport: Arc<TransportConfig>,
    handshakes: Arc<Semaphore>,
    /// Unpinned connections running the pairing exchange at once.
    pairing_slots: Arc<Semaphore>,
    farewell: watch::Sender<Farewell>,
    pace: Pace,
    /// Whether this device rests ([`Mesh::set_resting`]).
    rests: watch::Sender<bool>,
    /// The connected devices that said they rest.
    resting: watch::Sender<BTreeSet<DeviceId>>,
    counters: Counters,
}

#[derive(Clone)]
pub struct QuicMesh {
    inner: Arc<Inner>,
}

impl fmt::Debug for QuicMesh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QuicMesh")
            .field("id", &self.inner.identity().id())
            .finish_non_exhaustive()
    }
}

fn setup_err(e: impl fmt::Display) -> MeshError {
    MeshError::Setup(e.to_string())
}

fn transport_config() -> TransportConfig {
    let mut t = TransportConfig::default();
    t.max_idle_timeout(Some(VarInt::from_u32(IDLE_TIMEOUT_MS).into()));
    // `keep` does it, at a pace that can change.
    t.keep_alive_interval(None);
    t.max_concurrent_bidi_streams(VarInt::from_u32(MAX_STREAMS));
    t.max_concurrent_uni_streams(VarInt::from_u32(0));
    let window = u32::try_from(MAX_MESSAGE_BYTES + 64 * 1024).unwrap_or(u32::MAX);
    t.stream_receive_window(VarInt::from_u32(window));
    t.receive_window(VarInt::from_u32(window.saturating_mul(4)));
    // Only for `probe`. A device that doesn't take them is an older version,
    // which keeps the connection up itself.
    t.datagram_receive_buffer_size(Some(1024));
    t
}

/// The device behind an authenticated connection.
fn connection_peer(conn: &Connection) -> Option<DeviceId> {
    let any = conn.peer_identity()?;
    let certs = any.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    tls::peer_id(&certs)
}

fn exporter(conn: &Connection) -> Result<[u8; 32], MeshError> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, EXPORTER_LABEL, b"")
        .map_err(|_| MeshError::Setup("TLS exporter unavailable".into()))?;
    Ok(out)
}

/// QUIC carries TLS alerts as transport error codes 0x100..=0x1ff.
fn is_crypto(code: quinn::TransportErrorCode) -> bool {
    (0x100..0x200).contains(&u64::from(code))
}

/// TLS failures are authentication failures; everything else on connect
/// means the device isn't reachable.
fn connection_error(peer: DeviceId, e: &ConnectionError) -> MeshError {
    match e {
        // Our verifier refused their key (a substituted key, a MITM).
        ConnectionError::TransportError(t) if is_crypto(t.code) => MeshError::Authentication(peer),
        ConnectionError::TransportError(_) => MeshError::Protocol(e.to_string()),
        // They refused ours: we aren't pinned there (any more).
        ConnectionError::ConnectionClosed(c) if is_crypto(c.error_code) => {
            MeshError::NotPaired(peer)
        }
        ConnectionError::ApplicationClosed(c)
            if c.error_code == VarInt::from_u32(CLOSE_NOT_PAIRED)
                || c.error_code == VarInt::from_u32(CLOSE_REVOKED)
                || c.error_code == VarInt::from_u32(CLOSE_DISMISSED) =>
        {
            MeshError::NotPaired(peer)
        }
        ConnectionError::ApplicationClosed(c)
            if c.error_code == VarInt::from_u32(CLOSE_PAIRING_FAILED) =>
        {
            MeshError::Pairing(PairingError::WrongSecret)
        }
        ConnectionError::ApplicationClosed(c)
            if c.error_code == VarInt::from_u32(CLOSE_REMOVED) =>
        {
            MeshError::Pairing(PairingError::Removed)
        }
        _ => MeshError::Offline(peer),
    }
}

fn server_config(
    identity: &DeviceIdentity,
    trust: &TrustStore,
    pairing: &PairingState,
    transport: &Arc<TransportConfig>,
) -> Result<quinn::ServerConfig, MeshError> {
    let tls = tls::server_config(identity, trust.clone(), pairing.clone())?;
    let crypto = QuicServerConfig::try_from(tls).map_err(setup_err)?;
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    server.transport_config(transport.clone());
    server
        .max_incoming(256)
        .incoming_buffer_size(64 * 1024)
        .incoming_buffer_size_total(4 << 20);
    Ok(server)
}

impl QuicMesh {
    /// Binds the socket and, if listening, starts accepting connections.
    pub async fn start(
        identity: DeviceIdentity,
        trust: TrustStore,
        config: QuicConfig,
    ) -> Result<(Self, mpsc::Receiver<Incoming>), MeshError> {
        let pairing = PairingState::default();
        let transport = Arc::new(transport_config());
        let server = config
            .listen
            .then(|| server_config(&identity, &trust, &pairing, &transport))
            .transpose()?;
        let endpoint = port::endpoint(server, config.bind).map_err(setup_err)?;

        let (tx, rx) = mpsc::channel(INBOX);
        let inner = Arc::new(Inner {
            #[cfg(test)]
            panics: Default::default(),
            endpoint: endpoint.clone(),
            fixed_port: config.fixed_port,
            added: Mutex::default(),
            reach: RwLock::default(),
            identity: RwLock::new(Arc::new(identity)),
            listen: Mutex::new(config.listen),
            on_demand: config.on_demand,
            trust,
            pairing,
            peers: Mutex::new(HashMap::new()),
            conns: Mutex::new(HashMap::new()),
            open: Mutex::new(Vec::new()),
            waiting: Mutex::new(HashMap::new()),
            dials: Mutex::new(HashMap::new()),
            handshakes_by_ip: Arc::new(Mutex::new(HashMap::new())),
            offline: OfflineTracker::default(),
            inbox: tx,
            transport,
            handshakes: Arc::new(Semaphore::new(config.max_handshakes.max(1))),
            pairing_slots: Arc::new(Semaphore::new(MAX_PAIRING_CONNECTIONS)),
            farewell: watch::channel(None).0,
            pace: config.pace,
            rests: watch::channel(false).0,
            resting: watch::channel(BTreeSet::new()).0,
            counters: Counters::default(),
        });
        if config.listen || config.on_demand {
            accept(endpoint, Arc::downgrade(&inner));
        }
        Ok((Self { inner }, rx))
    }

    pub fn trust(&self) -> &TrustStore {
        &self.inner.trust
    }

    pub fn local_addr(&self) -> Result<SocketAddr, MeshError> {
        self.inner.endpoint.local_addr().map_err(setup_err)
    }

    /// Whether other devices can connect to this one.
    pub fn is_listening(&self) -> bool {
        *self.inner.listening()
    }

    /// Whether this mesh listens only while it's told to.
    pub fn listens_on_demand(&self) -> bool {
        self.inner.on_demand
    }

    /// Starts or stops answering devices that connect, on the same port.
    /// Connections that are open stay. Only for [`QuicConfig::on_demand`].
    pub fn set_listening(&self, listen: bool) -> Result<(), MeshError> {
        let inner = &self.inner;
        if !inner.on_demand {
            return Err(MeshError::Setup("listening is fixed for this mesh".into()));
        }
        let mut now = inner.listening();
        if *now == listen {
            return Ok(());
        }
        let server = listen
            .then(|| {
                server_config(
                    &inner.identity(),
                    &inner.trust,
                    &inner.pairing,
                    &inner.transport,
                )
            })
            .transpose()?;
        for endpoint in inner.endpoints() {
            endpoint.set_server_config(server.clone());
        }
        *now = listen;
        Ok(())
    }

    /// Addresses to put in a pairing link: the bound address, or every
    /// usable interface address when bound to all networks.
    pub fn reachable_addrs(&self) -> Result<Vec<SocketAddr>, MeshError> {
        let local = self.local_addr()?;
        let port = self.port()?;
        if !local.ip().is_unspecified() {
            return Ok(vec![SocketAddr::new(local.ip(), port)]);
        }
        let v6 = local.is_ipv6();
        Ok(local_addresses()
            .into_iter()
            .filter(|a| v6 || a.ip.is_ipv4())
            .filter(|a| self.inner.answers_on(Some(a.ip)))
            .map(|a| SocketAddr::new(a.ip, port))
            .collect())
    }

    /// The port other devices are told: the newest one.
    pub fn port(&self) -> Result<u16, MeshError> {
        let added = self.inner.added();
        let endpoint = added.last().unwrap_or(&self.inner.endpoint);
        Ok(endpoint.local_addr().map_err(setup_err)?.port())
    }

    /// Whether the port was given for this run.
    pub fn has_fixed_port(&self) -> bool {
        self.inner.fixed_port
    }

    /// The one address it was bound to, if it wasn't every network. Then
    /// [`QuicMesh::set_reach`] changes nothing.
    pub fn bound_to(&self) -> Option<IpAddr> {
        let ip = self.local_addr().ok()?.ip();
        (!ip.is_unspecified()).then_some(ip)
    }

    /// Answers only devices that connect to one of these addresses of this
    /// device; empty for all of them ("Reachable on", D9). A handshake on
    /// any other gets no answer, and an address that is gone (a VPN that is
    /// down) opens no other. Open connections stay, and connecting out
    /// isn't affected.
    pub fn set_reach(&self, only: Vec<IpAddr>) {
        let mut reach = self.inner.reach.write().unwrap_or_else(|e| e.into_inner());
        *reach = only.into_iter().map(|ip| ip.to_canonical()).collect();
    }

    /// Answers on `port` too and tells it to others from now on. Earlier
    /// ports keep answering until this mesh ends, so a device that doesn't
    /// know the new one yet still gets through. Fails when it's taken.
    pub fn set_port(&self, port: u16) -> Result<(), MeshError> {
        let inner = &self.inner;
        if inner.fixed_port {
            return Err(MeshError::Setup("the port is fixed for this mesh".into()));
        }
        // Held throughout: listening must not change in between.
        let listening = inner.listening();
        let mut added = inner.added();
        let has = |e: &Endpoint| e.local_addr().is_ok_and(|a| a.port() == port);
        if added.last().map_or_else(|| has(&inner.endpoint), has) {
            return Ok(());
        }
        if has(&inner.endpoint) {
            // Back to the first one: the others answered only in between.
            for endpoint in added.drain(..) {
                endpoint.close(VarInt::from_u32(CLOSE_SHUTDOWN), b"");
            }
            return Ok(());
        }
        if let Some(at) = added.iter().position(has) {
            let endpoint = added.remove(at);
            added.push(endpoint);
            return Ok(());
        }
        if !*listening && !inner.on_demand {
            return Err(MeshError::Setup("this mesh doesn't listen".into()));
        }
        let server = listening
            .then(|| {
                server_config(
                    &inner.identity(),
                    &inner.trust,
                    &inner.pairing,
                    &inner.transport,
                )
            })
            .transpose()?;
        let ip = inner.endpoint.local_addr().map_err(setup_err)?.ip();
        let endpoint = port::endpoint(None, SocketAddr::new(ip, port)).map_err(setup_err)?;
        endpoint.set_server_config(server);
        accept(endpoint.clone(), Arc::downgrade(inner));
        added.push(endpoint);
        Ok(())
    }

    /// Opens the pairing window (ten minutes, one use) and returns the link
    /// for the QR code.
    pub fn open_pairing(&self, addrs: Vec<SocketAddr>) -> PairingLink {
        self.inner.pairing.open(self.inner.identity().id(), addrs)
    }

    pub fn close_pairing(&self) {
        self.inner.pairing.close();
    }

    /// When the open pairing window ends; `None` once it was used or
    /// closed.
    pub fn pairing_window(&self) -> watch::Receiver<Option<Instant>> {
        self.inner.pairing.window()
    }

    /// Where to reach a pinned device. Replaces earlier addresses.
    pub fn set_peer_addrs(&self, id: DeviceId, addrs: Vec<SocketAddr>) {
        {
            let mut peers = lock(&self.inner.peers);
            peers.insert(id, addrs);
        }
    }

    /// Unpins a device and drops its connections.
    pub fn revoke(&self, id: &DeviceId) {
        self.inner.trust.revoke(id);
        {
            let mut conns = lock(&self.inner.conns);
            conns.remove(id);
        }
        self.inner.end_open(Some(id), CLOSE_REVOKED);
    }

    /// Like [`QuicMesh::remove`], and tells the device in the closing of
    /// its connection, if it has one, who removed it. That's one packet on
    /// its way out: nothing waits for it, and nothing it sends counts any
    /// more.
    pub fn dismiss(&self, id: &DeviceId, by: &str) {
        self.inner.trust.remove(id);
        if let Some(Link { conn, .. }) = self.inner.cached(id) {
            let by: String = by.chars().take(MAX_FAREWELL).collect();
            conn.close(VarInt::from_u32(CLOSE_DISMISSED), by.as_bytes());
        }
        self.revoke(id);
    }

    /// What the last device to dismiss this one said.
    pub fn farewells(&self) -> watch::Receiver<Farewell> {
        self.inner.farewell.subscribe()
    }

    /// Unpins a device for good: no pairing brings its key back.
    pub fn remove(&self, id: &DeviceId) {
        self.inner.trust.remove(id);
        self.revoke(id);
    }

    /// Goes on with a new key, on the same socket and port. Every device
    /// this one was paired with knows the old key, so all pins,
    /// connections and the pairing window go; each device pairs again.
    pub fn replace_identity(&self, identity: DeviceIdentity) -> Result<(), MeshError> {
        let inner = &self.inner;
        // Built first: on a failure the old key stays in use whole.
        let listening = inner.listening();
        let server = listening
            .then(|| server_config(&identity, &inner.trust, &inner.pairing, &inner.transport))
            .transpose()?;
        inner.pairing.close();
        // The key first: a device that proved the secret just before, and
        // is trusted only after everyone was unpinned, then finds another
        // key here and is dropped again (`serve_pairing`).
        match inner.identity.write() {
            Ok(mut slot) => *slot = Arc::new(identity),
            Err(poisoned) => *poisoned.into_inner() = Arc::new(identity),
        }
        inner.trust.unpin_all();
        if let Some(server) = server {
            for endpoint in inner.endpoints() {
                endpoint.set_server_config(Some(server.clone()));
            }
        }
        drop(listening);
        {
            let mut conns = lock(&inner.conns);
            conns.clear();
        }
        inner.end_open(None, CLOSE_SHUTDOWN);
        {
            let mut peers = lock(&inner.peers);
            peers.clear();
        }
        Ok(())
    }

    pub fn stats(&self) -> QuicStats {
        let c = &self.inner.counters;
        let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
        QuicStats {
            connections: get(&c.connections),
            handshakes_refused: get(&c.handshakes_refused),
            handshakes_failed: get(&c.handshakes_failed),
            pairing_failures: get(&c.pairing_failures),
            connect_attempts: get(&c.connect_attempts),
            frames_rejected: get(&c.frames_rejected),
        }
    }

    /// Closes every connection and the socket.
    pub async fn close(&self) {
        let endpoints = self.inner.endpoints();
        for endpoint in &endpoints {
            endpoint.close(VarInt::from_u32(CLOSE_SHUTDOWN), b"");
        }
        {
            let mut conns = lock(&self.inner.conns);
            conns.clear();
        }
        let _ = timeout(Duration::from_secs(1), async {
            for endpoint in &endpoints {
                endpoint.wait_idle().await;
            }
        })
        .await;
    }

    /// Pairs with the device that showed `link`.
    pub async fn pair(&self, link: &PairingLink) -> Result<(), MeshError> {
        let inner = &self.inner;
        let me = inner.identity().id();
        let listener = link.listener;
        let conn = inner
            .connect_any(listener, &link.addrs)
            .await
            .map_err(|e| match e {
                // An unpinned key is only let in while the window is open.
                MeshError::NotPaired(_) => PairingError::WindowClosed.into(),
                other => other,
            })?;
        let exchange = async {
            let binding = exporter(&conn)?;
            let mine = proof(link.secret(), Role::Joiner, &binding, &me, &listener);
            let (mut send, mut recv) = conn
                .open_bi()
                .await
                .map_err(|e| connection_error(listener, &e))?;
            let mut frame = Vec::with_capacity(33);
            frame.push(KIND_PAIR);
            frame.extend_from_slice(&mine);
            send.write_all(&frame)
                .await
                .map_err(|e| MeshError::Protocol(e.to_string()))?;
            let _ = send.finish();
            let reply = recv.read_to_end(32).await.map_err(|_| {
                conn.close_reason()
                    .map(|e| connection_error(listener, &e))
                    .unwrap_or(PairingError::WrongSecret.into())
            })?;
            if !verify_proof(
                link.secret(),
                Role::Listener,
                &binding,
                &me,
                &listener,
                &reply,
            ) {
                return Err(PairingError::ListenerNotProven.into());
            }
            Ok(())
        };
        match timeout(PAIRING_TIMEOUT, exchange).await {
            Ok(Ok(())) => {
                inner.trust.paired(listener);
                self.set_peer_addrs(listener, link.addrs.clone());
                // Not if it was revoked meanwhile, or removed for good.
                inner
                    .register(listener, conn, me, me, false)
                    .map(|_| ())
                    .ok_or(MeshError::NotTrusted(listener))
            }
            Ok(Err(e)) => {
                conn.close(VarInt::from_u32(CLOSE_PAIRING_FAILED), b"");
                // In TLS 1.3 the server checks our certificate after our
                // side of the handshake is done, so its refusal of an
                // unpinned key (window closed) arrives here.
                Err(match e {
                    MeshError::NotPaired(_) => PairingError::WindowClosed.into(),
                    other => other,
                })
            }
            Err(_) => {
                conn.close(VarInt::from_u32(CLOSE_PAIRING_FAILED), b"");
                Err(MeshError::Timeout)
            }
        }
    }

    async fn call(
        &self,
        to: DeviceId,
        kind: u8,
        body: Vec<u8>,
        deadline: Duration,
    ) -> Result<(Vec<u8>, VersionCheck), MeshError> {
        check_size(&body)?;
        let inner = &self.inner;
        if !inner.trust.may_connect(&to) {
            return Err(MeshError::NotTrusted(to));
        }
        // A device that's offline fails at once, unless it connected in
        // since: `connection` checks for that first.
        let mut asked = None;
        let answer = timeout(deadline, async {
            let Link {
                conn,
                check,
                requests,
            } = inner.connection(to).await?;
            asked = Some(conn.clone());
            let _open = requests.begin();
            let (send, mut recv) = conn.open_bi().await.map_err(|e| connection_error(to, &e))?;
            let mut send = Unanswered(Some(send));
            let lost = |conn: &Connection, fallback: String| {
                conn.close_reason()
                    .map(|e| connection_error(to, &e))
                    .unwrap_or(MeshError::Protocol(fallback))
            };
            if let Some(send) = &mut send.0 {
                send.write_all(&[kind])
                    .await
                    .map_err(|e| lost(&conn, e.to_string()))?;
                send.write_all(&body)
                    .await
                    .map_err(|e| lost(&conn, e.to_string()))?;
                let _ = send.finish();
            }
            let reply = recv
                .read_to_end(MAX_MESSAGE_BYTES)
                .await
                .map_err(|e| match e {
                    quinn::ReadToEndError::TooLong => MeshError::TooLarge {
                        size: MAX_MESSAGE_BYTES + 1,
                        max: MAX_MESSAGE_BYTES,
                    },
                    other => lost(&conn, other.to_string()),
                })?;
            send.0 = None;
            Ok((reply, check))
        })
        .await;
        answer.unwrap_or_else(|_| {
            // Slow, or gone without a word: a device that crashed can't say
            // so, and while this one rests nothing else would find out. The
            // next request then gets a new connection.
            if let Some(conn) = asked {
                // A resting device may take long to wake.
                let within = if inner.resting.borrow().contains(&to) {
                    inner.pace.resting_within
                } else {
                    inner.pace.within
                };
                tokio::spawn(async move { ask(&conn, within).await });
            }
            Err(MeshError::Timeout)
        })
    }

    #[doc(hidden)]
    /// For tests: connections not ended yet, duplicates included.
    pub fn open_connections(&self) -> usize {
        let endpoints = self.inner.endpoints();
        endpoints.iter().map(Endpoint::open_connections).sum()
    }

    #[doc(hidden)]
    /// Test hook: sends a raw stream (any kind byte, any size) to a pinned
    /// device and returns the reply, to attack the frame parser.
    pub async fn send_raw_frame(&self, to: DeviceId, frame: Vec<u8>) -> Result<Vec<u8>, MeshError> {
        let Link { conn, .. } = self.inner.connection(to).await?;
        let (mut send, mut recv) = conn.open_bi().await.map_err(|e| connection_error(to, &e))?;
        send.write_all(&frame)
            .await
            .map_err(|e| MeshError::Protocol(e.to_string()))?;
        let _ = send.finish();
        recv.read_to_end(MAX_MESSAGE_BYTES)
            .await
            .map_err(|e| MeshError::Protocol(e.to_string()))
    }
}

#[async_trait]
impl Mesh for QuicMesh {
    fn local_id(&self) -> DeviceId {
        self.inner.identity().id()
    }

    fn is_checked(&self, to: &DeviceId) -> bool {
        self.inner
            .cached(to)
            .is_some_and(|link| link.check.is_marked())
    }

    fn sign(&self, message: &[u8]) -> Option<crate::Signature> {
        let identity = self.inner.identity();
        Some(crate::Signature {
            certificate: identity.certificate_der(),
            signature: identity.sign(message)?,
        })
    }

    fn set_resting(&self, resting: bool) {
        self.inner
            .rests
            .send_if_modified(|now| std::mem::replace(now, resting) != resting);
    }

    fn resting(&self) -> watch::Receiver<BTreeSet<DeviceId>> {
        self.inner.resting.subscribe()
    }

    async fn check_connections(&self) {
        self.inner.offline.clear_all();
        let open: Vec<Connection> = lock(&self.inner.open)
            .iter()
            .map(|(_, conn)| conn.clone())
            .collect();
        let mut asked = tokio::task::JoinSet::new();
        for conn in open {
            asked.spawn(async move { ask(&conn, CHECK_WITHIN).await });
        }
        while asked.join_next().await.is_some() {}
    }

    async fn request_with_check(
        &self,
        to: DeviceId,
        body: Vec<u8>,
        deadline: Duration,
    ) -> Result<(Vec<u8>, VersionCheck), MeshError> {
        self.call(to, KIND_REQUEST, body, deadline).await
    }

    async fn send(&self, to: DeviceId, body: Vec<u8>, deadline: Duration) -> Result<(), MeshError> {
        self.call(to, KIND_ONE_WAY, body, deadline)
            .await
            .map(|_| ())
    }
}

/// Answers what connects to `endpoint` until it closes, also after a panic
/// in one of the rounds: nobody could reach this device any more otherwise.
fn accept(endpoint: Endpoint, inner: std::sync::Weak<Inner>) {
    tokio::spawn(supervised(move || {
        accept_loop(endpoint.clone(), inner.clone())
    }));
}

async fn accept_loop(endpoint: Endpoint, weak: std::sync::Weak<Inner>) {
    while let Some(incoming) = endpoint.accept().await {
        let Some(inner) = weak.upgrade() else {
            incoming.refuse();
            break;
        };
        #[cfg(test)]
        if inner.panics.swap(false, Ordering::SeqCst) {
            panic!("as a test asked");
        }
        // Not an address the user chose: no answer, as if nothing listened.
        if !inner.answers_on(incoming.local_ip()) {
            incoming.ignore();
            continue;
        }
        // Stateless retry first: a spoofed source address never gets a
        // handshake (and no handshake state is kept for it).
        if !incoming.remote_address_validated() && incoming.may_retry() {
            let _ = incoming.retry();
            continue;
        }
        let Some(per_ip) = IpSlot::take(&inner.handshakes_by_ip, incoming.remote_address().ip())
        else {
            bump(&inner.counters.handshakes_refused);
            incoming.refuse();
            continue;
        };
        let Ok(permit) = inner.handshakes.clone().try_acquire_owned() else {
            bump(&inner.counters.handshakes_refused);
            incoming.refuse();
            continue;
        };
        tokio::spawn(async move {
            let _permit = permit;
            let _per_ip = per_ip;
            // With the key it's registered for: the endpoint would use the
            // one it had when the first packet came.
            let identity = inner.identity();
            let me = identity.id();
            let config = server_config(&identity, &inner.trust, &inner.pairing, &inner.transport);
            let Ok(config) = config else {
                bump(&inner.counters.handshakes_failed);
                incoming.refuse();
                return;
            };
            let handshake = async { incoming.accept_with(Arc::new(config))?.await };
            match timeout(HANDSHAKE_TIMEOUT, handshake).await {
                Ok(Ok(conn)) => inner.on_connection(conn, me),
                _ => bump(&inner.counters.handshakes_failed),
            }
        });
    }
}

impl Inner {
    fn added(&self) -> std::sync::MutexGuard<'_, Vec<Endpoint>> {
        lock(&self.added)
    }

    fn endpoints(&self) -> Vec<Endpoint> {
        let mut all = vec![self.endpoint.clone()];
        all.extend(self.added().iter().cloned());
        all
    }

    /// Whether a device that connects to `ip` here gets an answer. An
    /// unknown address is one the user didn't choose.
    fn answers_on(&self, ip: Option<IpAddr>) -> bool {
        let bound = self.endpoint.local_addr().map(|a| a.ip());
        if bound.is_ok_and(|ip| !ip.is_unspecified()) {
            return true;
        }
        let reach = self.reach.read().unwrap_or_else(|e| e.into_inner());
        reach.is_empty() || ip.is_some_and(|ip| reach.contains(&ip.to_canonical()))
    }

    fn listening(&self) -> std::sync::MutexGuard<'_, bool> {
        lock(&self.listen)
    }

    fn identity(&self) -> Arc<DeviceIdentity> {
        self.identity
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn client_config(&self, expected: DeviceId) -> Result<quinn::ClientConfig, MeshError> {
        let tls = tls::client_config(&self.identity(), expected)?;
        let crypto = QuicClientConfig::try_from(tls).map_err(setup_err)?;
        let mut config = quinn::ClientConfig::new(Arc::new(crypto));
        config.transport_config(self.transport.clone());
        Ok(config)
    }

    /// Tries the addresses in order, each [`CONNECT_STAGGER`] after the
    /// one before or as soon as it failed, and keeps the first connection
    /// (RFC 8305), all within [`CONNECT_TIMEOUT`]: an address that doesn't
    /// answer never keeps the next ones from being tried. A device that
    /// refuses this one's key ends the attempt; another key at an address
    /// (an old address that's someone else's now) doesn't.
    async fn connect_any(
        &self,
        to: DeviceId,
        addrs: &[SocketAddr],
    ) -> Result<Connection, MeshError> {
        let config = self.client_config(to)?;
        let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
        let mut pending = addrs.iter().copied();
        let mut attempts = tokio::task::JoinSet::new();
        let mut next = Some(tokio::time::Instant::now());
        let mut last = MeshError::Offline(to);
        loop {
            if attempts.is_empty() && next.is_none() {
                break;
            }
            tokio::select! {
                () = tokio::time::sleep_until(next.unwrap_or(deadline)), if next.is_some() => {
                    match pending.next() {
                        Some(addr) => {
                            bump(&self.counters.connect_attempts);
                            // An IP as the server name: rustls sends no SNI for it.
                            if let Ok(connecting) = self.endpoint.connect_with(
                                config.clone(),
                                addr,
                                &addr.ip().to_string(),
                            ) {
                                attempts.spawn(connecting);
                                next = Some(tokio::time::Instant::now() + CONNECT_STAGGER);
                            }
                        }
                        None => next = None,
                    }
                }
                Some(done) = attempts.join_next(), if !attempts.is_empty() => {
                    match done {
                        Ok(Ok(conn)) => return Ok(conn),
                        Ok(Err(e)) => {
                            let e = connection_error(to, &e);
                            if matches!(e, MeshError::NotPaired(_)) {
                                return Err(e);
                            }
                            // A wrong key says more than no answer.
                            if !matches!(last, MeshError::Authentication(_)) {
                                last = e;
                            }
                        }
                        Err(_) => {}
                    }
                    if next.is_some() {
                        next = Some(tokio::time::Instant::now());
                    }
                }
                () = tokio::time::sleep_until(deadline) => {
                    if matches!(last, MeshError::Authentication(_)) {
                        break;
                    }
                    return Err(MeshError::Offline(to));
                }
            }
        }
        Err(last)
    }

    fn cached(&self, to: &DeviceId) -> Option<Link> {
        let conns = lock(&self.conns);
        conns
            .get(to)
            .map(|used| used.link.clone())
            .filter(|link| link.conn.close_reason().is_none())
    }

    /// Closes every open connection with `peer`, or with all devices.
    fn end_open(&self, peer: Option<&DeviceId>, code: u32) {
        let open = lock(&self.open);
        for (id, conn) in open.iter() {
            if peer.is_none_or(|peer| peer == id) {
                conn.close(VarInt::from_u32(code), b"");
            }
        }
    }

    /// The connection a request goes out on, if there is one. While an
    /// older one is asked whether it's still there, waits a moment for the
    /// answer: when both devices dialed at once, the other one is about to
    /// close the new one.
    async fn settled(&self, to: &DeviceId) -> Option<Link> {
        let link = self.cached(to)?;
        let asking = {
            let conns = lock(&self.conns);
            conns.get(to).and_then(|used| used.asking.clone())
        };
        let Some((mut done, until)) = asking else {
            return Some(link);
        };
        let _ = timeout_at(until, done.changed()).await;
        self.cached(to)
    }

    /// A live connection to a pinned device, opening one if needed. Calls
    /// that arrive while a dial is running wait for it instead of dialing
    /// again.
    async fn connection(self: &Arc<Self>, to: DeviceId) -> Result<Link, MeshError> {
        if let Some(link) = self.settled(&to).await {
            return Ok(link);
        }
        let lock = {
            let mut dials = lock(&self.dials);
            dials.entry(to).or_default().clone()
        };
        let _dialing = lock.lock().await;
        if let Some(link) = self.settled(&to).await {
            return Ok(link);
        }
        // The dial we waited for failed: fail the same way, at once.
        self.offline.check(&to)?;
        let look = self.offline.look();
        let me = self.identity().id();
        let addrs = aitvaras_contain::lock(&self.peers)
            .get(&to)
            .cloned()
            .unwrap_or_default();
        match self.connect_any(to, &addrs).await {
            // Any other connection came in during this dial. `None` if it
            // was revoked meanwhile.
            Ok(conn) => self
                .register(to, conn, me, me, true)
                .ok_or(MeshError::NotTrusted(to)),
            // It connected in while we dialed (it was just starting up,
            // say): that connection counts, the failed dial doesn't.
            Err(_) if let Some(link) = self.cached(&to) => Ok(link),
            Err(e) => {
                self.offline.mark_failed(to, e.clone(), look);
                Err(e)
            }
        }
    }

    /// A device connected in, to this device's key `me`.
    fn on_connection(self: &Arc<Self>, conn: Connection, me: DeviceId) {
        let Some(peer) = connection_peer(&conn) else {
            conn.close(VarInt::from_u32(CLOSE_NOT_PAIRED), b"");
            return;
        };
        if self.trust.may_connect(&peer) {
            self.register(peer, conn, me, peer, false);
        } else if self.pairing.is_open() {
            let Ok(slot) = self.pairing_slots.clone().try_acquire_owned() else {
                bump(&self.counters.pairing_failures);
                conn.close(VarInt::from_u32(CLOSE_PAIRING_FAILED), b"");
                return;
            };
            let inner = self.clone();
            tokio::spawn(async move {
                inner.serve_pairing(conn, me, peer).await;
                drop(slot);
            });
        } else {
            bump(&self.counters.handshakes_failed);
            conn.close(VarInt::from_u32(CLOSE_NOT_PAIRED), b"");
        }
    }

    /// Keeps one connection per device and returns it. When both devices
    /// dialed at once, both sides keep the connection opened by the device
    /// with the smaller id, so they agree without talking; when the same
    /// device opened both, the newer one. The other one is closed after a
    /// grace period, once the requests already on it are done.
    ///
    /// An older connection the rule would keep may be dead: a device that
    /// was killed dials back in while its old connection still looks open
    /// here (#414). Unless `other_is_new`, the new one takes over until the
    /// older one has answered.
    ///
    /// `None`, with `conn` closed, if `peer` isn't trusted any more, or if
    /// this device has another key now than `me`, the one the handshake
    /// used. That's judged under the lock that `revoke` and
    /// `replace_identity` take after they changed it: either this sees the
    /// change, or they find the connection.
    fn register(
        self: &Arc<Self>,
        peer: DeviceId,
        conn: Connection,
        me: DeviceId,
        initiator: DeviceId,
        other_is_new: bool,
    ) -> Option<Link> {
        let revoked = VarInt::from_u32(CLOSE_REVOKED);
        let mut conns = lock(&self.conns);
        if !self.trust.may_connect(&peer) || self.identity().id() != me {
            conn.close(revoked, b"");
            return None;
        }
        bump(&self.counters.connections);
        self.offline.clear(&peer);
        {
            let mut open = lock(&self.open);
            open.push((peer, conn.clone()));
        }
        let link = Link::new(conn);
        tokio::spawn(self.clone().serve(link.clone(), me, peer));
        tokio::spawn(keep(
            link.conn.clone(),
            peer,
            self.pace,
            self.rests.subscribe(),
            self.resting.subscribe(),
        ));
        let new = |asking| Used {
            link: link.clone(),
            opener: initiator,
            asking,
        };
        let other = conns
            .get(&peer)
            .filter(|used| used.link.conn.close_reason().is_none())
            .map(|used| (used.link.clone(), used.opener));
        match other {
            // Both dialed at once: the smaller id's connection wins on both
            // sides.
            Some((old, opener)) if opener < initiator => {
                if other_is_new {
                    tokio::spawn(self.clone().close_duplicate(peer, link, DUPLICATE_LIMIT));
                    return Some(old);
                }
                let (settled, asking) = watch::channel(());
                conns.insert(peer, new(Some((asking, Instant::now() + ANSWER_WAIT))));
                let old = Used {
                    link: old,
                    opener,
                    asking: None,
                };
                tokio::spawn(self.clone().settle(peer, old, link.clone(), settled));
            }
            other => {
                conns.insert(peer, new(None));
                // Same opener twice (an app restart, a re-pair): the old one
                // is usually dead. Or both dialed at once, and the smaller
                // id's connection is this one.
                if let Some((old, _)) = other {
                    tokio::spawn(self.clone().close_duplicate(peer, old, DUPLICATE_LIMIT));
                }
            }
        }
        Some(link)
    }

    /// Goes back to `old`, the connection the rule keeps, once it has
    /// answered, and closes `new`. If `new` is no longer the one in use
    /// (closed, revoked, replaced), `old` is closed instead, as it is
    /// when no answer comes. Drops `settled` when that's decided.
    async fn settle(
        self: Arc<Self>,
        peer: DeviceId,
        old: Used,
        new: Link,
        settled: watch::Sender<()>,
    ) {
        if !timeout(SETTLE_WITHIN, answers(&old.link.conn))
            .await
            .unwrap_or(false)
        {
            old.link.conn.close(VarInt::from_u32(CLOSE_DUPLICATE), b"");
            return;
        }
        let extra = match lock(&self.conns).get_mut(&peer) {
            Some(used) if used.link.conn.stable_id() == new.conn.stable_id() => {
                *used = old;
                new
            }
            _ => old.link,
        };
        drop(settled);
        self.close_duplicate(peer, extra, DUPLICATE_LIMIT).await;
    }

    /// Closes a connection that another one replaced: after the grace
    /// period, or, if the other device still answers on it, once it wasn't
    /// used for that long either (#431), at most `limit` later. Either side
    /// may close it, and both wait: each sees the requests from both.
    async fn close_duplicate(self: Arc<Self>, peer: DeviceId, link: Link, limit: Duration) {
        let conn = &link.conn;
        let grace = Instant::now() + DUPLICATE_GRACE;
        let answered = timeout_at(grace, answers(conn)).await.unwrap_or(false);
        tokio::time::sleep_until(grace).await;
        if answered {
            tokio::select! {
                () = self.unused(peer, &link) => {}
                _ = conn.closed() => {}
                () = tokio::time::sleep(limit) => {}
            }
            {
                let mut waiting = lock(&self.waiting);
                if waiting.get(&peer).map(Connection::stable_id) == Some(conn.stable_id()) {
                    waiting.remove(&peer);
                }
            }
        }
        conn.close(VarInt::from_u32(CLOSE_DUPLICATE), b"");
    }

    /// Waits until no request was open on a duplicate for the grace period:
    /// the last answer may not have been read there yet, and closing would
    /// drop it. While one is open, the duplicate takes the place of any
    /// other of `peer` that waits, which is closed.
    async fn unused(&self, peer: DeviceId, link: &Link) {
        let mut requests = link.requests.0.subscribe();
        loop {
            if *requests.borrow_and_update() > 0 {
                let earlier = lock(&self.waiting).insert(peer, link.conn.clone());
                if let Some(earlier) = earlier
                    && earlier.stable_id() != link.conn.stable_id()
                {
                    earlier.close(VarInt::from_u32(CLOSE_DUPLICATE), b"");
                }
                let _ = requests.wait_for(|open| *open == 0).await;
            }
            // Any request that starts meanwhile, however short.
            if timeout(DUPLICATE_GRACE, requests.changed()).await.is_err() {
                return;
            }
        }
    }

    /// Listener side of pairing, on a connection from an unpinned key. The
    /// only thing such a connection can do is this one exchange.
    async fn serve_pairing(self: Arc<Self>, conn: Connection, me: DeviceId, joiner: DeviceId) {
        let exchange = async {
            let (send, mut recv) = conn.accept_bi().await.ok()?;
            let frame = recv.read_to_end(33).await.ok()?;
            let (&KIND_PAIR, candidate) = frame.split_first()? else {
                return None;
            };
            let binding = exporter(&conn).ok()?;
            // A key removed for good never pairs again. Its device learns
            // that once it proved the secret, and the window stays open
            // for its new key.
            if self.trust.is_removed(&joiner) {
                return self
                    .pairing
                    .proves(&binding, &joiner, candidate)
                    .then_some((send, None));
            }
            let reply = self.pairing.verify(&binding, &joiner, candidate).ok()?;
            Some((send, Some(reply)))
        };
        match timeout(PROOF_WAIT, exchange).await {
            Ok(Some((mut send, Some(reply)))) => {
                // Pinned (or waiting) before the answer, so the joiner's
                // first request is let in.
                self.trust.paired(joiner);
                if self.register(joiner, conn, me, joiner, false).is_none() {
                    // It paired with a key this device doesn't have any more.
                    if self.identity().id() != me {
                        self.trust.revoke(&joiner);
                    }
                    return;
                }
                let _ = timeout(PAIRED_WAIT, send_reply(&mut send, &reply)).await;
            }
            // The stream is kept open until the close: dropped first, it
            // would end the answer, as if there were none.
            Ok(Some((_open, None))) => conn.close(VarInt::from_u32(CLOSE_REMOVED), b""),
            _ => {
                bump(&self.counters.pairing_failures);
                conn.close(VarInt::from_u32(CLOSE_PAIRING_FAILED), b"");
            }
        }
    }

    async fn serve(self: Arc<Self>, link: Link, me: DeviceId, peer: DeviceId) {
        let conn = &link.conn;
        while let Ok((send, recv)) = conn.accept_bi().await {
            let serve = self.clone().serve_stream(conn.clone(), peer, send, recv);
            let open = link.requests.begin();
            tokio::spawn(async move {
                serve.await;
                drop(open);
            });
        }
        if let Some(quinn::ConnectionError::ApplicationClosed(close)) = conn.close_reason()
            && close.error_code == VarInt::from_u32(CLOSE_DISMISSED)
            && self.trust.may_connect(&peer)
        {
            let by = String::from_utf8_lossy(&close.reason);
            let by = by.chars().take(MAX_FAREWELL).collect();
            self.farewell.send_replace(Some(Dismissal {
                from: peer,
                to: me,
                by,
            }));
        }
        {
            let mut conns = lock(&self.conns);
            if conns.get(&peer).map(|used| used.link.conn.stable_id()) == Some(conn.stable_id()) {
                conns.remove(&peer);
            }
        }
        {
            let mut open = lock(&self.open);
            open.retain(|(_, c)| c.stable_id() != conn.stable_id());
            if !open.iter().any(|(id, _)| *id == peer) {
                self.note_rest(peer, false);
            }
        }
    }

    /// What `peer` said over `conn`. It says so on each of its connections,
    /// so the latest word counts, until its last connection ends.
    fn said_rest(&self, conn: &Connection, peer: DeviceId, rests: bool) {
        let open = lock(&self.open);
        if open.iter().any(|(_, c)| c.stable_id() == conn.stable_id()) {
            self.note_rest(peer, rests);
        }
    }

    /// Only with `open` locked, so nothing is noted for a device that just
    /// went.
    fn note_rest(&self, peer: DeviceId, rests: bool) {
        self.resting.send_if_modified(|resting| {
            if rests {
                resting.insert(peer)
            } else {
                resting.remove(&peer)
            }
        });
    }

    async fn serve_stream(
        self: Arc<Self>,
        conn: Connection,
        peer: DeviceId,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
    ) {
        let reject = |send: &mut quinn::SendStream| {
            bump(&self.counters.frames_rejected);
            let _ = send.reset(VarInt::from_u32(RESET_PROTOCOL));
        };
        // Kind byte plus at most MAX_MESSAGE_BYTES of body.
        let Ok(frame) = recv.read_to_end(MAX_MESSAGE_BYTES + 1).await else {
            reject(&mut send);
            return;
        };
        // Revoked while the connection was open.
        if !self.trust.may_connect(&peer) {
            conn.close(VarInt::from_u32(CLOSE_REVOKED), b"");
            return;
        }
        let Some((&kind, body)) = frame.split_first() else {
            reject(&mut send);
            return;
        };
        match kind {
            KIND_REQUEST => {
                let (tx, rx) = oneshot::channel();
                let msg = Incoming {
                    from: peer,
                    body: body.to_vec(),
                    reply: Some(tx),
                };
                if self.inbox.send(msg).await.is_err() {
                    let _ = send.reset(VarInt::from_u32(CLOSE_SHUTDOWN));
                    return;
                }
                match rx.await {
                    Ok(reply) if check_size(&reply).is_ok() => {
                        send_reply(&mut send, &reply).await;
                    }
                    _ => {
                        let _ = send.reset(VarInt::from_u32(RESET_PROTOCOL));
                    }
                }
            }
            KIND_ONE_WAY => {
                let msg = Incoming {
                    from: peer,
                    body: body.to_vec(),
                    reply: None,
                };
                if self.inbox.send(msg).await.is_err() {
                    let _ = send.reset(VarInt::from_u32(CLOSE_SHUTDOWN));
                    return;
                }
                send_reply(&mut send, &[]).await;
            }
            KIND_REST if matches!(body, [0 | 1]) => {
                self.said_rest(&conn, peer, body == [1]);
                send_reply(&mut send, &[]).await;
            }
            // Re-pairing a device this one still pins (it removed us on its
            // side, or lost our proof): same exchange, same window rules.
            KIND_PAIR if self.pairing.is_open() => {
                let reply = exporter(&conn)
                    .ok()
                    .and_then(|binding| self.pairing.verify(&binding, &peer, body).ok());
                match reply {
                    Some(reply) => send_reply(&mut send, &reply).await,
                    None => {
                        bump(&self.counters.pairing_failures);
                        reject(&mut send);
                    }
                }
            }
            _ => reject(&mut send),
        }
    }
}

/// Whether the device at the other end still has this connection. Asks
/// with an empty stream, which every version resets, so it's no request
/// there; waits until that comes or the connection ends.
async fn answers(conn: &Connection) -> bool {
    let Ok((mut send, mut recv)) = conn.open_bi().await else {
        return false;
    };
    let _ = send.finish();
    let _ = recv.read_to_end(0).await;
    conn.close_reason().is_none()
}

/// Frames of the other device so far, each proof that it's there: unlike
/// packets, only ones that decrypted count.
fn heard(conn: &Connection) -> u64 {
    let rx = conn.stats().frame_rx;
    rx.acks + rx.stream + rx.datagram
}

/// Asks whether the device is still there, below the streams: also when
/// they are all taken by slow requests.
async fn probe(conn: &Connection, within: Duration) -> bool {
    let before = heard(conn);
    if conn.send_datagram(vec![0].into()).is_err() {
        // An older version.
        return timeout(within, answers(conn)).await.unwrap_or(false);
    }
    let until = Instant::now() + within;
    while heard(conn) == before {
        if conn.close_reason().is_some() || Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    true
}

/// Ends the connection when no answer comes in time.
async fn ask(conn: &Connection, within: Duration) {
    if !probe(conn, within).await {
        conn.close(VarInt::from_u32(CLOSE_SILENT), b"");
    }
}

/// Keeps one connection up until it ends, and ends it when the other device
/// is gone. While both are in use, either asks after a few quiet seconds.
/// While one rests, only the other asks, and rarely: a sleeping phone's
/// timers stand still, so it couldn't keep its own word.
async fn keep(
    conn: Connection,
    peer: DeviceId,
    pace: Pace,
    mut rests: watch::Receiver<bool>,
    mut resting: watch::Receiver<BTreeSet<DeviceId>>,
) {
    // An older version asks by itself, and its shorter idle timeout counts.
    let asks = conn.max_datagram_size().is_some();
    // What the other device heard about this one over this connection. Told
    // on each, also that it's in use: an older connection may have said it
    // rests.
    let mut told = None;
    // Since when nothing came. Counted through every wake-up below, or a
    // device that sends often could keep a dead one's from being noticed.
    let (mut since, mut before) = (Instant::now(), heard(&conn));
    loop {
        let mine = *rests.borrow_and_update();
        if told != Some(mine) {
            match timeout(pace.within, tell_rest(&conn, mine)).await {
                Ok(()) => told = Some(mine),
                // Gone, or busy: then it's told on the next try.
                Err(_) => ask(&conn, pace.within).await,
            }
            if conn.close_reason().is_some() {
                return;
            }
            continue;
        }
        let theirs = resting.borrow_and_update().contains(&peer);
        let (every, within) = match (theirs, mine) {
            (true, _) => (Some(pace.resting_every), pace.resting_within),
            (false, true) => (None, pace.within),
            (false, false) => (Some(pace.every), pace.within),
        };
        let quiet = async {
            match every.filter(|_| asks) {
                Some(every) => tokio::time::sleep_until(since + every).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            // What a probe carries says nothing; it only must not pile up.
            read = conn.read_datagram() => if read.is_err() { return },
            changed = rests.changed() => if changed.is_err() { return },
            changed = resting.changed() => if changed.is_err() { return },
            () = quiet => {
                if heard(&conn) == before {
                    ask(&conn, within).await;
                }
                (since, before) = (Instant::now(), heard(&conn));
            }
        }
    }
}

/// Tells the other device whether this one rests. An older version resets
/// the stream; that is an answer too.
async fn tell_rest(conn: &Connection, rests: bool) {
    let Ok((mut send, mut recv)) = conn.open_bi().await else {
        return;
    };
    let _ = send.write_all(&[KIND_REST, u8::from(rests)]).await;
    let _ = send.finish();
    let _ = recv.read_to_end(0).await;
}

/// IPv6 hosts usually own a whole /64 (privacy addresses), so they count
/// per /64; IPv4 per address.
fn host_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some() => ip,
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
    }
}

/// A handshake slot for one source host, released on drop.
struct IpSlot {
    map: Arc<Mutex<HashMap<IpAddr, usize>>>,
    ip: IpAddr,
}

impl IpSlot {
    fn take(map: &Arc<Mutex<HashMap<IpAddr, usize>>>, ip: IpAddr) -> Option<Self> {
        let ip = host_key(ip);
        let mut m = lock(map);
        let n = m.entry(ip).or_insert(0);
        if *n >= MAX_HANDSHAKES_PER_IP {
            return None;
        }
        *n += 1;
        Some(Self {
            map: map.clone(),
            ip,
        })
    }
}

impl Drop for IpSlot {
    fn drop(&mut self) {
        {
            let mut m = lock(&self.map);
            if let Some(n) = m.get_mut(&self.ip) {
                *n -= 1;
                if *n == 0 {
                    m.remove(&self.ip);
                }
            }
        }
    }
}

async fn send_reply(send: &mut quinn::SendStream, reply: &[u8]) {
    if send.write_all(reply).await.is_ok() {
        let _ = send.finish();
        // Wait until the peer has the data, so closing right after doesn't
        // cut it off.
        let _ = send.stopped().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A panic while the connections are looked at must not keep a revoked
    /// device connected (#576).
    #[tokio::test]
    async fn a_revoked_device_is_cut_off_after_a_panic_with_the_connections_locked() {
        let any: SocketAddr = ([127, 0, 0, 1], 0).into();
        let start = |config| {
            let id = DeviceIdentity::generate().expect("identity");
            QuicMesh::start(id, TrustStore::new(), config)
        };
        let (server, _rx) = start(QuicConfig::listener(any)).await.expect("server");
        let (phone, _rx_p) = start(QuicConfig::outgoing_only(any)).await.expect("phone");
        let link = server.open_pairing(vec![server.local_addr().expect("addr")]);
        phone.pair(&link).await.expect("pair");
        let conn = phone
            .inner
            .cached(&server.local_id())
            .expect("connected")
            .conn;

        let inner = server.inner.clone();
        std::thread::spawn(move || {
            let _held = (inner.conns.lock(), inner.open.lock(), inner.peers.lock());
            panic!("with the locks held");
        })
        .join()
        .expect_err("panicked");
        assert!(server.inner.conns.is_poisoned() && server.inner.open.is_poisoned());

        server.revoke(&phone.local_id());
        tokio::time::timeout(Duration::from_secs(10), conn.closed())
            .await
            .expect("cut off");
        assert!(server.inner.cached(&phone.local_id()).is_none());
    }

    /// A panic while a device connects doesn't end listening, on the first
    /// port or on one added later.
    #[tokio::test]
    async fn devices_still_get_in_after_a_panic_while_one_connected() {
        let any: SocketAddr = ([127, 0, 0, 1], 0).into();
        let start = |config| {
            let id = DeviceIdentity::generate().expect("identity");
            QuicMesh::start(id, TrustStore::new(), config)
        };
        let (server, _rx) = start(QuicConfig::listener(any)).await.expect("server");
        let free = std::net::UdpSocket::bind(any).expect("port");
        let port = free.local_addr().expect("addr").port();
        drop(free);
        server.set_port(port).expect("second port");
        let first = server.local_addr().expect("addr");
        for at in [first, SocketAddr::new(first.ip(), port)] {
            let (phone, _rx_p) = start(QuicConfig::outgoing_only(any)).await.expect("phone");
            server.inner.panics.store(true, Ordering::SeqCst);
            let link = server.open_pairing(vec![at]);
            phone.pair(&link).await.expect_err("lost to the panic");
            assert!(!server.inner.panics.load(Ordering::SeqCst), "it panicked");
            tokio::time::timeout(Duration::from_secs(20), async {
                while phone.pair(&link).await.is_err() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("listens again");
            assert!(server.trust().is_pinned(&phone.local_id()));
        }
    }

    /// A claim to rest that isn't exactly one is refused and changes
    /// nothing, and a claim over a connection that ended isn't kept.
    #[tokio::test]
    async fn a_malformed_or_late_claim_to_rest_counts_for_nothing() {
        let any: SocketAddr = ([127, 0, 0, 1], 0).into();
        let start = |config| {
            let id = DeviceIdentity::generate().expect("identity");
            QuicMesh::start(id, TrustStore::new(), config)
        };
        let (server, _rx) = start(QuicConfig::listener(any)).await.expect("server");
        let (phone, _rx_p) = start(QuicConfig::outgoing_only(any)).await.expect("phone");
        let link = server.open_pairing(vec![server.local_addr().expect("addr")]);
        phone.pair(&link).await.expect("pair");
        let conn = phone
            .inner
            .cached(&server.local_id())
            .expect("connected")
            .conn;
        let say = async |frame: &[u8]| {
            let (mut send, mut recv) = conn.open_bi().await.expect("stream");
            send.write_all(frame).await.expect("write");
            send.finish().expect("finish");
            recv.read_to_end(0).await.is_ok()
        };
        for frame in [&[KIND_REST][..], &[KIND_REST, 2], &[KIND_REST, 1, 1]] {
            assert!(!say(frame).await, "{frame:?} was taken");
            assert!(server.resting().borrow().is_empty(), "{frame:?} counted");
        }
        assert!(say(&[KIND_REST, 1]).await);
        assert!(server.resting().borrow().contains(&phone.local_id()));

        let theirs = server
            .inner
            .cached(&phone.local_id())
            .expect("connected")
            .conn;
        server.revoke(&phone.local_id());
        let mut resting = server.resting();
        timeout(CONNECT_TIMEOUT, resting.wait_for(BTreeSet::is_empty))
            .await
            .expect("forgotten with its connection")
            .expect("open");
        server.inner.said_rest(&theirs, phone.local_id(), true);
        assert!(server.resting().borrow().is_empty(), "came too late");
        server.close().await;
    }

    #[test]
    fn per_ip_handshake_slots_are_capped_and_released() {
        let map = Arc::new(Mutex::new(HashMap::new()));
        let a: IpAddr = [192, 0, 2, 1].into();
        let b: IpAddr = [192, 0, 2, 2].into();
        let held: Vec<_> = (0..MAX_HANDSHAKES_PER_IP)
            .map(|_| IpSlot::take(&map, a).expect("slot"))
            .collect();
        assert!(IpSlot::take(&map, a).is_none(), "cap exceeded");
        assert!(IpSlot::take(&map, b).is_some(), "other hosts unaffected");
        drop(held);
        assert!(IpSlot::take(&map, a).is_some(), "slots released");
        let v6: Vec<_> = (1..=MAX_HANDSHAKES_PER_IP as u16)
            .map(|i| {
                IpSlot::take(
                    &map,
                    std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 1, 0, 0, 0, i).into(),
                )
            })
            .collect();
        assert!(v6.iter().all(Option::is_some));
        let same_64: IpAddr = std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 1, 9, 9, 9, 9).into();
        assert!(IpSlot::take(&map, same_64).is_none(), "a /64 is one host");
        drop(v6);
        assert!(map.lock().map(|m| m.is_empty()).unwrap_or(false));
    }

    const DEADLINE: Duration = Duration::from_secs(5);

    /// Two devices that pinned each other and aren't connected yet. The
    /// second one's messages come out of the receiver.
    async fn two() -> (QuicMesh, QuicMesh, mpsc::Receiver<Incoming>) {
        let start = || async {
            let identity = DeviceIdentity::generate().expect("identity");
            let config = QuicConfig::listener(([127, 0, 0, 1], 0).into());
            let started = QuicMesh::start(identity, TrustStore::new(), config).await;
            started.expect("start")
        };
        let ((a, _), (b, rx)) = (start().await, start().await);
        for (one, other) in [(&a, &b), (&b, &a)] {
            one.trust().pin(other.local_id());
            let at = other.local_addr().expect("addr");
            one.set_peer_addrs(other.local_id(), vec![at]);
        }
        (a, b, rx)
    }

    /// A finished handshake from `a` to `b` that `a` hasn't registered yet.
    async fn handshake(a: &QuicMesh, b: &QuicMesh) -> Connection {
        let at = b.local_addr().expect("addr");
        let conn = a.inner.connect_any(b.local_id(), &[at]).await;
        conn.expect("handshake")
    }

    /// The device is cut off after its handshake was let in and before the
    /// connection counts (#435): it's closed, and pinning the key again
    /// doesn't bring it back.
    #[tokio::test]
    async fn a_connection_cut_off_during_its_handshake_never_counts() {
        type Cut = fn(&QuicMesh, &DeviceId);
        let cuts: [Cut; 5] = [
            |me, id| me.revoke(id),
            |me, id| me.remove(id),
            |me, id| me.dismiss(id, "Test"),
            |me, id| me.trust().revoke(id),
            |me, _| {
                me.replace_identity(DeviceIdentity::generate().expect("identity"))
                    .expect("new key");
            },
        ];
        for cut in cuts {
            for dialed in [true, false] {
                let (a, b, _rx) = two().await;
                let (me, peer) = (a.local_id(), b.local_id());
                let conn = handshake(&a, &b).await;
                assert!(a.trust().may_connect(&peer), "let in");
                cut(&a, &peer);
                let opener = if dialed { me } else { peer };
                let link = a.inner.register(peer, conn.clone(), me, opener, dialed);
                assert!(link.is_none());
                assert!(conn.close_reason().is_some(), "still open");
                a.trust().pin(peer);
                assert!(a.inner.cached(&peer).is_none(), "used again");
                assert!(a.inner.open.lock().expect("open").is_empty());
                assert_eq!(a.stats().connections, 0);
                a.close().await;
                b.close().await;
            }
        }
    }

    /// The same for a key that was never paired, next to a paired device's
    /// connection, which stays.
    #[tokio::test]
    async fn an_unpaired_keys_connection_never_counts() {
        let (a, b, _rx) = two().await;
        let conn = handshake(&a, &b).await;
        let me = a.local_id();
        let stranger = DeviceIdentity::generate().expect("identity").id();
        let kept = handshake(&a, &b).await;
        let link = a.inner.register(b.local_id(), kept, me, me, true);
        assert!(link.is_some());
        let link = a
            .inner
            .register(stranger, conn.clone(), me, stranger, false);
        assert!(link.is_none());
        assert!(conn.close_reason().is_some());
        assert!(a.inner.cached(&stranger).is_none());
        assert!(a.inner.cached(&b.local_id()).is_some());
        a.close().await;
        b.close().await;
    }

    /// The same in the middle of `register`: it judges trust only once it
    /// has the lock that the revocation needs next.
    #[tokio::test]
    async fn a_revocation_while_the_connection_registers_is_seen() {
        let (a, b, _rx) = two().await;
        let (me, peer) = (a.local_id(), b.local_id());
        let conn = handshake(&a, &b).await;
        let conns = a.inner.conns.lock().expect("conns");
        let (waits, waiting) = std::sync::mpsc::channel();
        let register = std::thread::spawn({
            let (inner, conn) = (a.inner.clone(), conn.clone());
            let on = tokio::runtime::Handle::current();
            move || {
                let _on = on.enter();
                waits.send(()).expect("waits");
                inner.register(peer, conn, me, me, true).is_some()
            }
        });
        waiting.recv().expect("started");
        // Time to get to the lock; too little can only miss a mistake.
        std::thread::sleep(Duration::from_millis(100));
        a.trust().revoke(&peer);
        drop(conns);
        assert!(!register.join().expect("join"));
        assert!(conn.close_reason().is_some());
        a.close().await;
        b.close().await;
    }

    /// A handshake with this device's earlier key that ends after a new key
    /// was paired with the same device: it doesn't count, and the new
    /// pairing's connection stays in use.
    #[tokio::test]
    async fn a_handshake_with_the_old_key_doesnt_count_after_pairing_again() {
        for dialed in [true, false] {
            let (a, b, _rx) = two().await;
            let (old, peer) = (a.local_id(), b.local_id());
            let conn = handshake(&a, &b).await;
            a.replace_identity(DeviceIdentity::generate().expect("identity"))
                .expect("new key");
            let link = b.open_pairing(vec![b.local_addr().expect("addr")]);
            a.pair(&link).await.expect("pair again");
            let paired = a.inner.cached(&peer).expect("connected").conn;
            let opener = if dialed { old } else { peer };
            let link = a.inner.register(peer, conn.clone(), old, opener, dialed);
            assert!(link.is_none());
            assert!(conn.close_reason().is_some());
            let used = a.inner.cached(&peer).expect("connected").conn;
            assert_eq!(used.stable_id(), paired.stable_id());
            a.close().await;
            b.close().await;
        }
    }

    /// A pairing whose other device is cut off before the connection counts
    /// fails, and nothing is left of it.
    #[tokio::test]
    async fn a_pairing_with_a_removed_device_fails() {
        let (a, b, _rx) = two().await;
        let peer = b.local_id();
        a.remove(&peer);
        let link = b.open_pairing(vec![b.local_addr().expect("addr")]);
        assert_eq!(a.pair(&link).await, Err(MeshError::NotTrusted(peer)));
        assert!(a.inner.cached(&peer).is_none());
        assert!(a.inner.open.lock().expect("open").is_empty());
        a.close().await;
        b.close().await;
    }

    /// The listener's side: the joiner proved the secret and is cut off
    /// before its connection counts. It gets no proof back, so its pairing
    /// fails too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_joiner_cut_off_while_it_pairs_gets_no_proof() {
        let (a, b, _rx) = two().await;
        let (joiner, listener) = (a.local_id(), b.local_id());
        a.revoke(&listener);
        b.revoke(&joiner);
        let link = b.open_pairing(vec![b.local_addr().expect("addr")]);
        let (locked, ready) = oneshot::channel();
        let cut = std::thread::spawn({
            let inner = b.inner.clone();
            move || {
                // Registering has to wait for this.
                let conns = inner.conns.lock().expect("conns");
                locked.send(()).expect("ready");
                let until = std::time::Instant::now() + DEADLINE;
                while !inner.trust.may_connect(&joiner) {
                    assert!(std::time::Instant::now() < until, "never paired");
                    std::thread::sleep(Duration::from_millis(1));
                }
                inner.trust.revoke(&joiner);
                drop(conns);
            }
        });
        ready.await.expect("locked");
        assert!(a.pair(&link).await.is_err());
        cut.join().expect("cut off");
        assert!(!a.trust().may_connect(&listener));
        assert!(b.inner.cached(&joiner).is_none());
        a.close().await;
        b.close().await;
    }

    /// The listener's side again: this device gets a new key after the
    /// joiner proved the secret and before it is trusted (#333). It paired
    /// with the old key, so the new one doesn't trust it, or let it wait.
    #[tokio::test]
    async fn a_joiner_that_proved_itself_to_the_old_key_isnt_trusted_by_the_new_one() {
        for hold in [false, true] {
            let (a, b, _rx) = two().await;
            let (joiner, old) = (a.local_id(), b.local_id());
            let at = b.local_addr().expect("addr");
            if hold {
                b.trust().hold_pairings();
            }
            let conn = handshake(&b, &a).await;
            // `b` dialed here, so `a` counts the connection already and
            // says first whether it rests. A joiner does that only once
            // it's paired.
            drop(conn.accept_bi().await.expect("says whether it rests"));
            b.replace_identity(DeviceIdentity::generate().expect("identity"))
                .expect("new key");
            // As if the proof was checked before the window closed.
            let link = b.inner.pairing.open(old, vec![at]);
            let serve = tokio::spawn(b.inner.clone().serve_pairing(conn.clone(), old, joiner));
            let theirs = timeout(DEADLINE, async {
                loop {
                    let open = a.inner.open.lock().expect("open").first().cloned();
                    match open {
                        Some((_, conn)) => break conn,
                        None => tokio::time::sleep(Duration::from_millis(1)).await,
                    }
                }
            });
            let theirs = theirs.await.expect("connected");
            let binding = exporter(&theirs).expect("binding");
            let mine = proof(link.secret(), Role::Joiner, &binding, &joiner, &old);
            let (mut send, _recv) = theirs.open_bi().await.expect("stream");
            send.write_all(&[&[KIND_PAIR], &mine[..]].concat())
                .await
                .expect("proof");
            send.finish().expect("sent");
            serve.await.expect("served");
            assert!(!b.inner.pairing.is_open(), "the proof counted");
            assert!(!b.trust().may_connect(&joiner), "hold: {hold}");
            assert!(conn.close_reason().is_some());
            a.close().await;
            b.close().await;
        }
    }

    /// While the new key isn't in place, everyone is still trusted: a device
    /// let in after they are unpinned finds the new key and is dropped.
    #[tokio::test]
    async fn everyone_is_unpinned_only_once_the_new_key_is_in_place() {
        let (a, b, _rx) = two().await;
        let peer = b.local_id();
        a.open_pairing(vec![]);
        let identity = a.inner.identity.read().expect("identity");
        let replace = std::thread::spawn({
            let a = a.clone();
            move || a.replace_identity(DeviceIdentity::generate().expect("identity"))
        });
        let until = std::time::Instant::now() + DEADLINE;
        while a.inner.pairing.is_open() {
            assert!(std::time::Instant::now() < until, "never started");
            std::thread::sleep(Duration::from_millis(1));
        }
        // Time to get to the key; too little can only miss a mistake.
        std::thread::sleep(Duration::from_millis(100));
        assert!(a.trust().is_pinned(&peer), "unpinned before the key");
        drop(identity);
        replace.join().expect("join").expect("new key");
        assert!(!a.trust().is_pinned(&peer));
        a.close().await;
        b.close().await;
    }

    /// Whichever of the two comes first, no connection is left.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_revocation_at_the_same_moment_leaves_no_connection() {
        let (a, b, _rx) = two().await;
        let peer = b.local_id();
        for round in 0..100 {
            a.trust().pin(peer);
            let conn = handshake(&a, &b).await;
            let start = Arc::new(std::sync::Barrier::new(2));
            let revoke = tokio::task::spawn_blocking({
                let (a, start) = (a.clone(), start.clone());
                move || {
                    start.wait();
                    a.revoke(&peer);
                }
            });
            let register = tokio::task::spawn_blocking({
                let (inner, conn, me) = (a.inner.clone(), conn.clone(), a.local_id());
                let on = tokio::runtime::Handle::current();
                move || {
                    let _on = on.enter();
                    start.wait();
                    inner.register(peer, conn, me, me, true);
                }
            });
            revoke.await.expect("revoke");
            register.await.expect("register");
            assert!(conn.close_reason().is_some(), "open in round {round}");
        }
        a.close().await;
        b.close().await;
    }

    /// Every new connection starts unchecked, also one that takes the place
    /// in memory of an earlier checked one (#436).
    #[tokio::test]
    async fn a_new_connection_is_never_taken_for_a_checked_one() {
        let (a, b, mut rx) = two().await;
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                msg.reply(Vec::new());
            }
        });
        let peer = b.local_id();
        for round in 0..20 {
            assert!(!a.is_checked(&peer));
            let greet = a.request_with_check(peer, Vec::new(), DEADLINE).await;
            assert!(!a.is_checked(&peer), "checked in round {round}");
            greet.expect("greet").1.mark();
            assert!(a.is_checked(&peer));
            // Still the same connection.
            a.request(peer, Vec::new(), DEADLINE).await.expect("again");
            assert!(a.is_checked(&peer));
            let conn = a.inner.cached(&peer).expect("connected").conn;
            conn.close(VarInt::from_u32(CLOSE_SHUTDOWN), b"");
            // Gone from the list, so its memory can be used again.
            drop(conn);
            timeout(DEADLINE, async {
                while a.open_connections() > 0 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("ended");
        }
        a.close().await;
        b.close().await;
    }

    /// A greeting answered over a connection that was replaced meanwhile
    /// says nothing about the new one (#350).
    #[tokio::test]
    async fn a_late_greeting_marks_only_its_own_connection() {
        let (a, b, mut rx) = two().await;
        let peer = b.local_id();
        let greeting = tokio::spawn({
            let a = a.clone();
            async move { a.request_with_check(peer, Vec::new(), DEADLINE).await }
        });
        let asked = timeout(DEADLINE, rx.recv()).await;
        let asked = asked.expect("in time").expect("greeting");
        let conn = handshake(&a, &b).await;
        let newer = a
            .inner
            .register(peer, conn, a.local_id(), a.local_id(), false);
        asked.reply(Vec::new());
        let (_, check) = greeting.await.expect("join").expect("answered");
        check.mark();
        assert!(!a.is_checked(&peer), "the new one wasn't checked");
        newer.expect("registered").check.mark();
        assert!(a.is_checked(&peer));
        a.close().await;
        b.close().await;
    }

    /// A request that is never answered keeps a duplicate only up to the
    /// limit, so these can't pile up. Without one it ends after the grace
    /// period, whatever the limit.
    #[tokio::test]
    async fn a_duplicate_ends_at_the_limit_or_when_nothing_is_open() {
        for (busy, limit, at_least) in [
            (
                true,
                Duration::from_millis(500),
                Duration::from_millis(2500),
            ),
            (false, Duration::from_secs(60), DUPLICATE_GRACE),
        ] {
            let (a, b, mut rx) = two().await;
            let peer = b.local_id();
            let conn = handshake(&a, &b).await;
            let link = a
                .inner
                .register(peer, conn, a.local_id(), a.local_id(), true);
            let link = link.expect("registered");
            let request = busy.then(|| {
                let a = a.clone();
                tokio::spawn(async move { a.request(peer, Vec::new(), 10 * DEADLINE).await })
            });
            let mut held = None;
            if busy {
                held = timeout(DEADLINE, rx.recv()).await.expect("in time");
            }
            let started = Instant::now();
            let closed = timeout(
                DEADLINE,
                a.inner.clone().close_duplicate(peer, link.clone(), limit),
            )
            .await;
            closed.expect("it ends");
            assert!(started.elapsed() >= at_least);
            assert!(link.conn.close_reason().is_some());
            if let Some(request) = request {
                assert!(request.await.expect("join").is_err());
            }
            drop(held);
            timeout(DEADLINE, link.requests.none_open())
                .await
                .expect("counted down");
            a.close().await;
            b.close().await;
        }
    }

    /// A duplicate closes only once it wasn't used for the whole grace
    /// period: the last answer may still have to be read, and a request may
    /// follow it.
    #[tokio::test]
    async fn a_duplicate_ends_a_while_after_its_last_request() {
        let (a, b, _rx) = two().await;
        let (me, peer) = (a.local_id(), b.local_id());
        let conn = handshake(&a, &b).await;
        let link = a.inner.register(peer, conn, me, me, true);
        let link = link.expect("registered");
        let first = link.requests.begin();
        let closes = a.inner.clone();
        let closes = closes.close_duplicate(peer, link.clone(), 100 * DEADLINE);
        let closes = tokio::spawn(closes);
        tokio::time::sleep(DUPLICATE_GRACE + Duration::from_millis(500)).await;
        drop(first);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let second = link.requests.begin();
        tokio::time::sleep(DUPLICATE_GRACE + Duration::from_millis(500)).await;
        assert!(link.conn.close_reason().is_none(), "the second is open");
        drop(second);
        let last = Instant::now();
        timeout(DEADLINE, link.conn.closed())
            .await
            .expect("it ends");
        assert!(last.elapsed() >= DUPLICATE_GRACE);
        closes.await.expect("join");
        a.close().await;
        b.close().await;
    }

    /// A later duplicate that nobody uses doesn't end one whose request is
    /// still open.
    #[tokio::test]
    async fn an_unused_duplicate_doesnt_end_one_in_use() {
        let (a, b, mut rx) = two().await;
        let (me, peer) = (a.local_id(), b.local_id());
        let register = async || {
            let conn = handshake(&a, &b).await;
            let link = a.inner.register(peer, conn, me, me, false);
            link.expect("registered")
        };
        let used = register().await;
        let request = tokio::spawn({
            let a = a.clone();
            async move { a.request(peer, Vec::new(), 10 * DEADLINE).await }
        });
        let open = timeout(DEADLINE, rx.recv()).await;
        let open = open.expect("in time").expect("request");
        let unused = register().await;
        // Replaces the unused one.
        register().await;
        timeout(2 * DEADLINE, unused.conn.closed())
            .await
            .expect("the unused one ends");
        assert!(used.conn.close_reason().is_none(), "still in use");
        open.reply(b"done".to_vec());
        let reply = request.await.expect("join");
        assert_eq!(reply, Ok(b"done".to_vec()));
        timeout(DEADLINE, used.conn.closed())
            .await
            .expect("then it ends too");
        a.close().await;
        b.close().await;
    }

    /// A duplicate that closed (revoked, say) isn't waited for, though its
    /// request is still being answered here.
    #[tokio::test]
    async fn a_duplicate_that_closed_is_forgotten_at_once() {
        let (a, b, _rx) = two().await;
        let (me, peer) = (a.local_id(), b.local_id());
        let conn = handshake(&a, &b).await;
        let link = a.inner.register(peer, conn, me, me, true);
        let link = link.expect("registered");
        let _answering = link.requests.begin();
        let limit = 100 * DEADLINE;
        let waits = tokio::spawn(a.inner.clone().close_duplicate(peer, link, limit));
        timeout(DEADLINE, async {
            while a.inner.waiting.lock().expect("waiting").is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("it waits");
        a.revoke(&peer);
        timeout(DEADLINE, waits)
            .await
            .expect("at once")
            .expect("join");
        assert!(a.inner.waiting.lock().expect("waiting").is_empty());
        a.close().await;
        b.close().await;
    }

    /// A device that dials over and over with a request that is never
    /// answered: only the newest duplicate waits for its request.
    #[tokio::test]
    async fn only_the_newest_duplicate_waits() {
        let (a, b, mut rx) = two().await;
        let (me, peer) = (a.local_id(), b.local_id());
        let mut held = Vec::new();
        let mut links = Vec::new();
        for _ in 0..6 {
            let conn = handshake(&a, &b).await;
            let link = a.inner.register(peer, conn, me, me, false);
            links.push(link.expect("registered"));
            let a = a.clone();
            tokio::spawn(async move { a.request(peer, Vec::new(), 10 * DEADLINE).await });
            held.push(timeout(DEADLINE, rx.recv()).await.expect("in time"));
        }
        // All but the last were replaced, and one of those may stay.
        let open = || links.iter().filter(|l| l.conn.close_reason().is_none());
        timeout(DEADLINE, async {
            while open().count() > 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the others end");
        assert!(links[5].conn.close_reason().is_none(), "the one in use");
        assert_eq!(a.inner.waiting.lock().expect("waiting").len(), 1);
        a.revoke(&peer);
        assert_eq!(open().count(), 0, "revoked");
        timeout(DEADLINE, async {
            while !a.inner.waiting.lock().expect("waiting").is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("forgotten");
        a.close().await;
        b.close().await;
    }
}
