//! Pull-based replication converges (D8): peers that exchange only what the
//! other's version vector lacks, in chunks that may stop part way, end with
//! the same registers, settings pruning included.

mod common;

use aitvaras_store::ops::{EntityKind, Op, apply_op, registers_digest};
use aitvaras_store::replication::{observe, ops_missing, version_vector};
use aitvaras_sync::{DeviceId, Timestamp};
use common::migrated;
use proptest::prelude::*;
use rusqlite::Connection;
use uuid::Uuid;

struct Peer {
    conn: Connection,
    device: DeviceId,
    /// Lamport-style stand-in for the HLC: above everything seen.
    clock: u64,
    next_id: u128,
}

impl Peer {
    fn new(device: u128) -> Self {
        let mut conn = Connection::open_in_memory().expect("db");
        conn.deserialize_read_exact("main", migrated(), migrated().len(), false)
            .expect("copy the database");
        Peer {
            conn,
            device: DeviceId(device),
            clock: 0,
            next_id: device << 64,
        }
    }

    fn local(&mut self, kind: EntityKind, entity: u128, field: &str, value: u8) {
        self.clock += 1;
        self.next_id += 1;
        let op = Op {
            id: Uuid::from_u128(self.next_id),
            ts: Timestamp {
                wall_ms: self.clock,
                counter: 0,
                device: self.device,
            },
            kind,
            entity: Uuid::from_u128(entity + 1),
            field: field.to_owned(),
            value: serde_json::Value::from(value),
        };
        apply_op(&self.conn, &op).expect("apply");
    }

    /// Pulls from `from` in chunks of `limit`, stopping after `chunks`
    /// chunks (None: until done). Returns whether it finished.
    fn pull(&mut self, from: &Peer, limit: usize, chunks: Option<usize>) -> bool {
        let mut taken = 0;
        let mut vector = version_vector(&self.conn).expect("vv");
        loop {
            let (ops, more) = ops_missing(&from.conn, &vector, limit).expect("missing");
            for op in &ops {
                self.clock = self.clock.max(op.ts.wall_ms);
                apply_op(&self.conn, op).expect("apply");
            }
            observe(&mut vector, &ops);
            taken += 1;
            if !more {
                return true;
            }
            if chunks.is_some_and(|c| taken >= c) {
                return false;
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Step {
    Local {
        peer: usize,
        settings: bool,
        entity: u128,
        field: u8,
        value: u8,
    },
    Pull {
        to: usize,
        from: usize,
        limit: usize,
        chunks: Option<usize>,
    },
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0usize..3, any::<bool>(), 0u128..3, 0u8..2, 0u8..4).prop_map(
            |(peer, settings, entity, field, value)| Step::Local {
                peer,
                settings,
                entity,
                field,
                value
            }
        ),
        (0usize..3, 0usize..3, 1usize..4, prop::option::of(1usize..3)).prop_map(
            |(to, from, limit, chunks)| Step::Pull {
                to,
                from,
                limit,
                chunks
            }
        ),
    ]
}

fn run(peers: &mut [Peer], step: &Step) {
    match *step {
        Step::Local {
            peer,
            settings,
            entity,
            field,
            value,
        } => {
            let kind = if settings {
                EntityKind::ToolMark
            } else {
                EntityKind::Project
            };
            let field = if field == 0 { "name" } else { "deleted" };
            peers[peer].local(kind, entity, field, value);
        }
        Step::Pull {
            to,
            from,
            limit,
            chunks,
        } if to != from => {
            let (a, b) = if to < from {
                let (l, r) = peers.split_at_mut(from);
                (&mut l[to], &r[0])
            } else {
                let (l, r) = peers.split_at_mut(to);
                (&mut r[0], &l[from])
            };
            a.pull(b, limit, chunks);
        }
        Step::Pull { .. } => {}
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn partial_pulls_through_any_peer_converge(steps in prop::collection::vec(step(), 0..60)) {
        let mut peers = vec![Peer::new(1), Peer::new(2), Peer::new(3)];
        for s in &steps {
            run(&mut peers, s);
        }
        // Peer 1 is the meeting point (the server): everyone syncs with it
        // completely, then once more so peer 1's news reaches all.
        for _ in 0..2 {
            for other in [0usize, 2] {
                run(&mut peers, &Step::Pull { to: 1, from: other, limit: 2, chunks: None });
                run(&mut peers, &Step::Pull { to: other, from: 1, limit: 2, chunks: None });
            }
        }
        let a = registers_digest(&peers[0].conn).expect("digest");
        let b = registers_digest(&peers[1].conn).expect("digest");
        let c = registers_digest(&peers[2].conn).expect("digest");
        prop_assert_eq!(&a, &b);
        prop_assert_eq!(&b, &c);
        // Nothing left to send in either direction.
        for (x, y) in [(0usize, 1usize), (1, 0), (2, 1), (1, 2)] {
            let vector = version_vector(&peers[x].conn).expect("vv");
            let (ops, more) = ops_missing(&peers[y].conn, &vector, 100).expect("missing");
            prop_assert!(!more);
            // Ops may still flow if a peer pruned a superseded op the other
            // kept; they must change nothing.
            for op in ops {
                prop_assert!(!apply_op(&peers[x].conn, &op).expect("apply"));
            }
        }
    }
}

#[test]
fn an_empty_vector_gets_everything_in_order_and_chunks_report_more() {
    let mut a = Peer::new(7);
    for v in 0..5 {
        a.local(EntityKind::Project, 0, "name", v);
    }
    let empty = Default::default();
    let (first, more) = ops_missing(&a.conn, &empty, 3).expect("missing");
    assert!(more);
    assert_eq!(first.len(), 3);
    assert!(first.windows(2).all(|w| w[0].ts < w[1].ts));
    let (all, more) = ops_missing(&a.conn, &empty, 10).expect("missing");
    assert!(!more);
    assert_eq!(all.len(), 5);
    let vector = version_vector(&a.conn).expect("vv");
    assert_eq!(vector.get(&DeviceId(7)).map(|t| t.wall_ms), Some(5));
    let (none, more) = ops_missing(&a.conn, &vector, 10).expect("missing");
    assert!(none.is_empty() && !more);
}
