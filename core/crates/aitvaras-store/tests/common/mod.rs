#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use aitvaras_model::{DecidedBy, InvocationId, Outcome, Provenance, Risk};
use aitvaras_store::activity::NewActivity;
use aitvaras_store::{Store, StoreConfig};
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
