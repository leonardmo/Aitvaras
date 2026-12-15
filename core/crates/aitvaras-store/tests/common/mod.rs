#![allow(dead_code)]

use std::path::Path;
use std::sync::{Arc, OnceLock};

use aitvaras_model::{DecidedBy, InvocationId, Outcome, Provenance, Risk};
use aitvaras_store::activity::NewActivity;
use aitvaras_store::{SCHEMA_VERSION, Store, StoreConfig, migrate_to};
use aitvaras_testkit::{ManualClock, SequentialIds};

pub struct Peer {
    pub store: Store,
    pub clock: Arc<ManualClock>,
    pub ids: Arc<SequentialIds>,
}

pub fn open(dir: &Path, prefix: u64) -> Peer {
    let clock = ManualClock::new();
    let ids = SequentialIds::with_prefix(prefix);
    let store = open_with(dir, clock.clone(), ids.clone());
    Peer { store, clock, ids }
}

/// A new database with every migration applied. Property tests start each
/// case from a copy: running the migrations per case costs far more than the
/// case itself, and more with every migration added.
pub fn migrated() -> &'static [u8] {
    static DB: OnceLock<Vec<u8>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut conn = rusqlite::Connection::open_in_memory().expect("db");
        migrate_to(&mut conn, SCHEMA_VERSION).expect("migrate");
        conn.serialize("main").expect("serialize").to_vec()
    })
}

/// [`open`] on a copy of [`migrated`].
pub fn open_migrated(dir: &Path, prefix: u64) -> Peer {
    std::fs::write(dir.join("aitvaras.db"), migrated()).expect("copy the database");
    open(dir, prefix)
}

pub fn open_with(dir: &Path, clock: Arc<ManualClock>, ids: Arc<SequentialIds>) -> Store {
    Store::open(StoreConfig {
        path: dir.join("aitvaras.db"),
        clock,
        ids,
        readers: 2,
    })
    .expect("open store")
}

pub fn entry(invocation: InvocationId, summary: &str) -> NewActivity {
    NewActivity {
        invocation,
        project: None,
        tool: "files.write".into(),
        risk: Risk::ReversibleWrite,
        summary: summary.into(),
        detail: None,
        warnings: Vec::new(),
        outcome: Outcome::Succeeded {
            decided_by: DecidedBy::Policy,
        },
        provenance: Provenance::default(),
    }
}
