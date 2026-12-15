//! The user's replicated list of devices: a removal recorded anywhere is
//! final, whatever is recorded after it or the devices' clocks say, and
//! the startup record never hides it.
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::{MirrorSetting, RunsOn, StorageMode};
use aitvaras_store::devices::{Standing, key_in_use, replace_key, standing, successor};
use aitvaras_store::ops::all_ops;
use common::{Peer, open};

const Y: &str = "abababababababababababababababababababababababababababababababab";
const Z: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

/// Gives `to` every op `from` has.
fn sync(from: &Peer, to: &Peer) {
    let ops = from.store.read(all_ops).unwrap();
    to.store
        .write_blocking(move |ctx| ctx.merge_remote(&ops))
        .unwrap();
}

fn of(peer: &Peer) -> Standing {
    peer.store.read(|c| standing(c, Y)).unwrap()
}

#[test]
fn a_removal_is_final_whatever_comes_after_or_the_clocks_say() {
    let (dz, dx) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (z, x) = (open(dz.path(), 1), open(dx.path(), 2));
    // Z's clock runs 30 s fast: its pairing looks later than X's removal.
    z.clock.advance_ms(30_000);
    assert_eq!(of(&z), Standing::Unknown);
    z.store.write_blocking(|ctx| ctx.record_paired(Y)).unwrap();
    sync(&z, &x);
    assert_eq!(of(&x), Standing::Paired);
    x.store.write_blocking(|ctx| ctx.record_removed(Y)).unwrap();
    sync(&x, &z);
    assert_eq!(of(&x), Standing::Removed);
    assert_eq!(of(&z), Standing::Removed);

    // The removed device, or any device that still trusts it, records it
    // as paired again: it stays removed everywhere.
    z.clock.advance_ms(60_000);
    z.store.write_blocking(|ctx| ctx.record_paired(Y)).unwrap();
    sync(&z, &x);
    assert_eq!(of(&z), Standing::Removed);
    assert_eq!(of(&x), Standing::Removed);
}

#[test]
fn the_startup_record_never_hides_a_removal() {
    let (dc, dd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (c, d) = (open(dc.path(), 3), open(dd.path(), 4));
    c.store.write_blocking(|ctx| ctx.record_removed(Y)).unwrap();
    // D starts up later, before it synced, and still trusts Y.
    d.clock.advance_ms(10_000);
    assert!(d.store.write_blocking(|ctx| ctx.record_known(Y)).unwrap());
    assert_eq!(of(&d), Standing::Paired);
    sync(&d, &c);
    sync(&c, &d);
    assert_eq!(of(&c), Standing::Removed);
    assert_eq!(of(&d), Standing::Removed);
    // It's written only once, never over a record already here.
    assert!(!d.store.write_blocking(|ctx| ctx.record_known(Y)).unwrap());
}

/// Protocol 1.3 refuses a whole batch that holds a kind it doesn't know,
/// so device records use one it does.
#[test]
fn an_older_device_can_read_every_op_the_device_list_writes() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 5);
    peer.store
        .write_blocking(|ctx| {
            ctx.record_known(Y)?;
            ctx.record_paired(Y)?;
            ctx.record_removed(Y)?;
            ctx.record_addrs(Z, &["192.0.2.7:4000".parse().unwrap()])?;
            replace_key(ctx, Y, Z, &mut |_, _, _| None)
        })
        .unwrap();
    let ops = peer.store.read(all_ops).unwrap();
    assert!(!ops.is_empty());
    for op in ops {
        assert!(
            [
                "project",
                "grant",
                "mcpServer",
                "mcpServerProject",
                "toolMark"
            ]
            .contains(&op.kind.as_str()),
            "{op:?}"
        );
    }
    // And they are no tool marks.
    let marks = peer
        .store
        .read(|c| aitvaras_store::mcp::tool_marks(c, uuid::Uuid::nil()))
        .unwrap();
    assert!(marks.is_empty());
}

/// A device that came back is meant wherever its old key is named, on
/// every device; each key only ever leads to one the user paired.
#[test]
fn a_replaced_key_means_the_new_one() {
    let (dz, dx) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (z, x) = (open(dz.path(), 1), open(dx.path(), 2));
    let next = |peer: &Peer, id: &str| peer.store.read(|c| successor(c, id)).unwrap();
    x.store.write_blocking(|ctx| ctx.record_paired(Y)).unwrap();
    sync(&x, &z);
    assert_eq!(next(&z, Y), Y);
    z.store
        .write_blocking(|ctx| replace_key(ctx, Y, Z, &mut |_, _, _| None))
        .unwrap();
    assert_eq!(key(&z), Some(Z.to_owned()));
    assert_eq!(of(&z), Standing::Removed);
    assert_eq!(next(&z, Y), Z);
    sync(&z, &x);
    assert_eq!(next(&x, Y), Z);
    assert_eq!(key(&x), None, "each device has its own");
    // The new one is removed too: it's still the one that is meant.
    x.store.write_blocking(|ctx| ctx.record_removed(Z)).unwrap();
    assert_eq!(next(&x, Y), Z);
}

fn key(peer: &Peer) -> Option<String> {
    peer.store.read(key_in_use).unwrap()
}

/// Attack: a device claims another was replaced. Only a removed key's
/// settings follow, and never to a key nobody paired.
#[test]
fn a_replacement_claimed_for_a_device_in_use_redirects_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| {
            let project = ctx.create_project("Site")?.id;
            ctx.set_project_storage(project, &StorageMode::OneDevice { device: Y.into() })?;
            ctx.set_project_runs_on(project, &RunsOn::Device { device: Y.into() })?;
            ctx.set_project_mirrors(
                project,
                &MirrorSetting::Selected {
                    devices: vec![Y.into(), Z.into()],
                },
            )?;
            // The claim, without the removal.
            replace_key(ctx, Y, Z, &mut |_, _, _| None)?;
            ctx.conn().execute(
                "DELETE FROM registers WHERE kind = 'toolMark' AND field = 'revokedMs'",
                [],
            )?;
            ctx.record_paired(Y)?;
            Ok(project)
        })
        .unwrap();
    let settings = |peer: &Peer| {
        peer.store
            .read(move |c| aitvaras_store::ops::project_settings(c, project))
            .unwrap()
    };
    assert_eq!(peer.store.read(|c| successor(c, Y)).unwrap(), Y);
    assert_eq!(
        settings(&peer).storage,
        StorageMode::OneDevice { device: Y.into() }
    );
    // Removed, and the new key isn't one of the user's: still itself.
    peer.store
        .write_blocking(|ctx| {
            ctx.record_removed(Y)?;
            ctx.conn().execute(
                "UPDATE registers SET value = '\"ee\"' WHERE field = 'replacedBy'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(peer.store.read(|c| successor(c, Y)).unwrap(), Y);
    // A loop ends.
    peer.store
        .write_blocking(|ctx| {
            ctx.conn().execute(
                "UPDATE registers SET value = ?1 WHERE field = 'replacedBy'",
                [format!("\"{Y}\"")],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(peer.store.read(|c| successor(c, Y)).unwrap(), Y);
    // The real thing.
    peer.store
        .write_blocking(|ctx| replace_key(ctx, Y, Z, &mut |_, _, _| None))
        .unwrap();
    let now = settings(&peer);
    assert_eq!(now.storage, StorageMode::OneDevice { device: Z.into() });
    assert_eq!(now.runs_on, RunsOn::Device { device: Z.into() });
    assert_eq!(
        now.mirrors,
        MirrorSetting::Selected {
            devices: vec![Z.into()]
        },
        "named once"
    );
}

const W: &str = "efefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefef";

fn addr(s: &str) -> std::net::SocketAddr {
    s.parse().unwrap()
}

/// A device paired on one device counts on every device that syncs, also
/// one that never met it; a removal takes it off everywhere, and its
/// startup record can't bring it back.
#[test]
fn every_device_learns_the_paired_ones_and_their_removal() {
    use aitvaras_store::devices::paired;
    let (dz, dx) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (z, x) = (open(dz.path(), 6), open(dx.path(), 7));
    z.store
        .write_blocking(|ctx| {
            ctx.record_paired(Y)?;
            ctx.record_paired(&Z.to_ascii_uppercase())
        })
        .unwrap();
    sync(&z, &x);
    assert_eq!(
        x.store.read(paired).unwrap(),
        vec![Y.to_owned(), Z.to_owned()]
    );
    x.store.write_blocking(|ctx| ctx.record_removed(Y)).unwrap();
    sync(&x, &z);
    z.store
        .write_blocking(|ctx| ctx.record_known(Y).map(drop))
        .unwrap();
    assert_eq!(z.store.read(paired).unwrap(), vec![Z.to_owned()]);
    assert_eq!(x.store.read(paired).unwrap(), vec![Z.to_owned()]);
}

/// A record whose ID doesn't come from the key it names, or that names no
/// key, pins nothing.
#[test]
fn a_record_about_another_key_or_no_key_pins_nothing() {
    use aitvaras_store::devices::paired;
    use aitvaras_store::ops::{EntityKind, Op};
    let (dz, dx) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (z, x) = (open(dz.path(), 8), open(dx.path(), 9));
    z.store.write_blocking(|ctx| ctx.record_paired(Y)).unwrap();
    let mut ops: Vec<Op> = z.store.read(all_ops).unwrap();
    for op in &mut ops {
        if op.kind == EntityKind::ToolMark && op.field == "meshId" {
            op.value = serde_json::Value::from(W);
        }
    }
    let mut bogus = ops.clone();
    for op in &mut bogus {
        op.id = uuid::Uuid::new_v4();
        op.entity = uuid::Uuid::new_v4();
        if op.field == "meshId" {
            op.value = serde_json::Value::from("not a key");
        }
    }
    ops.extend(bogus);
    x.store
        .write_blocking(move |ctx| ctx.merge_remote(&ops))
        .unwrap();
    assert!(x.store.read(paired).unwrap().is_empty());
}

/// A listening device's addresses reach the others; garbage, addresses
/// no other device can use and duplicates are dropped, and recording the
/// same list again writes nothing.
#[test]
fn addresses_travel_and_only_usable_ones_count() {
    use aitvaras_store::devices::{MAX_ADDRS, addresses};
    let (dz, dx) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (z, x) = (open(dz.path(), 10), open(dx.path(), 11));
    let wanted = vec![
        addr("192.0.2.7:4000"),
        addr("127.0.0.1:4000"),
        addr("[2001:db8::7]:4000"),
    ];
    let given = vec![
        addr("192.0.2.7:4000"),
        addr("127.0.0.1:4000"),
        addr("0.0.0.0:4000"),
        addr("192.0.2.8:0"),
        addr("[fe80::1]:4000"),
        addr("224.0.0.1:4000"),
        addr("169.254.1.1:4000"),
        addr("[2001:db8::7]:4000"),
        addr("192.0.2.7:4000"),
    ];
    assert!(
        z.store
            .write_blocking({
                let given = given.clone();
                move |ctx| ctx.record_addrs(Y, &given)
            })
            .unwrap()
    );
    let before = z.store.read(all_ops).unwrap().len();
    assert!(
        !z.store
            .write_blocking(move |ctx| ctx.record_addrs(Y, &given))
            .unwrap()
    );
    assert_eq!(z.store.read(all_ops).unwrap().len(), before);
    // A device that never listened records nothing.
    assert!(
        !z.store
            .write_blocking(|ctx| ctx.record_addrs(Z, &[]))
            .unwrap()
    );
    sync(&z, &x);
    assert_eq!(x.store.read(|c| addresses(c, Y)).unwrap(), wanted);
    // Addresses alone don't make a device count.
    assert_eq!(
        x.store
            .read(|c| aitvaras_store::devices::standing(c, Y))
            .unwrap(),
        Standing::Unknown
    );

    // A newer list replaces the older one, and an empty one says it stopped.
    z.clock.advance_ms(1_000);
    let many: Vec<_> = (1..=40u16)
        .map(|p| addr(&format!("198.51.100.1:{p}")))
        .collect();
    z.store
        .write_blocking(move |ctx| ctx.record_addrs(Y, &many))
        .unwrap();
    sync(&z, &x);
    assert_eq!(x.store.read(|c| addresses(c, Y)).unwrap().len(), MAX_ADDRS);
    z.clock.advance_ms(1_000);
    assert!(
        z.store
            .write_blocking(|ctx| ctx.record_addrs(Y, &[]))
            .unwrap()
    );
    sync(&z, &x);
    assert!(x.store.read(|c| addresses(c, Y)).unwrap().is_empty());
}

/// Malformed address records from another device are read as no
/// addresses, never as an error.
#[test]
fn malformed_address_records_read_as_none() {
    use aitvaras_store::devices::addresses;
    use aitvaras_store::ops::{EntityKind, Op};
    let (dz, dx) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (z, x) = (open(dz.path(), 12), open(dx.path(), 13));
    z.store
        .write_blocking(|ctx| ctx.record_addrs(Y, &[addr("192.0.2.7:4000")]))
        .unwrap();
    let template: Op = z
        .store
        .read(all_ops)
        .unwrap()
        .into_iter()
        .find(|op| op.kind == EntityKind::ToolMark && op.field == "addrs")
        .unwrap();
    for (i, value) in [
        serde_json::json!("192.0.2.7:4000"),
        serde_json::json!({"a": 1}),
        serde_json::json!([1, null, "x".repeat(10_000), "192.0.2.9"]),
    ]
    .into_iter()
    .enumerate()
    {
        let mut op = template.clone();
        op.id = uuid::Uuid::new_v4();
        op.value = value;
        // Each one newer than the last, so it wins.
        op.ts.counter += u32::try_from(i).unwrap() + 1;
        x.store
            .write_blocking(move |ctx| ctx.merge_remote(&[op]))
            .unwrap();
        assert!(x.store.read(|c| addresses(c, Y)).unwrap().is_empty());
    }
}

/// Attack: addresses written so a plain check misses what they are (an
/// IPv4 address inside an IPv6 one) count like the plain form.
#[test]
fn disguised_addresses_dont_count() {
    use aitvaras_store::devices::addresses;
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 14);
    let given = [
        addr("[::ffff:0.0.0.0]:4000"),
        addr("[::ffff:224.0.0.1]:4000"),
        addr("[::ffff:169.254.1.1]:4000"),
        addr("[::ffff:255.255.255.255]:4000"),
        addr("[::ffff:192.0.2.7]:4000"),
    ];
    peer.store
        .write_blocking(move |ctx| ctx.record_addrs(Y, &given))
        .unwrap();
    assert_eq!(
        peer.store.read(|c| addresses(c, Y)).unwrap(),
        vec![addr("[::ffff:192.0.2.7]:4000")]
    );
}

/// Attack: a removed device plants a second key through one that hasn't
/// heard of the removal, dated a day ahead, so it waits where no list
/// shows it. Hearing of the removal drops it: it never starts to count
/// after the user checked the list. Whether the removal is recorded here,
/// arrives, or waited for the clock too.
#[test]
fn a_key_planted_for_later_never_counts_after_a_removal() {
    use aitvaras_store::devices::paired;
    const DAY: u64 = 86_400_000;
    for heard in ["recorded here", "arrives", "waited too"] {
        let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let [thief, b, other] = [15, 16, 17].map(|n| open(dirs[n as usize - 15].path(), n));
        b.store.write_blocking(|ctx| ctx.record_paired(Y)).unwrap();
        if heard == "waited too" {
            // From a device whose clock runs ahead too, a little less.
            other.clock.advance_ms(DAY - 1_000);
            other
                .store
                .write_blocking(|ctx| ctx.record_removed(Y))
                .unwrap();
            sync(&other, &b);
        }
        thief.clock.advance_ms(DAY);
        thief
            .store
            .write_blocking(|ctx| {
                ctx.record_paired(W)?;
                ctx.record_known(Z)?;
                ctx.create_project("Kept").map(drop)
            })
            .unwrap();
        sync(&thief, &b);
        assert_eq!(b.store.read(paired).unwrap(), vec![Y.to_owned()], "{heard}");
        match heard {
            "recorded here" => b.store.write_blocking(|ctx| ctx.record_removed(Y)).unwrap(),
            "arrives" => {
                other
                    .store
                    .write_blocking(|ctx| ctx.record_removed(Y))
                    .unwrap();
                sync(&other, &b);
            }
            _ => {}
        }
        b.clock.advance_ms(DAY + 1_000);
        b.store
            .write_blocking(|ctx| ctx.retry_quarantined())
            .unwrap();
        assert!(b.store.read(paired).unwrap().is_empty(), "{heard}");
        // Nothing but pairings is dropped.
        let projects = b.store.read(aitvaras_store::ops::list_projects).unwrap();
        assert!(projects.iter().any(|p| p.name == "Kept"), "{heard}");
    }
}

/// The documented limit (devices-and-sync.md, "The list of devices"): a
/// second key planted before the removal was heard counts, shows in the
/// list, and is removed like any device.
#[test]
fn a_second_key_planted_in_time_shows_in_the_list_until_removed() {
    use aitvaras_store::devices::paired;
    let (dt, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (thief, b) = (open(dt.path(), 18), open(db.path(), 19));
    b.store.write_blocking(|ctx| ctx.record_paired(Y)).unwrap();
    thief
        .store
        .write_blocking(|ctx| ctx.record_paired(W))
        .unwrap();
    sync(&thief, &b);
    b.store.write_blocking(|ctx| ctx.record_removed(Y)).unwrap();
    assert_eq!(b.store.read(paired).unwrap(), vec![W.to_owned()]);
    b.store.write_blocking(|ctx| ctx.record_removed(W)).unwrap();
    sync(&thief, &b);
    assert!(b.store.read(paired).unwrap().is_empty());
}

/// Attack: another device's record names addresses its own app would never
/// record. They are dropped when read, not only when written.
#[test]
fn unusable_addresses_from_another_device_dont_count() {
    use aitvaras_store::devices::addresses;
    let (dz, dx) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (z, x) = (open(dz.path(), 20), open(dx.path(), 21));
    z.store
        .write_blocking(|ctx| ctx.record_addrs(Y, &[addr("192.0.2.7:4000")]))
        .unwrap();
    let mut ops = z.store.read(all_ops).unwrap();
    for op in ops.iter_mut().filter(|op| op.field == "addrs") {
        op.value = serde_json::json!([
            "0.0.0.0:4000",
            "192.0.2.8:0",
            "224.0.0.1:4000",
            "169.254.1.1:4000",
            "[::ffff:0.0.0.0]:4000",
            "192.0.2.9:4000",
        ]);
    }
    x.store
        .write_blocking(move |ctx| ctx.merge_remote(&ops))
        .unwrap();
    assert_eq!(
        x.store.read(|c| addresses(c, Y)).unwrap(),
        vec![addr("192.0.2.9:4000")]
    );
}
