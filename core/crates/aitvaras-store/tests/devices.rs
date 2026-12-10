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
