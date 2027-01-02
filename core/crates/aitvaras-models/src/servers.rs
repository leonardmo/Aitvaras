//! This device's model servers: what each answered last, and changes to the
//! list.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use aitvaras_model::model_server::ServerAddress;
use aitvaras_store::model_servers::{self, ModelServer};
use aitvaras_store::{Store, StoreError};
use tokio::sync::{Mutex, watch};
use tokio::time::Instant;
use uuid::Uuid;

use crate::place::{self, Network, Place, Unreachable};
use crate::probe::{self, Found, ProbeError, ServerKind};
use crate::queue::Queue;
use crate::sizes::{Ask, Sizes};
use crate::trust::{Trust, confirmation};

/// A list this fresh isn't read again.
const FRESH: Duration = Duration::from_secs(5);
/// Well below the silence after which a chat counts as stuck, so that one
/// answer that got lost doesn't make it look so.
const LOOK_EVERY: Duration = Duration::from_secs(20);

/// What a server answered last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerState {
    /// The address it was asked at.
    pub address: String,
    pub place: Option<Place>,
    pub found: Result<Found, String>,
}

/// The servers with what they answered; without a state while one is asked
/// for the first time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub server: ModelServer,
    pub state: Option<ServerState>,
}

impl Listed {
    /// What the user would confirm: this kind of server, here. `None` where
    /// their word makes no difference.
    pub fn confirmable(&self) -> Option<String> {
        let state = self.state.as_ref()?;
        let kind = state.found.as_ref().ok()?.kind;
        self.trust()?
            .confirmable(kind)
            .then(|| confirmation(state.place.as_ref()?, kind))?
    }

    /// `None` while it doesn't answer.
    pub fn trust(&self) -> Option<Trust> {
        let state = self.state.as_ref()?;
        let kind = state.found.as_ref().ok()?.kind;
        let confirmed = self.server.confirmed.as_deref();
        Some(Trust::of(state.place.as_ref()?, kind, confirmed))
    }
}

/// Why a server can't be confirmed, in words for the user.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error(transparent)]
    Unreachable(#[from] Unreachable),
    #[error(transparent)]
    NoModels(#[from] ProbeError),
    #[error("The server answers differently than shown. Look at it again first.")]
    Changed,
    #[error("This server is on the internet, so its models always count as cloud.")]
    Public,
    #[error(
        "Aitvaras can't tell this network from another one, so the server's models count as cloud."
    )]
    Unknown,
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// One per core.
#[derive(Debug)]
pub struct ModelServers {
    store: Store,
    network: Arc<dyn Network>,
    states: watch::Sender<HashMap<Uuid, ServerState>>,
    /// When the last round began and ended; held during one, so that there
    /// is only one.
    round: Mutex<Option<(Instant, Instant)>>,
    /// One line per model, wherever its server is listed.
    queues: std::sync::Mutex<HashMap<(SocketAddr, String), Queue>>,
    sizes: Sizes,
    /// See [`ModelServers::set_look_every`].
    look_every_ms: AtomicU64,
}

impl ModelServers {
    pub fn new(store: Store, network: Arc<dyn Network>) -> Arc<Self> {
        Arc::new(ModelServers {
            store,
            network,
            states: watch::Sender::new(HashMap::new()),
            round: Mutex::new(None),
            queues: std::sync::Mutex::default(),
            sizes: Sizes::default(),
            look_every_ms: AtomicU64::new(LOOK_EVERY.as_millis() as u64),
        })
    }

    /// How often a server with an open request is asked whether it is still
    /// there, for tests.
    pub fn set_look_every(&self, every: Duration) {
        self.look_every_ms
            .store(every.as_millis() as u64, Ordering::Relaxed);
    }

    pub(crate) fn look_every(&self) -> Duration {
        Duration::from_millis(self.look_every_ms.load(Ordering::Relaxed))
    }

    /// Changes when a server answered something new.
    pub fn watch(&self) -> watch::Receiver<HashMap<Uuid, ServerState>> {
        self.states.subscribe()
    }

    pub(crate) fn network(&self) -> &dyn Network {
        self.network.as_ref()
    }

    /// The sizes the servers' lists leave out.
    pub(crate) fn sizes(&self) -> &Sizes {
        &self.sizes
    }

    /// The line for one model of the server at `at`.
    pub(crate) fn queue(&self, at: SocketAddr, model: &str) -> Queue {
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        queues.retain(|_, queue| queue.in_use());
        queues.entry((at, model.to_owned())).or_default().clone()
    }

    pub(crate) async fn stored(&self) -> Result<Vec<ModelServer>, StoreError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.read(model_servers::list))
            .await
            .map_err(|_| StoreError::Invalid("cancelled".into()))?
    }

    pub async fn list(&self) -> Result<Vec<Listed>, StoreError> {
        let servers = self.stored().await?;
        let states = self.states.borrow();
        Ok(servers
            .into_iter()
            .map(|server| Listed {
                state: states.get(&server.id).cloned(),
                server,
            })
            .collect())
    }

    /// Asks every server again; unless `now`, only when the last answers
    /// are more than a few seconds old.
    pub async fn refresh(&self, now: bool) -> Result<(), StoreError> {
        let asked = Instant::now();
        let mut round = self.round.lock().await;
        // A round that began while this waited is as good.
        let fresh =
            round.is_some_and(|(began, ended)| began > asked || (!now && ended.elapsed() < FRESH));
        if fresh {
            return Ok(());
        }
        let began = Instant::now();
        let servers = self.stored().await?;
        let asked = futures::future::join_all(servers.iter().map(async |server| {
            let state = self.ask(server).await;
            // Shown as soon as it's there: a slow one doesn't hold it up.
            self.states.send_if_modified(|states| {
                let new = states.get(&server.id) != Some(&state);
                if new {
                    states.insert(server.id, state);
                }
                new
            });
            server.id
        }))
        .await;
        self.states.send_if_modified(|all| {
            let before = all.len();
            all.retain(|id, _| asked.contains(id));
            all.len() != before
        });
        *round = Some((began, Instant::now()));
        Ok(())
    }

    /// Whether this device's own Ollama is still to be looked for: it is
    /// added by itself only once.
    pub async fn seeks_ollama(&self) -> bool {
        let store = self.store.clone();
        let wanted = tokio::task::spawn_blocking(move || store.read(model_servers::seeks_ollama));
        matches!(wanted.await, Ok(Ok(true)))
    }

    /// Whether an Ollama of this device's own answers at `address`.
    pub async fn finds_ollama(&self, address: &ServerAddress) -> bool {
        let Ok(reached) = place::reach(self.network.as_ref(), address).await else {
            return false;
        };
        reached.place == Place::Loopback
            && probe::probe(address, &reached, Ask::Nobody)
                .await
                .is_ok_and(|found| found.kind == ServerKind::Ollama)
    }

    async fn ask(&self, server: &ModelServer) -> ServerState {
        let address = server.address.to_string();
        match place::reach(self.network.as_ref(), &server.address).await {
            Err(error) => ServerState {
                address,
                place: None,
                found: Err(error.to_string()),
            },
            Ok(reached) => ServerState {
                address,
                found: probe::probe(&server.address, &reached, Ask::Every(&self.sizes))
                    .await
                    .map_err(|error: ProbeError| error.to_string()),
                place: Some(reached.place),
            },
        }
    }

    /// Takes the user's word that this server is their own machine and
    /// passes nothing on. It is for what the server is and where it is now,
    /// so it has to be running, and still be what they were shown
    /// ([`Listed::confirmable`]).
    pub async fn confirm(&self, id: Uuid, shown: &str) -> Result<(), Refused> {
        let server = self
            .stored()
            .await?
            .into_iter()
            .find(|server| server.id == id)
            .ok_or(StoreError::NotFound("model server"))?;
        let reached = place::reach(self.network.as_ref(), &server.address).await?;
        if reached.place == Place::Public {
            return Err(Refused::Public);
        }
        let kind = probe::probe(&server.address, &reached, Ask::Nobody)
            .await?
            .kind;
        let word = confirmation(&reached.place, kind).ok_or(Refused::Unknown)?;
        if word != shown {
            return Err(Refused::Changed);
        }
        self.store
            .write(move |ctx| model_servers::set_confirmed(ctx, id, Some(&word)))
            .await?;
        Ok(())
    }
}
