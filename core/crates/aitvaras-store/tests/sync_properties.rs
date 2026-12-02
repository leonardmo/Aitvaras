//! The op log converges (D8): the same ops, in any order, any number of
//! times, on any peer, give the same registers.

mod common;

use aitvaras_store::ops::{EntityKind, Op, apply_op, list_projects, registers_digest};
use aitvaras_sync::{DeviceId, Timestamp};
use common::open;
use proptest::prelude::*;
use uuid::Uuid;

fn op_strategy() -> impl Strategy<Value = Op> {
    (
        0u64..20, // wall: few values, so timestamps collide often
        0u32..3,  // counter
        1u128..4, // device
        0u128..3, // entity
        prop::sample::select(vec!["name", "createdMs", "deleted"]),
        0u8..4, // value
    )
        .prop_map(|(wall, counter, device, entity, field, v)| {
            let value = match field {
                "deleted" => serde_json::Value::Bool(v % 2 == 0),
                "createdMs" => serde_json::Value::from(v),
                _ => serde_json::Value::from(format!("name {v}")),
            };
            // The op id is derived from its content, so the same generated
            // op is the same op everywhere (a duplicate delivery).
            let id = Uuid::from_u128(
                (u128::from(wall) << 80)
                    | (u128::from(counter) << 64)
                    | (device << 48)
                    | (entity << 32)
                    | (u128::from(field.len() as u8) << 8)
                    | u128::from(v),
            );
            Op {
                id,
                ts: Timestamp {
                    wall_ms: 1_000 + wall,
                    counter,
                    device: DeviceId(device),
                },
                kind: EntityKind::Project,
                entity: Uuid::from_u128(entity + 1),
                field: field.to_owned(),
                value,
            }
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn any_order_and_duplicates_converge(
        ops in prop::collection::vec(op_strategy(), 0..40),
        seed in any::<u64>(),
    ) {
        // Ops with equal (timestamp, entity, field) but different values
        // can't come from a real HLC (timestamps are unique per device), so
        // keep the first of each.
        let mut unique: Vec<Op> = Vec::new();
        for op in ops {
            if !unique.iter().any(|u| u.ts == op.ts) {
                unique.push(op);
            }
        }

        let mut shuffled = unique.clone();
        shuffled.reverse();
        let k = (seed as usize) % (shuffled.len().max(1));
        shuffled.rotate_left(k);
        let mut with_duplicates = shuffled.clone();
        with_duplicates.extend(unique.iter().step_by(2).cloned());

        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let a = open(dir_a.path(), 1);
        let b = open(dir_b.path(), 2);
        let ordered = unique.clone();
        a.store.write_blocking(move |ctx| {
            for op in &ordered { apply_op(ctx.conn(), op)?; }
            Ok(())
        }).unwrap();
        b.store.write_blocking(move |ctx| {
            for op in &with_duplicates { apply_op(ctx.conn(), op)?; }
            Ok(())
        }).unwrap();

        prop_assert_eq!(
            a.store.read(registers_digest).unwrap(),
            b.store.read(registers_digest).unwrap()
        );
        prop_assert_eq!(
            a.store.read(list_projects).unwrap(),
            b.store.read(list_projects).unwrap()
        );
    }
}

#[test]
fn merging_another_peers_ops_moves_the_clock_past_them() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let a = open(dir_a.path(), 1);
    let b = open(dir_b.path(), 2);
    // Peer B's clock runs 30 s ahead (within the allowed drift).
    b.clock.advance_ms(30_000);
    b.store
        .write_blocking(|ctx| ctx.create_project("From B"))
        .unwrap();
    let from_b = b.store.read(aitvaras_store::ops::all_ops).unwrap();
    let newest_b = from_b.iter().map(|op| op.ts).max().unwrap();

    let merged = a
        .store
        .write_blocking(move |ctx| ctx.merge_remote(&from_b))
        .unwrap();
    assert_eq!(merged, 2);
    a.store
        .write_blocking(|ctx| ctx.create_project("From A"))
        .unwrap();
    let newest_a = a
        .store
        .read(aitvaras_store::ops::all_ops)
        .unwrap()
        .into_iter()
        .filter(|op| op.ts.device == a.store.device())
        .map(|op| op.ts)
        .max()
        .unwrap();
    assert!(newest_a > newest_b, "local ops after a merge sort after it");
    assert_eq!(a.store.read(list_projects).unwrap().len(), 2);
}
