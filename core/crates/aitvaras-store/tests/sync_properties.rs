//! The op log converges (D8): the same ops, in any order, any number of
//! times, on any peer, give the same registers.

mod common;

use aitvaras_store::Change;
use aitvaras_store::ops::{EntityKind, Op, all_ops, apply_op, list_projects, registers_digest};
use aitvaras_store::replication::{clock_off_devices, ops_missing, version_vector};
use aitvaras_sync::{DeviceId, Timestamp};
use common::{open, open_migrated, open_with};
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
        let a = open_migrated(dir_a.path(), 1);
        let b = open_migrated(dir_b.path(), 2);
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

    #[test]
    fn peers_converge_after_a_clock_jump(
        hours in 1u64..24,
        steps in 1usize..10,
        seed in any::<usize>(),
    ) {
        let dirs: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let peers: Vec<_> = dirs.iter().enumerate()
            .map(|(i, dir)| open_migrated(dir.path(), i as u64 + 1))
            .collect();
        let [a, b, c] = peers.as_slice() else { unreachable!() };
        c.store.write_blocking(|ctx| ctx.create_project("Before the jump")).unwrap();
        let before = c.store.read(all_ops).unwrap();
        a.store.write_blocking(move |ctx| ctx.merge_remote(&before)).unwrap();

        // The sender's physical clock jumps forward and is then corrected.
        let normal_ms = c.store.now_ms();
        let jump_ms = hours * 3_600_000;
        c.clock.advance_ms(jump_ms);
        for i in 0..steps {
            c.store.write_blocking(move |ctx| ctx.create_project(&format!("Future {i}"))).unwrap();
        }
        c.clock.set_ms(normal_ms);
        c.store.write_blocking(|ctx| ctx.create_project("After correction")).unwrap();

        b.store.write_blocking(|ctx| ctx.create_project("Healthy")).unwrap();
        let mut batch = c.store.read(all_ops).unwrap();
        batch.extend(b.store.read(all_ops).unwrap());
        let offset = seed % batch.len();
        batch.rotate_left(offset);
        batch.push(batch[0].clone());
        let a_changed = a.store.write_blocking(move |ctx| ctx.merge_remote(&batch)).unwrap();
        prop_assert_eq!(a_changed, 2);
        prop_assert_eq!(a.store.read(clock_off_devices).unwrap(), vec![c.store.device()]);
        prop_assert_eq!(a.store.read(list_projects).unwrap().len(), 2);

        // A healthy peer can receive and relay accepted changes while
        // quarantined ops wait. The author cursor still describes applied ops.
        let b_vector = b.store.read(version_vector).unwrap();
        let (relay, _) = a.store.read(|conn| ops_missing(conn, &b_vector, 100)).unwrap();
        prop_assert_eq!(relay.len(), 2);
        b.store.write_blocking(move |ctx| ctx.merge_remote(&relay)).unwrap();
        prop_assert_eq!(b.store.read(list_projects).unwrap().len(), 2);
        let c_vector = c.store.read(version_vector).unwrap();
        let (relay, _) = b.store.read(|conn| ops_missing(conn, &c_vector, 100)).unwrap();
        c.store.write_blocking(move |ctx| ctx.merge_remote(&relay)).unwrap();

        // The sender's immutable future stamps remain in order. Catching up
        // lets A apply its stored copy and relay it with the sender offline.
        a.clock.advance_ms(jump_ms);
        b.clock.advance_ms(jump_ms);
        a.store.write_blocking(|ctx| ctx.retry_quarantined()).unwrap();
        let b_vector = b.store.read(version_vector).unwrap();
        let (relay, _) = a.store.read(|conn| ops_missing(conn, &b_vector, 100)).unwrap();
        b.store.write_blocking(move |ctx| ctx.merge_remote(&relay)).unwrap();
        let expected = c.store.read(registers_digest).unwrap();
        for peer in [a, b] {
            prop_assert_eq!(peer.store.read(registers_digest).unwrap(), expected.clone());
            prop_assert!(peer.store.read(clock_off_devices).unwrap().is_empty());
        }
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

#[tokio::test]
async fn quarantine_survives_reopen_and_retries_with_no_connection() {
    let dir = tempfile::tempdir().unwrap();
    let receiver = open(dir.path(), 1);
    let future = Op {
        id: Uuid::from_u128(42),
        ts: Timestamp {
            wall_ms: receiver.store.now_ms() + 60_100,
            counter: 0,
            device: DeviceId(2),
        },
        kind: EntityKind::Project,
        entity: Uuid::from_u128(43),
        field: "name".into(),
        value: serde_json::json!("Waiting for the clock"),
    };
    let copies = vec![future.clone(), future.clone()];
    assert_eq!(
        receiver
            .store
            .write(move |ctx| ctx.merge_remote(&copies))
            .await
            .unwrap(),
        0
    );
    let clock = receiver.clock.clone();
    let ids = receiver.ids.clone();
    drop(receiver);
    let store = open_with(dir.path(), clock.clone(), ids);
    assert_eq!(store.read(clock_off_devices).unwrap(), vec![DeviceId(2)]);
    assert!(store.read(all_ops).unwrap().is_empty());

    let mut changes = store.subscribe();
    clock.advance_ms(100);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while changes.recv().await.unwrap() != Change::SyncClock {}
    })
    .await
    .unwrap();
    assert_eq!(store.read(all_ops).unwrap(), vec![future.clone()]);
    assert!(store.read(clock_off_devices).unwrap().is_empty());

    // A replay of an already stored op must not recreate the warning
    // even if the receiving clock moves back in the meantime.
    clock.set_ms(store.now_ms() - 100);
    store
        .write(move |ctx| ctx.merge_remote(&[future]))
        .await
        .unwrap();
    assert!(store.read(clock_off_devices).unwrap().is_empty());
}

#[test]
fn an_applied_op_cannot_advance_replication_past_a_quarantined_op_from_its_author() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let a = open(dir_a.path(), 1);
    let b = open(dir_b.path(), 2);

    let jump_ms = 3_600_000;
    a.clock.advance_ms(jump_ms);
    a.store
        .write_blocking(|ctx| ctx.create_project("Earlier"))
        .unwrap();
    let earlier = a.store.read(all_ops).unwrap();
    b.store
        .write_blocking(move |ctx| ctx.merge_remote(&earlier))
        .unwrap();
    assert_eq!(
        b.store.read(clock_off_devices).unwrap(),
        vec![a.store.device()]
    );

    let later = a
        .store
        .write_blocking(|ctx| {
            let project = ctx.create_project("Later")?;
            Ok(project.id.0)
        })
        .unwrap();
    let later_ops: Vec<_> = a
        .store
        .read(all_ops)
        .unwrap()
        .into_iter()
        .filter(|op| op.entity == later)
        .collect();
    b.clock.advance_ms(jump_ms);
    b.store
        .write_blocking(move |ctx| ctx.merge_remote(&later_ops))
        .unwrap();
    b.store
        .write_blocking(|ctx| ctx.create_project("Healthy"))
        .unwrap();
    assert_eq!(b.store.read(list_projects).unwrap().len(), 2);
    assert!(
        !b.store
            .read(version_vector)
            .unwrap()
            .contains_key(&a.store.device())
    );
    let (outbound, _) = b
        .store
        .read(|conn| ops_missing(conn, &Default::default(), 100))
        .unwrap();
    assert_eq!(outbound.len(), 2);
    assert!(outbound.iter().all(|op| op.ts.device == b.store.device()));

    b.store
        .write_blocking(|ctx| ctx.retry_quarantined())
        .unwrap();
    let (outbound, _) = b
        .store
        .read(|conn| ops_missing(conn, &Default::default(), 100))
        .unwrap();
    assert_eq!(outbound.len(), 6);
    assert_eq!(b.store.read(list_projects).unwrap().len(), 3);
}
