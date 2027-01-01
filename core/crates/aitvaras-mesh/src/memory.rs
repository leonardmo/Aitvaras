//! An in-process mesh for tests of code built on [`Mesh`] (sync, remote
//! capability calls). It enforces the same rules as the real one: both
//! sides must have pinned each other, offline devices fail fast, pairing
//! uses the same proofs (with a random value standing in for the TLS
//! exporter), and a device that doesn't listen (a phone, a Mac with a
//! server) is reached only over a connection it opened. It is never used
//! between real devices.

use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use tokio::sync::{mpsc, oneshot, watch};

use crate::mesh::check_size;
use crate::offline::OfflineTracker;
use crate::pairing::{PairingState, Role, proof, verify_proof};
use crate::{
    DeviceId, Dismissal, Farewell, Incoming, Mesh, MeshError, PairingError, PairingLink,
    TrustStore, VersionCheck,
};

const INBOX: usize = 64;

struct Node {
    inbox: mpsc::Sender<Incoming>,
    trust: TrustStore,
    pairing: PairingState,
    online: bool,
    /// Whether other devices can connect to it (D9).
    listens: bool,
    /// The device's record of devices that just failed, cleared when one
    /// of them reaches it (as the real mesh does).
    offline: Arc<OfflineTracker>,
    farewell: watch::Sender<Farewell>,
}

/// An open connection: whether each side checked the other's version.
#[derive(Default)]
struct Link {
    opener: VersionCheck,
    other: VersionCheck,
}

/// The device, and what the message it misses contains.
type Loses = (DeviceId, Vec<u8>);

#[derive(Clone, Default)]
pub struct MemoryNetwork {
    nodes: Arc<Mutex<HashMap<DeviceId, Node>>>,
    /// Open connections, as (opened by, to). Either side uses one.
    links: Arc<Mutex<HashMap<(DeviceId, DeviceId), Link>>>,
    /// The devices that rest, connected to anyone or not.
    resting: Arc<watch::Sender<BTreeSet<DeviceId>>>,
    /// See [`MemoryNetwork::lose_at`].
    loses: Arc<Mutex<Option<Loses>>>,
}

impl std::fmt::Debug for MemoryNetwork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemoryNetwork")
    }
}

impl MemoryNetwork {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a device with a real key, so it can sign; its id is the key's.
    pub fn join_identity(
        &self,
        identity: crate::DeviceIdentity,
    ) -> (MemoryMesh, mpsc::Receiver<Incoming>) {
        let (mesh, rx) = self.join(identity.id());
        mesh.set_key(identity);
        (mesh, rx)
    }

    /// Like a restarting listener, reachable only after its owner restores
    /// trust and calls [`MemoryNetwork::bring_back`].
    pub fn join_offline(
        &self,
        identity: crate::DeviceIdentity,
    ) -> (MemoryMesh, mpsc::Receiver<Incoming>) {
        let (mesh, rx) = self.add(identity.id(), false);
        self.drop_links(&identity.id());
        mesh.set_key(identity);
        (mesh, rx)
    }

    /// Adds a device with an empty trust store.
    pub fn join(&self, id: DeviceId) -> (MemoryMesh, mpsc::Receiver<Incoming>) {
        self.add(id, true)
    }

    fn add(&self, id: DeviceId, online: bool) -> (MemoryMesh, mpsc::Receiver<Incoming>) {
        let (tx, rx) = mpsc::channel(INBOX);
        let trust = TrustStore::new();
        let pairing = PairingState::default();
        let offline = Arc::new(OfflineTracker::default());
        let farewell = watch::channel(None).0;
        if let Ok(mut nodes) = self.nodes.lock() {
            nodes.insert(
                id,
                Node {
                    inbox: tx,
                    trust: trust.clone(),
                    pairing: pairing.clone(),
                    online,
                    listens: true,
                    offline: offline.clone(),
                    farewell: farewell.clone(),
                },
            );
        }
        let mesh = MemoryMesh {
            net: self.clone(),
            key: Arc::new(Mutex::new(Key { id, identity: None })),
            trust,
            pairing,
            offline,
            farewell,
        };
        (mesh, rx)
    }

    /// Simulates a device going offline or coming back. Going offline
    /// drops its connections.
    pub fn set_online(&self, id: DeviceId, online: bool) {
        if let Ok(mut nodes) = self.nodes.lock()
            && let Some(node) = nodes.get_mut(&id)
        {
            node.online = online;
        }
        if !online {
            self.drop_links(&id);
        }
    }

    /// Takes a device offline at the next message to it that contains `text`,
    /// which it doesn't get. So that message is certainly the first to find
    /// it gone, whatever else devices tell each other meanwhile.
    pub fn lose_at(&self, id: DeviceId, text: &str) {
        if let Ok(mut loses) = self.loses.lock() {
            *loses = Some((id, text.as_bytes().to_vec()));
        }
    }

    fn lose(&self, to: &DeviceId, body: &[u8]) {
        let found = self.loses.lock().is_ok_and(|mut loses| {
            loses
                .take_if(|(id, text)| {
                    id == to && body.windows(text.len()).any(|part| part == &text[..])
                })
                .is_some()
        });
        if found {
            self.set_online(*to, false);
        }
    }

    /// Like a device that restarted between two calls (an update): its
    /// connections and version checks end, so the next call opens a new
    /// connection and checks versions again. Unlike `set_online` off and
    /// on, a device that listens is never offline meanwhile; one that only
    /// connects out can't be reached until it connects again. Keep it that
    /// way: a call in an offline instant starts the back-off, and tests
    /// that restart a peer would fail now and then.
    pub fn restart(&self, id: DeviceId) {
        self.drop_links(&id);
    }

    /// Makes a device one that only connects out (a phone, a Mac with a
    /// server, D9): others reach it only over a connection it opened.
    pub fn set_listening(&self, id: DeviceId, listens: bool) {
        if let Ok(mut nodes) = self.nodes.lock()
            && let Some(node) = nodes.get_mut(&id)
        {
            node.listens = listens;
        }
    }

    fn drop_links(&self, id: &DeviceId) {
        if let Ok(mut links) = self.links.lock() {
            links.retain(|(a, b), _| a != id && b != id);
        }
    }

    /// Whether `from` can reach `to`: `to` listens, or there's still a
    /// connection between them, whoever opened it.
    fn can_reach(&self, from: &DeviceId, to: &DeviceId) -> bool {
        let listens = self
            .nodes
            .lock()
            .ok()
            .and_then(|nodes| nodes.get(to).map(|n| n.listens))
            .unwrap_or(false);
        listens
            || self.links.lock().is_ok_and(|links| {
                links.contains_key(&(*to, *from)) || links.contains_key(&(*from, *to))
            })
    }

    /// `from` connects to `to`, unless they already have a connection.
    /// Returns `from`'s note on it.
    fn open_link(&self, from: &DeviceId, to: &DeviceId) -> VersionCheck {
        if let Some(check) = self.check(from, to) {
            return check;
        }
        let Ok(mut links) = self.links.lock() else {
            return VersionCheck::default();
        };
        links.entry((*from, *to)).or_default().opener.clone()
    }

    /// `by`'s note on its open connection with `of`.
    fn check(&self, by: &DeviceId, of: &DeviceId) -> Option<VersionCheck> {
        let links = self.links.lock().ok()?;
        let link = links.get(&(*by, *of)).map(|link| &link.opener);
        link.or_else(|| links.get(&(*of, *by)).map(|link| &link.other))
            .cloned()
    }

    /// Brings a device back online, reachable at once: no other device
    /// still treats it as offline, as after it contacted them itself.
    pub fn bring_back(&self, id: DeviceId) {
        self.set_online(id, true);
        if let Ok(nodes) = self.nodes.lock() {
            for node in nodes.values() {
                node.offline.clear(&id);
            }
        }
    }

    fn lookup(&self, id: &DeviceId) -> Option<(mpsc::Sender<Incoming>, TrustStore, PairingState)> {
        let nodes = self.nodes.lock().ok()?;
        let node = nodes.get(id).filter(|n| n.online)?;
        Some((node.inbox.clone(), node.trust.clone(), node.pairing.clone()))
    }

    /// `from` reached `to`: `to` stops treating it as offline.
    fn reached(&self, from: &DeviceId, to: &DeviceId) {
        if let Ok(nodes) = self.nodes.lock()
            && let Some(node) = nodes.get(to)
        {
            node.offline.clear(from);
        }
    }
}

#[derive(Clone, Debug)]
pub struct MemoryMesh {
    net: MemoryNetwork,
    /// Shared by clones, so a new key reaches all of them.
    key: Arc<Mutex<Key>>,
    trust: TrustStore,
    pairing: PairingState,
    offline: Arc<OfflineTracker>,
    farewell: watch::Sender<Farewell>,
}

#[derive(Clone, Debug)]
struct Key {
    id: DeviceId,
    /// A real key when joined with one ([`MemoryNetwork::join_identity`]).
    identity: Option<Arc<crate::DeviceIdentity>>,
}

impl MemoryMesh {
    fn key(&self) -> Key {
        self.key.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn id(&self) -> DeviceId {
        self.key().id
    }

    fn set_key(&self, identity: crate::DeviceIdentity) {
        *self.key.lock().unwrap_or_else(|e| e.into_inner()) = Key {
            id: identity.id(),
            identity: Some(Arc::new(identity)),
        };
    }

    /// Goes on with a new key, like `QuicMesh::replace_identity`.
    pub fn replace_identity(&self, identity: crate::DeviceIdentity) {
        let (old, new) = (self.id(), identity.id());
        self.pairing.close();
        self.trust.unpin_all();
        self.set_key(identity);
        if let Ok(mut nodes) = self.net.nodes.lock()
            && let Some(node) = nodes.remove(&old)
        {
            nodes.insert(new, node);
        }
        self.net.drop_links(&old);
    }

    pub fn trust(&self) -> &TrustStore {
        &self.trust
    }

    /// Like `QuicMesh::dismiss`.
    pub fn dismiss(&self, id: &DeviceId, by: &str) {
        let me = self.id();
        let connected =
            self.net.links.lock().is_ok_and(|links| {
                links.contains_key(&(me, *id)) || links.contains_key(&(*id, me))
            });
        self.trust.remove(id);
        if connected
            && let Ok(nodes) = self.net.nodes.lock()
            && let Some(node) = nodes.get(id)
            && node.online
            && node.trust.may_connect(&me)
        {
            node.farewell.send_replace(Some(Dismissal {
                from: me,
                to: *id,
                by: by.to_owned(),
            }));
        }
    }

    pub fn farewells(&self) -> watch::Receiver<Farewell> {
        self.farewell.subscribe()
    }

    /// Starts or stops answering devices that connect.
    pub fn set_listening(&self, listen: bool) {
        self.net.set_listening(self.id(), listen);
    }

    /// Like `QuicMesh::pairing_window`.
    pub fn pairing_window(&self) -> watch::Receiver<Option<tokio::time::Instant>> {
        self.pairing.window()
    }

    pub fn close_pairing(&self) {
        self.pairing.close();
    }

    /// Opens the pairing window and returns the link to show.
    pub fn open_pairing(&self) -> PairingLink {
        let addr: SocketAddr = ([192, 0, 2, 1], 1).into();
        self.pairing.open(self.id(), vec![addr])
    }

    /// Pairs with the device that showed `link`.
    pub async fn pair(&self, link: &PairingLink) -> Result<(), MeshError> {
        let (me, listener) = (self.id(), link.listener);
        let (_, their_trust, their_pairing) = self
            .net
            .lookup(&listener)
            .ok_or(MeshError::Offline(listener))?;
        let mut binding = [0u8; 32];
        SystemRandom::new()
            .fill(&mut binding)
            .map_err(|_| MeshError::Setup("rng".into()))?;
        let mine = proof(link.secret(), Role::Joiner, &binding, &me, &listener);
        if their_trust.is_removed(&me) && their_pairing.proves(&binding, &me, &mine) {
            return Err(PairingError::Removed.into());
        }
        let reply = their_pairing.verify(&binding, &me, &mine)?;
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
        their_trust.paired(me);
        self.trust.paired(listener);
        self.net.open_link(&me, &listener);
        // Connected now, as the real mesh counts it.
        self.offline.clear(&listener);
        Ok(())
    }

    async fn call(
        &self,
        to: DeviceId,
        body: Vec<u8>,
        deadline: Duration,
        want_reply: bool,
    ) -> Result<(Vec<u8>, VersionCheck), MeshError> {
        check_size(&body)?;
        let me = self.id();
        if !self.trust.may_connect(&to) {
            return Err(MeshError::NotTrusted(to));
        }
        // A device that's offline reaches nobody either.
        if self.net.lookup(&me).is_none() {
            return Err(MeshError::Offline(to));
        }
        self.offline.check(&to)?;
        self.net.lose(&to, &body);
        let Some((inbox, their_trust, _)) = self.net.lookup(&to) else {
            self.offline
                .mark_failed(to, MeshError::Offline(to), self.offline.look());
            return Err(MeshError::Offline(to));
        };
        if !self.net.can_reach(&me, &to) {
            self.offline
                .mark_failed(to, MeshError::Offline(to), self.offline.look());
            return Err(MeshError::Offline(to));
        }
        // QUIC reports this state (refused in the handshake) the same way.
        if !their_trust.may_connect(&me) {
            return Err(MeshError::NotPaired(to));
        }
        let check = self.net.open_link(&me, &to);
        self.net.reached(&me, &to);
        let (tx, rx) = oneshot::channel();
        let msg = Incoming {
            from: me,
            body,
            reply: want_reply.then_some(tx),
        };
        tokio::time::timeout(deadline, async move {
            inbox.send(msg).await.map_err(|_| MeshError::Offline(to))?;
            if !want_reply {
                return Ok((Vec::new(), check));
            }
            let reply = rx
                .await
                .map_err(|_| MeshError::Protocol("request dropped".into()))?;
            check_size(&reply)?;
            Ok((reply, check))
        })
        .await
        .map_err(|_| MeshError::Timeout)?
    }
}

#[async_trait]
impl Mesh for MemoryMesh {
    fn local_id(&self) -> DeviceId {
        self.id()
    }

    fn is_checked(&self, to: &DeviceId) -> bool {
        self.net
            .check(&self.id(), to)
            .is_some_and(|check| check.is_marked())
    }

    fn sign(&self, message: &[u8]) -> Option<crate::Signature> {
        let identity = self.key().identity?;
        Some(crate::Signature {
            certificate: identity.certificate_der(),
            signature: identity.sign(message)?,
        })
    }

    fn set_resting(&self, resting: bool) {
        let me = self.id();
        self.net.resting.send_if_modified(|devices| {
            if resting {
                devices.insert(me)
            } else {
                devices.remove(&me)
            }
        });
    }

    fn resting(&self) -> watch::Receiver<BTreeSet<DeviceId>> {
        self.net.resting.subscribe()
    }

    async fn request_with_check(
        &self,
        to: DeviceId,
        body: Vec<u8>,
        deadline: Duration,
    ) -> Result<(Vec<u8>, VersionCheck), MeshError> {
        self.call(to, body, deadline, true).await
    }

    async fn send(&self, to: DeviceId, body: Vec<u8>, deadline: Duration) -> Result<(), MeshError> {
        self.call(to, body, deadline, false).await.map(|_| ())
    }
}
