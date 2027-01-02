//! The attacks on a certificate (`docs/features/areas.md`, "Attacks").
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use aitvaras_ssh_keys::agent::{LoginKey, MemoryKey};
use aitvaras_ssh_keys::certificate::{
    Allows, CLOCKS, Draft, LONGEST, ONE_COMMAND, Request, USUAL, check,
};
use aitvaras_ssh_keys::{Approver, KeyError, ServerId, for_server};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use ssh_key::certificate::Certificate;

const NOW: u64 = 1_800_000_000;

/// Stands for a phone's secure hardware.
struct Phone(SigningKey);

impl Phone {
    fn new(seed: u8) -> Self {
        Phone(SigningKey::from_slice(&[seed; 32]).unwrap())
    }

    fn approver(&self) -> Approver {
        Approver::from_point(self.0.verifying_key().to_sec1_point(false).as_bytes()).unwrap()
    }

    fn sign(&self, message: &[u8]) -> Vec<u8> {
        let signature: Signature = self.0.sign(message);
        signature.to_der().as_bytes().to_vec()
    }

    fn approve(&self, request: &Request, now: u64) -> String {
        let draft = Draft::new(request.clone(), self.approver(), now).unwrap();
        let signature = self.sign(&draft.to_sign().unwrap());
        draft.finish(&signature).unwrap()
    }
}

impl ssh_key::SigningKey for Phone {
    fn public_key(&self) -> ssh_key::public::KeyData {
        let key = ssh_key::PublicKey::from_openssh(&self.approver().text()).unwrap();
        key.key_data().clone()
    }
}

impl Signer<ssh_key::Signature> for Phone {
    fn try_sign(&self, message: &[u8]) -> Result<ssh_key::Signature, signature::Error> {
        let signature: Signature = self.0.sign(message);
        ssh_key::Signature::try_from(signature).map_err(|_| signature::Error::new())
    }
}

fn server(user: &str, key: &str) -> ServerId {
    ServerId::new(user, &BTreeSet::from([key.to_owned()]))
}

fn request(allows: Allows) -> Request {
    let login = MemoryKey::new().unwrap().public();
    Request::new(server("alex", "ssh-ed25519 AAAA"), &login, allows).unwrap()
}

fn hours(hours: u64) -> Allows {
    Allows::Time {
        seconds: hours * 3600,
    }
}

#[test]
fn an_approval_is_what_was_asked_for() {
    let phone = Phone::new(7);
    let asked = request(Allows::Time { seconds: USUAL });
    let text = phone.approve(&asked, NOW);
    let checked = check(&text, &asked, &[phone.approver()], NOW + 20).unwrap();
    assert_eq!(checked.ends, NOW + USUAL);
    assert_eq!(checked.approver, phone.approver());
    let certificate = checked.certificate;
    assert_eq!(certificate.valid_after(), NOW - CLOCKS);
    assert_eq!(certificate.valid_principals(), [asked.server.as_str()]);
    assert!(certificate.critical_options().is_empty() && certificate.extensions().is_empty());
}

#[test]
fn one_command_is_signed_word_for_word_and_ends_soon() {
    let phone = Phone::new(7);
    let command = "printf '%s\\n' \"it's\"\n# ü";
    let asked = request(Allows::Command {
        command: command.into(),
    });
    let checked = check(
        &phone.approve(&asked, NOW),
        &asked,
        &[phone.approver()],
        NOW,
    );
    let checked = checked.unwrap();
    assert_eq!(checked.ends, NOW + ONE_COMMAND);
    let options = checked.certificate.critical_options();
    assert_eq!(options.len(), 1);
    assert_eq!(options.get("force-command"), Some(&for_server(command)));
}

/// Attack 5: longer than allowed, or nothing at all.
#[test]
fn nothing_is_asked_for_or_signed_beyond_the_limits() {
    let phone = Phone::new(7);
    let login = MemoryKey::new().unwrap().public();
    let home = server("alex", "ssh-ed25519 AAAA");
    for seconds in [0, 59, LONGEST + 1, u64::MAX] {
        let allows = Allows::Time { seconds };
        assert!(Request::new(home.clone(), &login, allows.clone()).is_err());
        // Also when the asking device doesn't check.
        let forged = Request {
            allows,
            ..request(hours(1))
        };
        assert!(Draft::new(forged, phone.approver(), NOW).is_err());
    }
    for command in ["", "  \n", "a\0b", &"x".repeat(16 * 1024 + 1)] {
        let allows = Allows::Command {
            command: command.into(),
        };
        assert!(Request::new(home.clone(), &login, allows).is_err());
    }
}

/// Attacks 5, 6 and 7: an approval counts for its own request only.
#[test]
fn an_approval_for_anything_else_is_refused() {
    let phone = Phone::new(7);
    let asked = request(hours(8));
    let other = request(hours(8));
    let changed = [
        Request {
            number: asked.number ^ 1,
            ..asked.clone()
        },
        Request {
            server: server("root", "ssh-ed25519 AAAA"),
            ..asked.clone()
        },
        Request {
            server: server("alex", "ssh-ed25519 AAAB"),
            ..asked.clone()
        },
        Request {
            login: other.login.clone(),
            ..asked.clone()
        },
        Request {
            allows: hours(9),
            ..asked.clone()
        },
        Request {
            allows: Allows::Command {
                command: "true".into(),
            },
            ..asked.clone()
        },
    ];
    for wrong in changed {
        let text = phone.approve(&wrong, NOW);
        let refused = check(&text, &asked, &[phone.approver()], NOW).unwrap_err();
        assert_eq!(refused, KeyError::Mismatch, "{wrong:?}");
    }
}

/// Attack 5: what an honest device never adds.
#[test]
fn further_rights_and_other_fields_are_refused() {
    use ssh_key::certificate::{Builder, CertType};
    let asked = request(hours(8));
    let phone = Phone::new(7);
    let approver = phone.approver();
    let login = ssh_key::PublicKey::from_openssh(&asked.login).unwrap();
    let build = |change: &dyn Fn(&mut Builder), nonce: usize, kind: CertType| {
        let (from, until) = (NOW - CLOCKS, NOW + 8 * 3600);
        let mut builder =
            Builder::new(vec![1; nonce], login.key_data().clone(), from, until).unwrap();
        (builder.serial(asked.number).unwrap())
            .key_id(format!("aitvaras-{:016x}", asked.number))
            .unwrap()
            .cert_type(kind)
            .unwrap()
            .valid_principal(asked.server.as_str())
            .unwrap();
        change(&mut builder);
        let text = builder.sign(&phone).unwrap().to_openssh().unwrap();
        check(&text, &asked, std::slice::from_ref(&approver), NOW).map(|_| ())
    };
    assert_eq!(build(&|_| {}, 32, CertType::User), Ok(()));
    assert!(build(&|_| {}, 16, CertType::User).is_err());
    assert!(build(&|_| {}, 32, CertType::Host).is_err());
    let extras: [&dyn Fn(&mut Builder); 4] = [
        &|b| drop(b.extension("permit-pty", "").map(|_| ())),
        &|b| drop(b.extension("permit-port-forwarding", "").map(|_| ())),
        &|b| drop(b.critical_option("source-address", "192.0.2.7").map(|_| ())),
        &|b| drop(b.valid_principal("root").map(|_| ())),
    ];
    for extra in extras {
        assert!(build(extra, 32, CertType::User).is_err());
    }
}

/// Attacks 8 and 10: another key, or one that doesn't count any more.
#[test]
fn only_an_approval_device_can_sign() {
    let (phone, stranger) = (Phone::new(7), Phone::new(8));
    let asked = request(hours(8));
    let text = stranger.approve(&asked, NOW);
    assert_eq!(
        check(&text, &asked, &[phone.approver()], NOW).unwrap_err(),
        KeyError::Signer
    );
    let text = phone.approve(&asked, NOW);
    assert_eq!(
        check(&text, &asked, &[], NOW).unwrap_err(),
        KeyError::Signer
    );
    // Another key's signature under this key's name.
    let draft = Draft::new(asked, phone.approver(), NOW).unwrap();
    let signature = stranger.sign(&draft.to_sign().unwrap());
    assert!(draft.finish(&signature).is_err());
}

#[test]
fn a_changed_byte_anywhere_is_refused() {
    let phone = Phone::new(7);
    let asked = request(hours(8));
    let text = phone.approve(&asked, NOW);
    let bytes = Certificate::from_openssh(&text)
        .unwrap()
        .to_bytes()
        .unwrap();
    for at in 0..bytes.len() {
        let mut changed = bytes.clone();
        changed[at] ^= 1;
        let Ok(certificate) = Certificate::from_bytes(&changed) else {
            continue;
        };
        let text = certificate.to_openssh().unwrap();
        assert!(
            check(&text, &asked, &[phone.approver()], NOW).is_err(),
            "{at}"
        );
    }
    for garbage in ["", "x", "ssh-ed25519 AAAA", &text[..text.len() / 2]] {
        assert!(check(garbage, &asked, &[phone.approver()], NOW).is_err());
    }
}

/// Attacks 5 and 7: signed for later, or an old answer sent again.
#[test]
fn an_approval_from_another_time_is_refused() {
    let phone = Phone::new(7);
    let asked = request(hours(8));
    for (signed, fine) in [
        (NOW - CLOCKS, true),
        (NOW + CLOCKS, true),
        (NOW - CLOCKS - 1, false),
        (NOW + CLOCKS + 1, false),
        (NOW + 86_400, false),
    ] {
        let text = phone.approve(&asked, signed);
        let checked = check(&text, &asked, &[phone.approver()], NOW);
        assert_eq!(checked.is_ok(), fine, "{signed}");
    }
}

/// Attacks 2 and 9: a server's identity holds its user and keys.
#[test]
fn a_server_is_its_user_and_its_keys() {
    let keys = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect();
    let home = ServerId::new("alex", &keys(&["a 1", "b 2"]));
    assert_eq!(home, ServerId::new("alex", &keys(&["b 2", "a 1"])));
    for other in [
        ServerId::new("root", &keys(&["a 1", "b 2"])),
        ServerId::new("alex", &keys(&["a 1"])),
        ServerId::new("alex", &keys(&["a 1b 2"])),
        ServerId::new("alexa 1", &keys(&["b 2"])),
    ] {
        assert_ne!(home, other);
    }
    let text = String::from(home.clone());
    assert_eq!(ServerId::try_from(text.clone()), Ok(home));
    for bad in ["", "root", "aitvaras-", "aitvaras-xyz", &format!("{text}0")] {
        assert!(ServerId::try_from(bad.to_owned()).is_err(), "{bad}");
    }
}

/// The line for the server can't be changed by a device's name.
#[test]
fn a_device_name_adds_nothing_to_the_line() {
    let approver = Phone::new(7).approver();
    let home = server("alex", "ssh-ed25519 AAAA");
    let line = approver.line(&home, "Pixel\" \nssh-ed25519 AAAA x");
    assert_eq!(line.lines().count(), 1);
    assert_eq!(line.split(' ').count(), 4);
    assert!(line.starts_with(&format!(
        "restrict,cert-authority,principals=\"{}\" ecdsa-sha2-nistp256 ",
        home.as_str()
    )));
    assert!(line.ends_with(" aitvaras-Pixel---ssh-ed25519-AAAA-x"));
}
