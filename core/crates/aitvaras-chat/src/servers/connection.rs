//! One connection per chat and server, which Aitvaras holds and every command
//! goes through (D42). It ends with the user's yes, with the chat, and when it
//! hasn't been needed for a while.

use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use aitvaras_model::ChatId;
use aitvaras_ssh_keys::agent::{Agent, LoginKey};
use aitvaras_ssh_keys::certificate;
use aitvaras_store::agent_keys::{self, Held};
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::{Change, Store, servers};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;
use tokio::sync::Semaphore;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::{CancellationToken, DropGuard};

use super::ssh::{Found, Place, SignIn, Ssh};

/// Longer than `ssh` itself waits, also through another machine.
const MEET: Duration = Duration::from_secs(40);
/// The user may have to unlock their key first.
const SIGN_IN: Duration = Duration::from_secs(90);
const IDLE: Duration = Duration::from_secs(30 * 60);
/// How long quitting waits for the connections to end.
const LAST_WAIT: Duration = Duration::from_secs(5);
/// Servers allow about ten at once.
const AT_ONCE: usize = 4;
/// The most kept of each kind of output, in bytes. Its end counts.
pub(super) const MOST_OUTPUT: usize = 32 * 1024;

type Key = (ChatId, String);

#[derive(Debug)]
pub(super) struct Connection {
    pub place: Place,
    socket: PathBuf,
    /// Cancelled as soon as nothing goes through it any more.
    gone: CancellationToken,
    /// Cancelling it closes the connection.
    close: CancellationToken,
    /// Opened in Full access, which needs no yes.
    free: AtomicBool,
    slots: Semaphore,
    used: Mutex<Instant>,
    /// The approval it signed in with, where agents have their own key (D48).
    approval: Option<Held>,
}

/// What signs in where agents have their own key.
#[derive(Debug)]
pub(super) struct AgentSignIn {
    pub login: Arc<dyn LoginKey>,
    pub held: Held,
}

/// How a command ended.
#[derive(Debug)]
pub(super) struct Ended {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
    /// The start of either was left out.
    pub cut: bool,
    pub timed_out: bool,
}

/// One chat's place for a connection to one server.
#[derive(Debug, Default)]
struct Slot {
    /// Held while one is made, so a chat's calls share it.
    making: tokio::sync::Mutex<()>,
    /// How often the user ended it: one that is being made then doesn't count.
    ended: AtomicUsize,
    connection: Mutex<Option<Arc<Connection>>>,
    /// Those for a single command, which nothing else goes through.
    once: Mutex<Vec<Arc<Connection>>>,
}

impl Slot {
    fn open(&self) -> Option<Arc<Connection>> {
        let connection = lock(&self.connection);
        connection.clone().filter(|connection| connection.is_open())
    }

    /// Every open one.
    fn all(&self) -> Vec<Arc<Connection>> {
        let mut once = lock(&self.once);
        once.retain(|connection| connection.is_open());
        self.open()
            .into_iter()
            .chain(once.iter().cloned())
            .collect()
    }
}

type Slots = Arc<Mutex<HashMap<Key, Arc<Slot>>>>;

/// Why a command didn't run.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// The server isn't the one of the user's yes any more.
    Changed,
    /// Nobody said yet that the server is the right one.
    Unknown,
    /// The user has to approve the agents' key first.
    NoApproval,
    /// The connection ended.
    Closed,
    Other(String),
}

pub(super) struct Connections {
    ssh: Mutex<Ssh>,
    store: Store,
    dir: PathBuf,
    slots: Slots,
    watched: tokio::sync::Mutex<bool>,
    /// Ends every connection when Aitvaras does.
    all: CancellationToken,
    _end: DropGuard,
}

impl Connection {
    fn is_open(&self) -> bool {
        !self.gone.is_cancelled() && !self.close.is_cancelled()
    }

    pub fn close(&self) {
        self.close.cancel();
    }

    /// For a single command.
    pub fn is_once(&self) -> bool {
        (self.approval.as_ref()).is_some_and(|held| held.command.is_some())
    }

    fn touch(&self) {
        *lock(&self.used) = Instant::now();
    }

    fn idle(&self) -> bool {
        self.slots.available_permits() == AT_ONCE && lock(&self.used).elapsed() >= IDLE
    }
}

impl Connections {
    /// `dir` holds the connections' sockets, where no sandbox reaches.
    pub fn new(store: Store, dir: PathBuf) -> Self {
        let all = CancellationToken::new();
        Connections {
            ssh: Mutex::default(),
            store,
            dir,
            slots: Slots::default(),
            watched: Default::default(),
            _end: all.clone().drop_guard(),
            all,
        }
    }

    pub fn ssh(&self) -> Ssh {
        lock(&self.ssh).clone()
    }

    /// Whether the server shows one of `keys` now. Nothing signs in.
    pub async fn is_still(
        &self,
        name: &str,
        found: &Found,
        keys: &BTreeSet<String>,
    ) -> Result<bool, String> {
        let (said, _) = self.meet(name, found, keys, true).await?;
        // It got to the sign-in, which isn't tried.
        if said.trim().is_empty() || said.contains("Permission denied") {
            return Ok(true);
        }
        match why(&said) {
            Refused::Changed => Ok(false),
            Refused::Other(why) => Err(why),
            _ => Err("The server doesn't answer.".into()),
        }
    }

    /// The key the server shows now. Nothing signs in.
    pub async fn shown_key(&self, name: &str, found: &Found) -> Result<String, String> {
        let (said, file) = self.meet(name, found, &BTreeSet::new(), false).await?;
        let key = file.lines().find_map(|line| {
            let mut words = line.split_whitespace().skip(1);
            Some(format!("{} {}", words.next()?, words.next()?))
        });
        key.ok_or_else(|| match why(&said) {
            Refused::Other(why) => why,
            _ => "The server doesn't show who it is.".into(),
        })
    }

    /// What `ssh` said on its way to a server and left in the list of known
    /// ones, which starts with `keys`.
    async fn meet(
        &self,
        name: &str,
        found: &Found,
        keys: &BTreeSet<String>,
        strict: bool,
    ) -> Result<(String, String), String> {
        let broken = |_| "Aitvaras can't prepare the connection.".to_owned();
        make_private(&self.dir).map_err(broken)?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let known = self.dir.join(format!("{}.keys", &id[..8]));
        let alias = format!("aitvaras-{}", &id[..8]);
        let files = Files(vec![known.clone()]);
        write_private(&known, &known_lines(&alias, keys)).map_err(broken)?;
        let command = self.ssh().meet(name, found, &alias, &known, strict);
        let out = tokio::select! {
            () = self.all.cancelled() => return Err("Aitvaras quits.".into()),
            out = tokio::time::timeout(MEET, command.output()) => out,
        };
        let out = out
            .map_err(|_| "The server doesn't answer.".to_owned())?
            .map_err(|_| "ssh doesn't start on this device.".to_owned())?;
        let file = std::fs::read_to_string(&known).unwrap_or_default();
        drop(files);
        Ok((String::from_utf8_lossy(&out.stderr).into_owned(), file))
    }

    pub fn set_ssh(&self, ssh: Ssh) {
        *lock(&self.ssh) = ssh;
    }

    /// The open connection to `key`, or a new one to where `find` says it is.
    /// Without a `yes` it is Full access that allows it.
    pub async fn get(
        &self,
        key: &Key,
        yes: Option<&Place>,
        find: impl Future<Output = Result<Found, String>>,
        sign_in: impl AsyncFnOnce(&Place) -> Result<Option<AgentSignIn>, Refused>,
    ) -> Result<Arc<Connection>, Refused> {
        self.watch().await;
        let slot = lock(&self.slots).entry(key.clone()).or_default().clone();
        let ended = slot.ended.load(Ordering::SeqCst);
        let _making = slot.making.lock().await;
        // Nor does a call that waited for another one's sign-in start its own.
        if slot.ended.load(Ordering::SeqCst) != ended {
            return Err(Refused::Closed);
        }
        if let Some(connection) = slot.open() {
            let fits = yes.is_none_or(|yes| yes.covers(&connection.place));
            if fits && self.approved(&connection) {
                connection.free.store(yes.is_none(), Ordering::SeqCst);
                connection.touch();
                return Ok(connection);
            }
            connection.close();
        }
        let mut found = find.await.map_err(Refused::Other)?;
        if found.place.keys.is_empty() && yes.is_none() {
            return Err(Refused::Unknown);
        }
        if let Some(yes) = yes {
            found.place = yes.still(&found.place).ok_or(Refused::Changed)?;
        }
        let agents = sign_in(&found.place).await?;
        let once = (agents.as_ref()).is_some_and(|agents| agents.held.command.is_some());
        let connection = self.connect(&key.1, &found, yes.is_none(), agents).await?;
        let connection = Arc::new(connection);
        if once {
            lock(&slot.once).push(Arc::clone(&connection));
        } else {
            *lock(&slot.connection) = Some(Arc::clone(&connection));
        }
        if slot.ended.load(Ordering::SeqCst) != ended {
            connection.close();
            return Err(Refused::Closed);
        }
        Ok(connection)
    }

    /// Closes the connection to `key`, also one that Full access allows.
    pub fn end(&self, key: &Key) {
        let slot = lock(&self.slots).get(key).cloned();
        if let Some(slot) = slot {
            slot.ended.fetch_add(1, Ordering::SeqCst);
            for connection in slot.all() {
                connection.close();
            }
        }
    }

    /// Whether the approval of `connection` still counts.
    fn approved(&self, connection: &Connection) -> bool {
        approved(&self.store, connection)
    }

    /// Closes every connection and waits until none is left. No new one opens.
    pub async fn shutdown(&self) {
        self.all.cancel();
        let slots: Vec<_> = lock(&self.slots).values().cloned().collect();
        let closed = async {
            for slot in slots {
                let _making = slot.making.lock().await;
                let open = lock(&slot.connection).clone();
                let once = lock(&slot.once).clone();
                for connection in open.into_iter().chain(once) {
                    connection.gone.cancelled().await;
                }
            }
        };
        let _ = tokio::time::timeout(LAST_WAIT, closed).await;
    }

    async fn connect(
        &self,
        name: &str,
        found: &Found,
        free: bool,
        agents: Option<AgentSignIn>,
    ) -> Result<Connection, Refused> {
        // Whichever of the two is missing, the user's key doesn't step in.
        if agents.is_some() != matches!(found.place.sign_in, SignIn::Agents { .. }) {
            return Err(Refused::NoApproval);
        }
        let broken = |_| Refused::Other("Aitvaras can't prepare the connection.".into());
        make_private(&self.dir).map_err(broken)?;
        // Short: a Unix socket's path has about 100 bytes.
        let id = uuid::Uuid::new_v4().simple().to_string();
        let id = &id[..8];
        let socket = self.dir.join(id);
        let known = self.dir.join(format!("{id}.keys"));
        let alias = format!("aitvaras-{id}");
        let files = Files(vec![socket.clone(), known.clone()]);
        write_private(&known, &known_lines(&alias, &found.place.keys)).map_err(broken)?;
        // With an ending, so that a later start only deletes it.
        let at = self.dir.join(format!("{id}.agent"));
        let agent = match &agents {
            Some(AgentSignIn { login, held }) => {
                let certificate =
                    certificate::read(&held.certificate).map_err(|_| Refused::NoApproval)?;
                let (user, keys) = (&found.place.user, &found.place.keys);
                let agent = Agent::open(&at, Arc::clone(login), &certificate, user, keys);
                Some(agent.map_err(broken)?)
            }
            None => None,
        };
        let mut child = self
            .ssh()
            .connect(
                name,
                found,
                &alias,
                &known,
                &socket,
                agent.as_ref().map(|_| &*at),
            )
            .spawn()
            .map_err(|_| Refused::Other("ssh doesn't start on this device.".into()))?;
        if let (Some(agent), Some(process)) = (&agent, child.id()) {
            agent.only(process);
        }
        let mut said = child.stderr.take();
        let ready = async {
            loop {
                if socket.exists() {
                    return Ok(());
                }
                if child.try_wait().ok().flatten().is_some() {
                    return Err(());
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        };
        let ready = tokio::select! {
            biased;
            () = self.all.cancelled() => return Err(Refused::Closed),
            ready = tokio::time::timeout(SIGN_IN, ready) => ready,
        };
        match ready {
            Ok(Ok(())) => {}
            Ok(Err(())) => {
                let kept = Kept::default();
                kept.read(said.take()).await;
                let said = kept.text().0;
                let denied = ["Permission denied", "Too many authentication"];
                if agent.is_some() && denied.iter().any(|text| said.contains(text)) {
                    return Err(Refused::Other(NOT_ACCEPTED.into()));
                }
                return Err(why(&said));
            }
            Err(_) if agent.is_some() => {
                return Err(Refused::Other(format!(
                    "{name} didn't let Aitvaras in in time."
                )));
            }
            Err(_) => {
                return Err(Refused::Other(format!(
                    "{name} didn't let Aitvaras in in time. The user's key may be waiting to be \
                     unlocked."
                )));
            }
        }
        let (gone, close) = (CancellationToken::new(), self.all.child_token());
        // The login key has answered, and answers nobody from here on.
        drop(agent);
        tokio::spawn(hold(child, said, files, gone.clone(), close.clone()));
        let approval = agents.map(|agents| agents.held);
        if let Some(held) = &approval {
            let (store, ends) = (self.store.clone(), held.ends);
            tokio::spawn(close_at(store, ends, close.clone(), gone.clone()));
        }
        Ok(Connection {
            approval,
            place: found.place.clone(),
            socket,
            gone,
            close,
            free: AtomicBool::new(free),
            slots: Semaphore::new(AT_ONCE),
            used: Mutex::new(Instant::now()),
        })
    }

    pub fn is_shut_down(&self) -> bool {
        self.all.is_cancelled()
    }

    /// Signs in once and runs nothing but [`super::agents::TEST`].
    pub async fn test(&self, name: &str, found: &Found, agents: AgentSignIn) -> Result<(), String> {
        let said = |refused| match refused {
            Refused::Changed => "The server shows another host key than before.".to_owned(),
            Refused::Other(why) if why == NOT_ACCEPTED => {
                "The server didn't accept the agents' key. Are its lines in \
                 ~/.ssh/authorized_keys of that user there?"
                    .to_owned()
            }
            Refused::Other(why) => why,
            _ => "The connection ended.".to_owned(),
        };
        let connection = self.connect(name, found, false, Some(agents)).await;
        let connection = connection.map_err(said)?;
        let limit = Duration::from_secs(20);
        let ended = self.run(&connection, super::agents::TEST, limit).await;
        connection.close();
        match ended.map_err(said)?.code {
            Some(0) => Ok(()),
            _ => Err("The server took the key but didn't run a command.".into()),
        }
    }

    /// Runs `command` through `connection`.
    pub async fn run(
        &self,
        connection: &Connection,
        command: &str,
        limit: Duration,
    ) -> Result<Ended, Refused> {
        const CLOSED: Refused = Refused::Closed;
        let _slot = connection.slots.acquire().await.map_err(|_| CLOSED)?;
        if !connection.is_open() || !self.approved(connection) {
            connection.close();
            return Err(CLOSED);
        }
        let mut child = self
            .ssh()
            .run(&connection.socket, command)
            .spawn()
            .map_err(|_| Refused::Other("ssh doesn't start on this device.".into()))?;
        let (out, err) = (child.stdout.take(), child.stderr.take());
        // Kept outside, so a command that is stopped still shows what it said.
        let (kept_out, kept_err) = (Kept::default(), Kept::default());
        let work = async {
            tokio::join!(kept_out.read(out), kept_err.read(err));
            child.wait().await
        };
        let status = tokio::select! {
            biased;
            () = connection.close.cancelled() => return Err(CLOSED),
            status = tokio::time::timeout(limit, work) => status,
        };
        connection.touch();
        let code = match &status {
            Ok(Ok(status)) => status.code(),
            _ => None,
        };
        let (out, out_cut) = kept_out.text();
        let (err, err_cut) = kept_err.text();
        // What `ssh` itself answers when it can't use the connection; a command
        // may end with it, too.
        if code == Some(255) {
            let none = [
                "session request failed",
                "UNKNOWN port 65535",
                "Control socket",
            ];
            // The connection's own end is noticed a moment later.
            let ended = tokio::time::timeout(Duration::from_secs(1), connection.gone.cancelled());
            if ended.await.is_ok() || none.iter().any(|text| err.contains(text)) {
                return Err(CLOSED);
            }
        }
        Ok(Ended {
            code,
            out,
            err,
            cut: out_cut || err_cut,
            timed_out: status.is_err(),
        })
    }

    /// Ends the connections a crashed run left behind.
    async fn end_leftovers(&self) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_none() {
                let end = self.ssh().end(&path).status();
                let _ = tokio::time::timeout(Duration::from_secs(5), end).await;
            }
            let _ = std::fs::remove_file(path);
        }
    }

    /// Closes what the user's yes no longer covers, whoever took it back: the
    /// user, or the chat's end.
    pub async fn watch(&self) {
        let mut watched = self.watched.lock().await;
        if std::mem::replace(&mut *watched, true) {
            return;
        }
        self.end_leftovers().await;
        let (store, all, slots) = (self.store.clone(), self.all.clone(), self.slots.clone());
        let mut changes = store.subscribe();
        tokio::spawn(async move {
            let mut minute = tokio::time::interval(Duration::from_secs(60));
            loop {
                tokio::select! {
                    () = all.cancelled() => return,
                    change = changes.recv() => match change {
                        Ok(Change::Chats | Change::Chat(_) | Change::Grants | Change::Devices)
                        | Err(RecvError::Lagged(_)) => {}
                        Ok(_) => continue,
                        Err(RecvError::Closed) => return,
                    },
                    _ = minute.tick() => {}
                }
                tidy(&store, &slots);
                let now = store.now_ms() / 1000;
                if store
                    .read(|conn| agent_keys::any_over(conn, now))
                    .unwrap_or(false)
                {
                    let _ = store.write(agent_keys::end_over).await;
                }
            }
        });
    }
}

fn tidy(store: &Store, slots: &Slots) {
    let me = store.device_hex();
    let open: Vec<_> = lock(slots)
        .iter()
        .flat_map(|(key, slot)| {
            let open = slot.all().into_iter();
            open.map(|connection| (key.clone(), connection))
        })
        .collect();
    for ((chat, server), connection) in open {
        let covered = store.read(|conn| {
            let here = chats::get(conn, chat)?
                .is_some_and(|chat| !chat.archived && chat.status != ChatStatus::Moving);
            let yes = servers::get(conn, &me, chat, &server)?.is_some_and(|area| {
                serde_json::from_str(&area.place)
                    .is_ok_and(|place: Place| place.covers(&connection.place))
            });
            Ok(here && (yes || connection.free.load(Ordering::SeqCst)))
        });
        // Not when the store can't be read, either.
        if !covered.unwrap_or(false) || connection.idle() || !approved(store, &connection) {
            connection.close();
        }
    }
    lock(slots).retain(|_, slot| Arc::strong_count(slot) > 1 || !slot.all().is_empty());
}

const NOT_ACCEPTED: &str = "The server didn't accept the agents' own key. Aitvaras doesn't use the \
                            user's own key instead. Tell the user: in Settings, under Agent keys, \
                            they see the lines that belong on the server, and can test them.";

/// Whether the approval behind `connection` counts now. Not when the store
/// can't be read, either. Where the user's own key signed in there is none.
fn approved(store: &Store, connection: &Connection) -> bool {
    let now = store.now_ms() / 1000;
    connection.approval.as_ref().is_none_or(|held| {
        store
            .read(|conn| agent_keys::stands(conn, held, now))
            .unwrap_or(false)
    })
}

/// Closes a connection when its approval ends: the server wouldn't. It looks at
/// the clock again and again, because a timer stands still while the device
/// sleeps.
async fn close_at(store: Store, ends: u64, close: CancellationToken, gone: CancellationToken) {
    const LOOK: Duration = Duration::from_secs(5);
    loop {
        let left = (ends * 1000).saturating_sub(store.now_ms());
        if left == 0 {
            close.cancel();
            return;
        }
        tokio::select! {
            () = gone.cancelled() => return,
            () = tokio::time::sleep(LOOK.min(Duration::from_millis(left))) => {}
        }
    }
}

/// Holds the connection's process until it ends or is to close.
async fn hold(
    mut child: Child,
    said: Option<impl AsyncRead + Unpin>,
    files: Files,
    gone: CancellationToken,
    close: CancellationToken,
) {
    // Gone also when this task is dropped with the runtime.
    let _gone = gone.drop_guard();
    let drain = async {
        Kept::default().read(said).await;
        // It may close its output and go on.
        std::future::pending::<()>().await;
    };
    tokio::select! {
        () = close.cancelled() => {}
        _ = child.wait() => {}
        () = drain => {}
    }
    // The socket first: nothing new gets in while the process ends.
    drop(files);
    let _ = child.kill().await;
}

/// Removed when dropped.
struct Files(Vec<PathBuf>);

/// `keys` as `ssh` reads them, for the name `alias`.
fn known_lines(alias: &str, keys: &BTreeSet<String>) -> String {
    keys.iter().map(|key| format!("{alias} {key}\n")).collect()
}

impl Drop for Files {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// The end of a stream.
#[derive(Default)]
struct Kept(Mutex<(Vec<u8>, bool)>);

impl Kept {
    async fn read(&self, stream: Option<impl AsyncRead + Unpin>) {
        let Some(mut stream) = stream else {
            return;
        };
        let mut chunk = vec![0; 16 * 1024];
        while let Ok(n @ 1..) = stream.read(&mut chunk).await {
            let mut kept = lock(&self.0);
            kept.0.extend_from_slice(&chunk[..n]);
            // Not at each chunk: moving the rest takes a while.
            if kept.0.len() > 4 * MOST_OUTPUT {
                let over = kept.0.len() - MOST_OUTPUT;
                kept.0.drain(..over);
                kept.1 = true;
            }
        }
    }

    /// What was kept, and whether something before it wasn't.
    fn text(&self) -> (String, bool) {
        let kept = lock(&self.0);
        let over = kept.0.len().saturating_sub(MOST_OUTPUT);
        let text = String::from_utf8_lossy(&kept.0[over..]).into_owned();
        (text, kept.1 || over > 0)
    }
}

/// What `ssh` said when it didn't connect, in Aitvaras's words: its own may
/// hold anything.
fn why(said: &str) -> Refused {
    let says = |parts: &[&str]| parts.iter().any(|part| said.contains(part));
    if says(&[
        "Host key verification failed",
        "HOST IDENTIFICATION HAS CHANGED",
    ]) {
        return Refused::Changed;
    }
    Refused::Other(
        if says(&["Permission denied", "Too many authentication"]) && cfg!(target_os = "linux") {
            "The server didn't accept the user's sign-in. Aitvaras uses their own SSH keys and key \
             agent, and never asks for a passphrase or password. If their key has a passphrase, \
             it has to be in a key agent that Aitvaras's service reaches: they run one on this \
             device, unlock the key there with `ssh-add`, and name its socket as `IdentityAgent` \
             in their SSH settings. Tell them so, and try again after that. Never ask them for \
             the passphrase."
        } else if says(&["Permission denied", "Too many authentication"]) {
            "The server didn't accept the user's sign-in. Aitvaras uses their own SSH keys and key \
             agent, and never asks for a passphrase or password. If their key has a passphrase, \
             they unlock it once themself: they run `ssh-add` in a terminal on this device, then \
             it works until they log out. Tell them so, and try again after that. Never ask them \
             for the passphrase."
        } else if says(&["Could not resolve", "Name or service not known"]) {
            "This device doesn't find the server under its address."
        } else if says(&["refused", "timed out", "unreachable", "No route"]) {
            "The server doesn't answer."
        } else {
            "ssh didn't connect. The user can try it in a terminal to see why."
        }
        .into(),
    )
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Makes `dir`, or takes one only this user can open.
fn make_private(dir: &Path) -> std::io::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err(std::io::Error::other("others can open the folder"));
    }
    Ok(())
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use aitvaras_store::StoreConfig;
    use aitvaras_store::chats::NewChat;

    use super::*;

    #[tokio::test]
    async fn a_connection_nobody_used_for_a_while_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(StoreConfig {
            path: dir.path().join("aitvaras.sqlite"),
            clock: aitvaras_testkit::ManualClock::new(),
            ids: aitvaras_testkit::SequentialIds::new(),
            readers: 1,
        })
        .unwrap();
        let chat = ChatId(uuid::Uuid::from_u128(7));
        store
            .write(move |ctx| {
                let project = ctx.create_project("Site")?.id;
                chats::create(ctx, &NewChat::by_user(chat, project, "claude", "Chat"))
            })
            .await
            .unwrap();
        let connection = Arc::new(Connection {
            place: Place {
                user: "alex".into(),
                address: "home.example.net".into(),
                port: 22,
                keys: Default::default(),
                sign_in: Default::default(),
            },
            socket: dir.path().join("s"),
            gone: CancellationToken::new(),
            close: CancellationToken::new(),
            free: AtomicBool::new(true),
            slots: Semaphore::new(AT_ONCE),
            used: Mutex::new(Instant::now()),
            approval: None,
        });
        let slots = Slots::default();
        let slot = Slot {
            connection: Mutex::new(Some(Arc::clone(&connection))),
            ..Slot::default()
        };
        lock(&slots).insert((chat, "home".into()), Arc::new(slot));

        tidy(&store, &slots);
        assert!(connection.is_open(), "just used");
        *lock(&connection.used) = Instant::now().checked_sub(IDLE).unwrap();
        let running = connection.slots.acquire().await.unwrap();
        tidy(&store, &slots);
        assert!(connection.is_open(), "a command still runs");
        drop(running);
        tidy(&store, &slots);
        assert!(!connection.is_open());
        assert!(lock(&slots).is_empty());
    }
}
