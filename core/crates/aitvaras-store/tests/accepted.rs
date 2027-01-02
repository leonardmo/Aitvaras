//! Which keys a device accepts (D9): only through records signed by
//! devices it already accepts, whatever the replicated list says. The
//! signatures here are stand-ins; the real ones are tested with the
//! devices' keys in `aitvaras-viewmodels/tests/approval.rs`.
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_store::WriteCtx;
use aitvaras_store::accepted::{
    Accepted, DeviceRole, RecordKind, Signed, accepted, clean_name, forgotten, group, is_grouped,
    proofs_about, short_code, taken_back, to_tell, waiting,
};
use aitvaras_store::devices::paired;
use aitvaras_store::ops::{EntityKind, Op, all_ops};
use common::{Peer, open_migrated};
use proptest::prelude::*;
use rusqlite::params;

use DeviceRole::{Screen, Server};
use RecordKind::{Approve, Introduce, Role};

/// A device's mesh ID in these tests.
fn id(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

const MAC: u8 = 1;
const PHONE: u8 = 2;
const SERVER: u8 = 3;
const NEW: u8 = 9;
const OTHER: u8 = 10;

fn verify(signer: &str, cert: &[u8], message: &[u8], sig: &[u8]) -> bool {
    cert == signer.as_bytes() && sig == [signer.as_bytes(), message].concat()
}

fn sign(record: Signed) -> Signed {
    let signer = record.signer.clone();
    let sig = [signer.as_bytes(), &record.message()].concat();
    record.sign_with(signer.as_bytes(), &sig)
}

fn record(kind: RecordKind, key: u8, role: DeviceRole, signer: u8, at_ms: u64) -> Signed {
    sign(Signed::new(
        kind,
        &id(key),
        role,
        "New one",
        &id(signer),
        at_ms,
    ))
}

/// A device that is `me` and accepts `others`.
fn device(
    dir: &tempfile::TempDir,
    seed: u64,
    me: (u8, DeviceRole),
    others: &[(u8, DeviceRole)],
) -> Peer {
    let peer = open_migrated(dir.path(), seed);
    let others = others.to_vec();
    peer.store
        .write_blocking(move |ctx| {
            ctx.start_accepting(&id(me.0), me.1, &[])?;
            for (n, role) in others {
                ctx.accept_device(&id(n), Some(role), &format!("Device {n}"), false)?;
            }
            Ok(())
        })
        .unwrap();
    peer
}

/// Writes records into the log as a device that syncs would, unchecked.
fn plant(ctx: &mut WriteCtx<'_>, records: &[Signed]) {
    for record in records {
        ctx.local_op(
            EntityKind::ToolMark,
            uuid::Uuid::new_v4(),
            "signed",
            serde_json::to_value(record).unwrap(),
        )
        .unwrap();
    }
}

fn arrive(peer: &Peer, records: &[Signed]) -> Vec<String> {
    let records = records.to_vec();
    peer.store
        .write_blocking(move |ctx| {
            plant(ctx, &records);
            ctx.settle_devices(&verify)
        })
        .unwrap()
}

fn remove(peer: &Peer, n: u8) {
    peer.store
        .write_blocking(move |ctx| ctx.record_removed(&id(n)))
        .unwrap();
}

fn accepts(peer: &Peer, n: u8) -> bool {
    peer.store.read(paired).unwrap().contains(&id(n))
}

#[test]
fn a_key_needs_an_introduction_and_the_ok_of_another_screen() {
    let dir = tempfile::tempdir().unwrap();
    let mac = device(&dir, 1, (MAC, Screen), &[(PHONE, Screen), (SERVER, Server)]);
    assert!(arrive(&mac, &[record(Introduce, NEW, Screen, SERVER, 5)]).is_empty());
    let shown = mac.store.read(waiting).unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(
        (shown[0].mesh_id.clone(), shown[0].introduced_by.clone()),
        (id(NEW), id(SERVER))
    );
    assert_eq!(
        arrive(&mac, &[record(Approve, NEW, Screen, PHONE, 6)]),
        vec![id(NEW)]
    );
    assert!(accepts(&mac, NEW));
    assert!(mac.store.read(waiting).unwrap().is_empty());
    let new = mac.store.read(|c| accepted(c, &id(NEW))).unwrap().unwrap();
    assert_eq!((new.role, new.name.as_str()), (Some(Screen), "New one"));
    // Whatever happens to who signed for it, it stays.
    remove(&mac, PHONE);
    remove(&mac, SERVER);
    arrive(&mac, &[]);
    assert!(accepts(&mac, NEW));
    remove(&mac, NEW);
    arrive(
        &mac,
        &[
            record(Introduce, NEW, Screen, MAC, 7),
            record(Approve, NEW, Screen, MAC, 7),
        ],
    );
    assert!(!accepts(&mac, NEW), "a removal is final");
}

/// Attacks on a group with two screens and a server: none of these
/// records lets the key in, in one go or after the thief was removed.
#[test]
fn nothing_short_of_two_signatures_lets_a_key_in() {
    let forged = |mut r: Signed, change: fn(&mut Signed)| {
        change(&mut r);
        r
    };
    let intro = || record(Introduce, NEW, Screen, SERVER, 5);
    let yes = || record(Approve, NEW, Screen, PHONE, 6);
    let cases: Vec<(&str, Vec<Signed>)> = vec![
        (
            "the introducer approves itself",
            vec![
                record(Introduce, NEW, Screen, PHONE, 5),
                record(Approve, NEW, Screen, PHONE, 6),
            ],
        ),
        (
            "a server approves",
            vec![
                record(Introduce, NEW, Screen, PHONE, 5),
                record(Approve, NEW, Screen, SERVER, 6),
            ],
        ),
        (
            "a backdated introduction",
            vec![record(Introduce, NEW, Screen, PHONE, 0)],
        ),
        (
            "two introductions and no approval",
            vec![intro(), record(Introduce, NEW, Screen, PHONE, 5)],
        ),
        ("an approval and no introduction", vec![yes()]),
        (
            "an approval for another key",
            vec![intro(), record(Approve, OTHER, Screen, PHONE, 6)],
        ),
        (
            "an approval for another role",
            vec![intro(), record(Approve, NEW, Server, PHONE, 6)],
        ),
        (
            "an approval pasted onto this key",
            vec![
                intro(),
                forged(record(Approve, OTHER, Screen, PHONE, 6), |r| {
                    r.key = id(NEW)
                }),
            ],
        ),
        (
            "an approval pasted onto this role",
            vec![
                intro(),
                forged(record(Approve, NEW, Server, PHONE, 6), |r| r.role = Screen),
            ],
        ),
        (
            "an approval in another device's name",
            vec![
                record(Introduce, NEW, Screen, PHONE, 5),
                forged(record(Approve, NEW, Screen, SERVER, 6), |r| {
                    r.signer = id(MAC);
                }),
            ],
        ),
        (
            "an introduction passed off as an approval",
            vec![
                intro(),
                forged(record(Introduce, NEW, Screen, PHONE, 6), |r| {
                    r.kind = Approve;
                }),
            ],
        ),
        (
            "another time",
            vec![intro(), forged(yes(), |r| r.at_ms = 1)],
        ),
        (
            "no signature",
            vec![intro(), forged(yes(), |r| r.sig.clear())],
        ),
        (
            "signed by a key nobody accepted",
            vec![
                record(Introduce, NEW, Screen, OTHER, 5),
                record(Approve, NEW, Screen, OTHER, 6),
            ],
        ),
        (
            "the key signs for itself",
            vec![
                record(Introduce, NEW, Screen, NEW, 5),
                record(Approve, NEW, Screen, NEW, 6),
                record(Role, NEW, Screen, NEW, 6),
            ],
        ),
    ];
    for (what, records) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mac = device(&dir, 2, (MAC, Screen), &[(PHONE, Screen), (SERVER, Server)]);
        arrive(&mac, &records);
        assert!(!accepts(&mac, NEW), "{what}");
        assert!(!accepts(&mac, OTHER), "{what}");
        // Removing the phone (the thief's) doesn't make them enough.
        remove(&mac, PHONE);
        arrive(&mac, &[]);
        assert!(!accepts(&mac, NEW), "{what}, then the phone is removed");
    }
}

/// The unsigned fields of the list, however they are dated or ordered,
/// never count: both ways a key was planted before records were signed.
#[test]
fn unsigned_entries_never_count() {
    const DAY: u64 = 86_400_000;
    for ahead in ["meshId", "pairedMs", "both", "none"] {
        for removal_first in [false, true] {
            let dirs = [(); 2].map(|()| tempfile::tempdir().unwrap());
            let mac = device(
                &dirs[0],
                3,
                (MAC, Screen),
                &[(PHONE, Screen), (SERVER, Server)],
            );
            let thief = open_migrated(dirs[1].path(), 4);
            thief
                .store
                .write_blocking(|ctx| ctx.record_addrs(&id(NEW), &["192.0.2.7:1".parse().unwrap()]))
                .unwrap();
            let template: Op = thief
                .store
                .read(all_ops)
                .unwrap()
                .into_iter()
                .find(|op| op.field == "meshId")
                .unwrap();
            let op = |field: &str, value: serde_json::Value| {
                let mut op = template.clone();
                op.id = uuid::Uuid::new_v4();
                op.field = field.into();
                op.value = value;
                if ahead == field || ahead == "both" {
                    op.ts.wall_ms += DAY;
                }
                op
            };
            let planted = vec![
                op("meshId", id(NEW).into()),
                op("pairedMs", 1.into()),
                op("known", true.into()),
            ];
            let steps: [&dyn Fn(); 2] = [&|| remove(&mac, PHONE), &|| {
                let ops = planted.clone();
                mac.store
                    .write_blocking(move |ctx| ctx.merge_remote(&ops))
                    .unwrap();
            }];
            let order = if removal_first { [0, 1] } else { [1, 0] };
            for step in order {
                steps[step]();
                arrive(&mac, &[]);
            }
            mac.clock.advance_ms(DAY + 1_000);
            mac.store
                .write_blocking(|ctx| ctx.retry_quarantined())
                .unwrap();
            arrive(&mac, &[]);
            assert!(!accepts(&mac, NEW), "{ahead} {removal_first}");
            assert!(mac.store.read(waiting).unwrap().is_empty());
        }
    }
}

/// Once a device is removed, nothing it signed counts for a key that isn't
/// in yet, its introductions and its OKs alike. Keys it helped in before
/// stay in.
#[test]
fn a_removed_device_signs_nothing_that_counts() {
    let records = [
        record(Introduce, NEW, Server, SERVER, 5),
        record(Approve, NEW, Server, PHONE, 6),
    ];
    for gone in [&[PHONE][..], &[SERVER][..], &[PHONE, SERVER][..]] {
        let dir = tempfile::tempdir().unwrap();
        let mac = device(&dir, 5, (MAC, Screen), &[(PHONE, Screen), (SERVER, Server)]);
        for n in gone {
            remove(&mac, *n);
        }
        arrive(&mac, &records);
        assert!(!accepts(&mac, NEW), "{gone:?} removed");
        // Removed after the key got in: it stays in.
        let dir = tempfile::tempdir().unwrap();
        let mac = device(&dir, 5, (MAC, Screen), &[(PHONE, Screen), (SERVER, Server)]);
        arrive(&mac, &records);
        assert!(accepts(&mac, NEW));
        for n in gone {
            remove(&mac, *n);
        }
        arrive(&mac, &[]);
        assert!(accepts(&mac, NEW), "{gone:?} removed later");
    }
}

#[test]
fn the_only_screen_is_enough_by_itself_until_there_is_another() {
    let dir = tempfile::tempdir().unwrap();
    let server = device(&dir, 6, (SERVER, Server), &[(MAC, Screen)]);
    // Two keys at once: the first gets in, and with it there's a second
    // screen, so the next one needs its OK.
    let got = arrive(
        &server,
        &[
            record(Introduce, OTHER, Screen, MAC, 8),
            record(Introduce, NEW, Screen, MAC, 7),
        ],
    );
    assert_eq!(got, vec![id(NEW)]);
    assert!(!accepts(&server, OTHER));
    arrive(&server, &[record(Approve, OTHER, Screen, NEW, 9)]);
    assert!(accepts(&server, OTHER));
}

/// Two screens each add a device at the same moment: each needs the
/// other's OK, and both orders end the same.
#[test]
fn two_devices_added_at_the_same_moment() {
    let records = [
        record(Introduce, NEW, Screen, MAC, 5),
        record(Introduce, OTHER, Screen, PHONE, 5),
        record(Approve, NEW, Screen, PHONE, 6),
        record(Approve, OTHER, Screen, MAC, 6),
    ];
    for order in [[0, 1, 2, 3], [3, 2, 1, 0], [2, 0, 3, 1]] {
        let dir = tempfile::tempdir().unwrap();
        let server = device(&dir, 7, (SERVER, Server), &[(MAC, Screen), (PHONE, Screen)]);
        for at in order {
            arrive(&server, &[records[at].clone()]);
        }
        assert!(
            accepts(&server, NEW) && accepts(&server, OTHER),
            "{order:?}"
        );
    }
}

#[test]
fn a_server_lets_in_only_the_first_screen() {
    // The very first one.
    let dir = tempfile::tempdir().unwrap();
    let server = device(&dir, 8, (SERVER, Server), &[]);
    arrive(&server, &[record(Introduce, OTHER, Server, SERVER, 5)]);
    assert!(!accepts(&server, OTHER), "another server");
    arrive(&server, &[record(Introduce, NEW, Screen, SERVER, 5)]);
    assert!(accepts(&server, NEW));
    // With one there, no more.
    let dir = tempfile::tempdir().unwrap();
    let server = device(&dir, 9, (SERVER, Server), &[(MAC, Screen)]);
    arrive(&server, &[record(Introduce, NEW, Screen, SERVER, 5)]);
    assert!(!accepts(&server, NEW));
    // Once it's removed, the server can let in a first one again. A
    // removed device's introduction doesn't do.
    arrive(&server, &[record(Introduce, OTHER, Screen, MAC, 5)]);
    let only_removed = accepts(&server, OTHER);
    assert!(
        only_removed,
        "the only screen was enough while it was there"
    );
    remove(&server, OTHER);
    remove(&server, MAC);
    let third = id(11);
    arrive(
        &server,
        &[sign(Signed::new(
            Introduce,
            &third,
            Screen,
            "",
            &id(MAC),
            9,
        ))],
    );
    assert!(!server.store.read(paired).unwrap().contains(&third));
    arrive(&server, &[]);
    assert!(accepts(&server, NEW), "recovery, as documented");
}

#[test]
fn devices_trusted_before_stay_and_say_once_what_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let mac = open_migrated(dir.path(), 10);
    // The devices it pinned before approvals; the synced list counts for
    // nothing (`the_upgrade_takes_only_this_devices_own_pins`).
    let signs = mac
        .store
        .write_blocking(|ctx| {
            ctx.start_accepting(&id(MAC), Screen, &[id(PHONE), id(SERVER), "garbage".into()])
        })
        .unwrap();
    assert!(signs, "it tells the others its role");
    assert!(accepts(&mac, PHONE) && accepts(&mac, SERVER) && accepts(&mac, MAC));
    // Both could have a screen, so the Mac alone isn't enough, and their
    // own OK doesn't count yet.
    arrive(
        &mac,
        &[
            record(Introduce, NEW, Screen, MAC, 5),
            record(Approve, NEW, Screen, PHONE, 5),
        ],
    );
    assert!(!accepts(&mac, NEW));
    // Attack: somebody else says the server has a screen.
    arrive(
        &mac,
        &[sign(Signed::new(
            Role,
            &id(SERVER),
            Screen,
            "",
            &id(PHONE),
            5,
        ))],
    );
    let role = |n: u8| {
        mac.store
            .read(|c| accepted(c, &id(n)))
            .unwrap()
            .unwrap()
            .role
    };
    assert_eq!(role(SERVER), None);
    arrive(&mac, &[record(Role, SERVER, Server, SERVER, 6)]);
    assert_eq!(role(SERVER), Some(Server));
    // It can't turn into a screen later.
    arrive(&mac, &[record(Role, SERVER, Screen, SERVER, 7)]);
    assert_eq!(role(SERVER), Some(Server));
    // The phone says it has one, and its OK counts from then on.
    arrive(&mac, &[record(Role, PHONE, Screen, PHONE, 8)]);
    assert!(accepts(&mac, NEW));
    // Never for a key accepted by the new rules.
    arrive(&mac, &[record(Role, NEW, Server, NEW, 9)]);
    assert_eq!(role(NEW), Some(Screen));
    // The upgrade happens once: what is trusted elsewhere later, isn't.
    mac.store
        .write_blocking(|ctx| ctx.start_accepting(&id(MAC), Screen, &[id(OTHER)]))
        .unwrap();
    assert!(!accepts(&mac, OTHER));
}

#[test]
fn only_a_device_without_a_group_takes_one_over() {
    let dir = tempfile::tempdir().unwrap();
    let new = device(&dir, 11, (NEW, Screen), &[]);
    let set: Vec<Accepted> = [(MAC, Screen), (SERVER, Server), (OTHER, Screen)]
        .map(|(n, role)| Accepted {
            mesh_id: id(n),
            role: Some(role),
            name: "A\u{202e}b".into(),
            upgraded: false,
        })
        .to_vec();
    remove(&new, OTHER);
    let given = set.clone();
    new.store
        .write_blocking(move |ctx| ctx.join_group(&id(NEW), &given))
        .unwrap();
    assert!(accepts(&new, MAC) && accepts(&new, SERVER));
    assert!(!accepts(&new, OTHER), "removed here");
    let mac = new.store.read(|c| accepted(c, &id(MAC))).unwrap().unwrap();
    assert_eq!(mac.name, "Ab");
    assert!(new.store.read(|c| is_grouped(c, &id(NEW))).unwrap());
    // Attack: another device offers its own set.
    let more = vec![Accepted {
        mesh_id: id(12),
        role: Some(Screen),
        name: String::new(),
        upgraded: false,
    }];
    assert!(
        new.store
            .write_blocking(move |ctx| ctx.join_group(&id(NEW), &more))
            .is_err()
    );
    assert!(!accepts(&new, 12));
}

/// A checked record stays known when another device overwrites it in the
/// log, and one that arrives garbled changes nothing.
#[test]
fn an_overwritten_record_still_counts_here() {
    let dir = tempfile::tempdir().unwrap();
    let mac = device(
        &dir,
        12,
        (MAC, Screen),
        &[(PHONE, Screen), (SERVER, Server)],
    );
    arrive(&mac, &[record(Introduce, NEW, Screen, SERVER, 5)]);
    mac.store
        .write_blocking(|ctx| {
            ctx.conn().execute(
                "UPDATE registers SET value = ?1 WHERE field = 'signed'",
                params!["{\"kind\":\"introduce\"}"],
            )?;
            Ok(())
        })
        .unwrap();
    arrive(&mac, &[record(Approve, NEW, Screen, PHONE, 6)]);
    assert!(accepts(&mac, NEW));
    assert_eq!(
        mac.store.read(|c| proofs_about(c, &id(NEW))).unwrap().len(),
        2
    );
}

#[test]
fn names_are_plain_text_and_codes_are_short() {
    assert_eq!(clean_name("  Mac\n\u{202e}evil\u{200b} "), "Macevil");
    assert_eq!(clean_name(&"x".repeat(500)).len(), 64);
    let code = short_code(&id(1));
    assert_eq!(code.len(), 9);
    assert_eq!(code, short_code(&id(1)));
    assert_ne!(code, short_code(&id(2)));
    // Printed on both devices: a change would make them differ.
    assert!(code.chars().enumerate().all(|(at, c)| if at == 4 {
        c == '-'
    } else {
        c.is_ascii_alphanumeric()
    }));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Whatever records arrive in whatever order: a device that accepts
    /// another screen never takes a key without the signature of a screen
    /// other than its introducer.
    #[test]
    fn another_screen_always_signed(
        steps in proptest::collection::vec(
            (0..4u8, 20..24u8, any::<bool>(), 1..5u8, 0..10u64), 1..24),
    ) {
        let dir = tempfile::tempdir().unwrap();
        // 1 and 2 have a screen, 3 and 4 are servers.
        let mac = device(&dir, 13, (MAC, Screen), &[(PHONE, Screen), (3, Server), (4, Server)]);
        let mut seen: Vec<Signed> = Vec::new();
        for (what, key, screen, signer, at) in steps {
            if what == 3 {
                // Only servers go, so two screens are always left.
                remove(&mac, 3 + signer % 2);
                arrive(&mac, &[]);
                continue;
            }
            let kind = if what == 0 { Approve } else { Introduce };
            let r = record(kind, key, if screen { Screen } else { Server }, signer, at);
            seen.push(r.clone());
            arrive(&mac, &[r]);
        }
        for device in mac.store.read(group).unwrap() {
            if [1, 2, 3, 4].map(id).contains(&device.mesh_id) {
                continue;
            }
            let about = |kind| seen.iter()
                .filter(move |r| r.kind == kind)
                .filter(|r| r.key == device.mesh_id && Some(r.role) == device.role);
            let signed = about(Approve).any(|yes| {
                (yes.signer == id(MAC) || yes.signer == id(PHONE))
                    && about(Introduce).any(|by| by.signer != yes.signer)
            });
            prop_assert!(signed, "{device:?} {seen:?}");
        }
    }
}

/// A new key never introduced anyone: who the old one still had to tell
/// keeps no Mac listening (D9, "Listening").
#[test]
fn a_new_key_has_nobody_to_tell() {
    let dir = tempfile::tempdir().unwrap();
    let mac = device(&dir, 11, (MAC, Screen), &[]);
    let list = |peer: &common::Peer| peer.store.read(to_tell).unwrap();
    mac.store
        .write_blocking(|ctx| ctx.set_to_tell(&id(PHONE), true))
        .unwrap();
    assert_eq!(list(&mac), [id(PHONE)]);
    mac.store
        .write_blocking(|ctx| ctx.start_accepting(&id(OTHER), Screen, &[]))
        .unwrap();
    assert!(list(&mac).is_empty());
}

/// The upgrade keeps the devices this one trusted itself (its pins), not
/// any key the unsigned list names: a key planted there before stays out.
#[test]
fn the_upgrade_takes_only_this_devices_own_pins() {
    let dir = tempfile::tempdir().unwrap();
    let mac = open_migrated(dir.path(), 21);
    mac.store
        .write_blocking(|ctx| {
            // What a version before approvals wrote for a paired device.
            ctx.record_addrs(&id(NEW), &["192.0.2.7:1".parse().unwrap()])?;
            let entity = all_ops(ctx.conn())?
                .into_iter()
                .find(|op| op.field == "meshId")
                .unwrap()
                .entity;
            for (field, value) in [
                ("meshId", serde_json::json!(id(NEW))),
                ("pairedMs", 1.into()),
                ("known", true.into()),
            ] {
                ctx.local_op(EntityKind::ToolMark, entity, field, value)?;
            }
            ctx.start_accepting(&id(MAC), Screen, &[id(SERVER)])
        })
        .unwrap();
    assert!(accepts(&mac, SERVER));
    assert!(!accepts(&mac, NEW), "a key planted in the list came in");
}

/// Nor does any device keep the permission to get a project's code.
#[test]
fn a_new_key_lets_nobody_have_code() {
    use aitvaras_model::ProjectId;
    use aitvaras_store::project_code;
    let dir = tempfile::tempdir().unwrap();
    let mac = device(&dir, 23, (MAC, Screen), &[(PHONE, Screen)]);
    let project = ProjectId(uuid::Uuid::from_u128(9));
    mac.store
        .write_blocking(move |ctx| project_code::share(ctx, project, &id(PHONE), true).map(drop))
        .unwrap();
    let shared = |conn: &_| project_code::is_shared(conn, project, &id(PHONE));
    assert!(mac.store.read(shared).unwrap());
    mac.store
        .write_blocking(|ctx| ctx.start_accepting(&id(OTHER), Screen, &[]).map(drop))
        .unwrap();
    assert!(!mac.store.read(shared).unwrap());
}

/// A request to use this device gives no code, and a no to it takes away
/// none that the user gave. The end of the permission does.
#[test]
fn only_the_end_of_a_permission_ends_what_the_user_shared() {
    use aitvaras_model::ProjectId;
    use aitvaras_store::project_code;
    let dir = tempfile::tempdir().unwrap();
    let mac = device(&dir, 24, (MAC, Screen), &[(PHONE, Screen)]);
    let project = ProjectId(uuid::Uuid::from_u128(9));
    let shared = || {
        let read = |conn: &_| project_code::is_shared(conn, project, &id(PHONE));
        mac.store.read(read).unwrap()
    };
    let access = |allow| {
        let say = move |ctx: &mut aitvaras_store::WriteCtx<'_>| {
            ctx.set_access(&id(MAC), None, &id(PHONE), allow, None)
        };
        mac.store.write_blocking(say).unwrap();
    };
    access(false);
    mac.store
        .write_blocking(|ctx| ctx.ask_access(&id(MAC), &id(PHONE)))
        .unwrap();
    assert!(!shared(), "a request gives nothing");
    mac.store
        .write_blocking(move |ctx| project_code::share(ctx, project, &id(PHONE), true))
        .unwrap();
    access(false);
    assert!(shared(), "a no to a request takes nothing away");
    access(true);
    access(false);
    assert!(!shared());
}

/// What a device said for a key ends when it forgets that key: alone, it
/// doesn't let it in by itself, and one that joins later doesn't either.
#[test]
fn a_forgotten_key_stays_out() {
    let new_dir = || tempfile::tempdir().unwrap();
    let forget = |peer: &Peer| {
        peer.store
            .write_blocking(|ctx| ctx.set_forgotten(&id(NEW), true))
            .unwrap();
    };
    let introduced = |dir: &tempfile::TempDir, seed| {
        let server = device(dir, seed, (SERVER, Server), &[(MAC, Screen)]);
        let mine = record(Introduce, NEW, Screen, SERVER, 5);
        server
            .store
            .write_blocking(move |ctx| ctx.record_signed(&mine))
            .unwrap();
        assert!(arrive(&server, &[]).is_empty());
        server
    };
    // Forgotten after or before the last screen went.
    for (seed, first) in [(31, true), (32, false)] {
        let (dir, other) = (new_dir(), new_dir());
        let server = introduced(&dir, seed);
        if first {
            forget(&server);
            remove(&server, MAC);
        } else {
            remove(&server, MAC);
            forget(&server);
        }
        assert!(arrive(&server, &[]).is_empty());
        assert!(!accepts(&server, NEW));

        // Another server of the same group reads the same log.
        let later = device(&other, seed + 10, (OTHER, Server), &[(SERVER, Server)]);
        let ops = server.store.read(all_ops).unwrap();
        later
            .store
            .write_blocking(move |ctx| ctx.merge_remote(&ops).map(drop))
            .unwrap();
        assert!(arrive(&later, &[]).is_empty());
        assert!(!accepts(&later, NEW));

        // Nor does the old record count here when it is written again.
        let old = record(Introduce, NEW, Screen, SERVER, 5);
        assert!(arrive(&server, &[old]).is_empty());

        // Paired here again, it counts again.
        let again = record(Introduce, NEW, Screen, SERVER, 9);
        server
            .store
            .write_blocking(move |ctx| {
                ctx.set_forgotten(&id(NEW), false)?;
                ctx.record_signed(&again)
            })
            .unwrap();
        assert_eq!(arrive(&server, &[]), vec![id(NEW)]);
    }

    // One that is in already stays in: only its removal counts then.
    let dir = new_dir();
    let server = introduced(&dir, 33);
    arrive(&server, &[record(Approve, NEW, Screen, MAC, 6)]);
    forget(&server);
    assert!(accepts(&server, NEW));
    assert_eq!(
        server
            .store
            .read(|c| proofs_about(c, &id(NEW)))
            .unwrap()
            .len(),
        2
    );
}

/// What was taken back ends on a device that already kept it, too: it offers
/// the key no more, and it isn't a second device's word there.
#[test]
fn a_kept_introduction_ends_when_it_is_taken_back() {
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let server = device(&one, 51, (SERVER, Server), &[(MAC, Screen)]);
    let mac = device(
        &two,
        52,
        (MAC, Screen),
        &[(SERVER, Server), (OTHER, Screen)],
    );
    let sync = || {
        let ops = server.store.read(all_ops).unwrap();
        mac.store
            .write_blocking(move |ctx| ctx.merge_remote(&ops).map(drop))
            .unwrap();
        assert!(arrive(&mac, &[]).is_empty());
    };
    let mine = record(Introduce, NEW, Screen, SERVER, 5);
    server
        .store
        .write_blocking(move |ctx| ctx.record_signed(&mine))
        .unwrap();
    sync();
    assert_eq!(mac.store.read(waiting).unwrap().len(), 1);
    server
        .store
        .write_blocking(|ctx| ctx.set_forgotten(&id(NEW), true))
        .unwrap();
    sync();
    assert!(mac.store.read(waiting).unwrap().is_empty());
    assert!(arrive(&mac, &[record(Approve, NEW, Screen, MAC, 6)]).is_empty());
    assert!(!accepts(&mac, NEW));
}

/// Gives `to` every op `from` has.
fn sync(from: &Peer, to: &Peer) {
    let ops = from.store.read(all_ops).unwrap();
    to.store
        .write_blocking(move |ctx| ctx.merge_remote(&ops).map(drop))
        .unwrap();
}

fn record_signed(peer: &Peer, record: &Signed) {
    let record = record.clone();
    peer.store
        .write_blocking(move |ctx| ctx.record_signed(&record))
        .unwrap();
}

/// Empties a record's place in the log, as any device that syncs can.
fn overwrite(peer: &Peer, record: &Signed) {
    let record = serde_json::to_value(record).unwrap();
    peer.store
        .write_blocking(move |ctx| {
            let entity = all_ops(ctx.conn())?
                .iter()
                .find(|op| op.value == record)
                .unwrap()
                .entity;
            ctx.local_op(
                EntityKind::ToolMark,
                entity,
                "signed",
                serde_json::Value::Null,
            )
        })
        .unwrap();
}

/// Another device that hasn't heard that the server took it back writes the
/// introduction again: the server takes it back once more, and only once.
#[test]
fn a_record_written_again_is_taken_back_again() {
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let server = device(&one, 61, (SERVER, Server), &[(MAC, Screen)]);
    let phone = device(&two, 62, (PHONE, Screen), &[(SERVER, Server)]);
    let old = record(Introduce, NEW, Screen, SERVER, 5);
    record_signed(&server, &old);
    server
        .store
        .write_blocking(|ctx| ctx.set_forgotten(&id(NEW), true))
        .unwrap();
    // Only so that what the phone writes is the newer entry.
    sync(&server, &phone);
    record_signed(&phone, &old);
    sync(&phone, &server);
    assert!(!server.store.read(|c| taken_back(c, &old)).unwrap());
    assert!(arrive(&server, &[]).is_empty());
    assert!(server.store.read(|c| taken_back(c, &old)).unwrap());
    let ops = server.store.read(all_ops).unwrap().len();
    arrive(&server, &[]);
    assert_eq!(server.store.read(all_ops).unwrap().len(), ops);

    sync(&server, &phone);
    arrive(&phone, &[]);
    assert!(phone.store.read(waiting).unwrap().is_empty());
}

/// A hacked device empties a record's place and writes the record elsewhere:
/// it stays ended, and the rounds after it change nothing.
#[test]
fn a_copy_elsewhere_in_the_log_starts_no_endless_rounds() {
    let dir = tempfile::tempdir().unwrap();
    let mac = device(&dir, 63, (MAC, Screen), &[(SERVER, Server)]);
    let said = record(Introduce, NEW, Screen, SERVER, 5);
    record_signed(&mac, &said);
    overwrite(&mac, &said);
    arrive(&mac, std::slice::from_ref(&said));
    let mut changes = mac.store.subscribe();
    arrive(&mac, &[]);
    assert!(changes.try_recv().is_err(), "a round changed something");
    assert!(mac.store.read(waiting).unwrap().is_empty());
}

/// What this device signed itself ends only by its own word.
#[test]
fn another_device_cant_take_back_what_this_one_signed() {
    let dir = tempfile::tempdir().unwrap();
    let mac = device(
        &dir,
        64,
        (MAC, Screen),
        &[(SERVER, Server), (PHONE, Screen)],
    );
    let mine = record(Introduce, NEW, Screen, MAC, 5);
    record_signed(&mac, &mine);
    overwrite(&mac, &mine);
    arrive(&mac, &[]);
    let kept = || mac.store.read(|c| proofs_about(c, &id(NEW))).unwrap().len();
    assert_eq!(kept(), 1);

    // Paired here again, it signs a new one, which reaches the others.
    let again = record(Introduce, NEW, Screen, MAC, 9);
    let signed = again.clone();
    mac.store
        .write_blocking(move |ctx| {
            ctx.set_forgotten(&id(NEW), false)?;
            assert!(proofs_about(ctx.conn(), &id(NEW))?.is_empty());
            ctx.record_signed(&signed)
        })
        .unwrap();
    assert_eq!(kept(), 1);
    assert!(!mac.store.read(|c| taken_back(c, &again)).unwrap());
}

/// A new key starts with nothing forgotten: what the old one forgot is
/// offered again.
#[test]
fn a_new_key_forgets_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mac = device(&dir, 22, (MAC, Screen), &[(PHONE, Screen)]);
    mac.store
        .write_blocking(|ctx| ctx.set_forgotten(&id(NEW), true))
        .unwrap();
    assert_eq!(mac.store.read(forgotten).unwrap(), vec![id(NEW)]);
    mac.store
        .write_blocking(|ctx| ctx.start_accepting(&id(OTHER), Screen, &[]).map(drop))
        .unwrap();
    assert!(mac.store.read(forgotten).unwrap().is_empty());
}

/// A device names itself, and only itself: an older name sent again, one
/// another device signed, or one with a changed text counts for nothing,
/// and a name never changes what the device is.
#[test]
fn only_a_devices_own_newest_word_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let mac = device(&dir, 1, (MAC, Screen), &[(PHONE, Screen), (SERVER, Server)]);
    let called = |name: &str, key: u8, role, signer: u8, at_ms| {
        sign(Signed::new(Role, &id(key), role, name, &id(signer), at_ms))
    };
    let shown = |n: u8| {
        let device = mac.store.read(|conn| accepted(conn, &id(n))).unwrap();
        device.map(|d| (d.name, d.role)).unwrap()
    };
    let first = called("My phone", PHONE, Screen, PHONE, 10);
    arrive(&mac, std::slice::from_ref(&first));
    assert_eq!(shown(PHONE), ("My phone".to_owned(), Some(Screen)));
    arrive(&mac, &[called("Travel phone", PHONE, Screen, PHONE, 20)]);
    assert_eq!(shown(PHONE).0, "Travel phone");

    // One by one, and often: they are read in no fixed order.
    for at_ms in 0..20 {
        arrive(&mac, &[called("My phone", PHONE, Screen, PHONE, at_ms)]);
        assert_eq!(shown(PHONE).0, "Travel phone", "after {at_ms}");
    }

    let mut changed = called("Travel phone", PHONE, Screen, PHONE, 30);
    changed.name = "Work Mac".to_owned();
    arrive(
        &mac,
        &[
            first,
            called("Work Mac", PHONE, Screen, SERVER, 40),
            changed,
        ],
    );
    assert_eq!(shown(PHONE).0, "Travel phone");

    // A server that says it has a screen, to be allowed to answer.
    arrive(&mac, &[called("Server", SERVER, Screen, SERVER, 50)]);
    assert_eq!(shown(SERVER).1, Some(Server));
}
