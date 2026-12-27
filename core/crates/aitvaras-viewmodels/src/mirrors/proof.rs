//! Signatures on mirrors (devices-and-sync.md, "Mirrors").
//!
//! The owner signs its chats' heads and rows and its tombstones, and a
//! device that moves a chat away signs a handover to the target. Any
//! device relays them as they came, so a receiver trusts what the owner
//! wrote, not the device it got it from: a relay can withhold or delay a
//! copy, never change or invent one.
//!
//! **Lines.** A chat's handovers form its line of owners: the creator at
//! hops 0, then each Move's target. A head proves its line, and a copy
//! replaces the one held only if it continues the held copy's line. A
//! tombstone buries only copies on its own line. A paired device can
//! announce a chat under its own name, as it always could, but never one
//! that continues another device's line.

use aitvaras_mesh::{DeviceId, Mesh};
use aitvaras_model::ChatId;
use aitvaras_store::mirrors::{Head, Proof, Tombstone};
use aitvaras_store::restricted::Mark;
use base64::Engine as _;

use crate::chats::ChatMode;
use crate::remote::wire::WireHandover;

/// At most this many Moves are kept and checked per chat.
pub(crate) const MAX_HOPS: u32 = 32;

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub(crate) fn unb64(text: &str) -> Option<Vec<u8>> {
    // A certificate or signature is never larger than this.
    if text.len() > 4096 {
        return None;
    }
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

pub(crate) fn encode(bytes: &[u8]) -> String {
    b64(bytes)
}

/// The signed form of a message: a fixed context string, so a signature
/// is good for one kind of message only, then the fields as JSON.
fn message(kind: &str, fields: serde_json::Value) -> Vec<u8> {
    let mut out = format!("aitvaras/mirror/{kind}/1\0").into_bytes();
    out.extend(serde_json::to_vec(&fields).unwrap_or_default());
    out
}

fn head_message(head: &Head) -> Vec<u8> {
    let mode = serde_json::to_value(ChatMode::from(head.mode)).unwrap_or_default();
    message(
        "head",
        serde_json::json!([
            head.chat.to_string(),
            head.owner,
            head.owner_name,
            head.hops,
            head.project.to_string(),
            head.agent,
            head.title,
            head.status.as_str(),
            mode,
            head.created_ms,
            head.updated_ms,
            head.rev,
            head.rows,
            head.branch,
            head.continued_from
                .as_ref()
                .map(|(chat, owner)| (chat.to_string(), owner)),
        ]),
    )
}

/// What the owner signs for one row: the chat, its owner and hops, so a
/// row never counts for another chat or owner.
pub(crate) fn row_message(
    chat: ChatId,
    owner: &str,
    hops: u32,
    seq: u64,
    owner_rev: u64,
    json: &str,
) -> Vec<u8> {
    message(
        "row",
        serde_json::json!([chat.to_string(), owner, hops, seq, owner_rev, json]),
    )
}

fn tombstone_message(chat: ChatId, owner: &str, hops: u32, deleted_ms: u64) -> Vec<u8> {
    message(
        "deleted",
        serde_json::json!([chat.to_string(), owner, hops, deleted_ms]),
    )
}

fn handover_message(chat: ChatId, from: &str, to: &str, hops: u32) -> Vec<u8> {
    message(
        "handover",
        serde_json::json!([chat.to_string(), from, to, hops]),
    )
}

fn verify(owner: &str, cert: &[u8], message: &[u8], sig: &[u8]) -> bool {
    DeviceId::from_hex(owner).is_some_and(|id| aitvaras_mesh::verify(cert, &id, message, sig))
}

// Bind archive status to this exact signed head. An older peer can
// verify and relay the original signature. If it drops both extra fields,
// the copy has unknown archive state and cannot enter default searches.
fn archive_message(head: &Head, archived: bool) -> Vec<u8> {
    message(
        "archive",
        serde_json::json!([b64(&head.proof.sig), archived]),
    )
}

// Bound to the head as the archive status is. Without it a copy counts as
// restricted, so a relay that drops it can't free the chat's text.
fn mark_message(head: &Head, mark: Mark) -> Vec<u8> {
    message(
        "mark",
        serde_json::json!([b64(&head.proof.sig), mark.restricted, mark.web]),
    )
}

// Bound to the head too. Without it a copy just stands on its own.
fn parent_message(head: &Head, parent: Option<ChatId>) -> Vec<u8> {
    message(
        "parent",
        serde_json::json!([b64(&head.proof.sig), parent.map(|chat| chat.to_string())]),
    )
}

/// Signs a head of this device's own chat; its handovers are already in
/// the proof. `None` when this mesh can't sign.
pub(crate) fn sign_head(mesh: &dyn Mesh, head: &mut Head) -> Option<()> {
    let signed = mesh.sign(&head_message(head))?;
    head.proof.cert = signed.certificate;
    head.proof.sig = signed.signature;
    head.archive_sig = Some(mesh.sign(&archive_message(head, head.archived?))?.signature);
    head.mark_sig = Some(mesh.sign(&mark_message(head, head.mark?))?.signature);
    head.parent_sig = Some(mesh.sign(&parent_message(head, head.parent?))?.signature);
    Some(())
}

/// Signs one row of this device's own chat.
pub(crate) fn sign_row(
    mesh: &dyn Mesh,
    head: &Head,
    seq: u64,
    owner_rev: u64,
    json: &str,
) -> Vec<u8> {
    mesh.sign(&row_message(
        head.chat,
        &head.owner,
        head.hops,
        seq,
        owner_rev,
        json,
    ))
    .map(|s| s.signature)
    .unwrap_or_default()
}

/// Signs a tombstone of this device's own chat.
pub(crate) fn sign_tombstone(mesh: &dyn Mesh, tomb: &mut Tombstone, me: &str) -> Option<()> {
    let signed = mesh.sign(&tombstone_message(
        tomb.chat,
        me,
        tomb.hops,
        tomb.deleted_ms,
    ))?;
    tomb.owner = Some(me.to_owned());
    tomb.proof.cert = signed.certificate;
    tomb.proof.sig = signed.signature;
    Some(())
}

/// The handovers of a chat this device moves to `to`: the ones it holds
/// plus its own, signed. `None` when this mesh can't sign or the chat
/// moved too often.
pub(crate) fn hand_over(
    mesh: &dyn Mesh,
    chat: ChatId,
    held: &str,
    to: &str,
    hops: u32,
) -> Option<Vec<WireHandover>> {
    let mut handovers: Vec<WireHandover> = serde_json::from_str(held).ok()?;
    let next = hops.checked_add(1).filter(|h| *h <= MAX_HOPS)?;
    let from = mesh.local_id().to_hex();
    let signed = mesh.sign(&handover_message(chat, &from, to, next))?;
    handovers.push(WireHandover {
        from,
        to: to.to_owned(),
        hops: next,
        cert: b64(&signed.certificate),
        sig: b64(&signed.signature),
    });
    Some(handovers)
}

/// The owners of `chat` from its creator (index 0) to `owner` at `hops`,
/// if `handovers` (JSON) prove that line: one handover per Move, each
/// signed by the device that gave the chat away.
pub(crate) fn line(chat: ChatId, owner: &str, hops: u32, handovers: &str) -> Option<Vec<String>> {
    if hops > MAX_HOPS {
        return None;
    }
    let handovers: Vec<WireHandover> = serde_json::from_str(handovers).ok()?;
    if handovers.len() != hops as usize {
        return None;
    }
    let mut owners = Vec::with_capacity(handovers.len() + 1);
    for (i, step) in handovers.iter().enumerate() {
        if step.hops as usize != i + 1 || step.from == step.to {
            return None;
        }
        if owners
            .last()
            .is_some_and(|last: &String| *last != step.from)
        {
            return None;
        }
        let (cert, sig) = (unb64(&step.cert)?, unb64(&step.sig)?);
        if !verify(
            &step.from,
            &cert,
            &handover_message(chat, &step.from, &step.to, step.hops),
            &sig,
        ) {
            return None;
        }
        if owners.is_empty() {
            owners.push(step.from.clone());
        }
        owners.push(step.to.clone());
    }
    if owners.is_empty() {
        owners.push(owner.to_owned());
    }
    (owners.last().map(String::as_str) == Some(owner)).then_some(owners)
}

/// The line of a head whose signature checks, else `None`.
pub(crate) fn checked_head(head: &Head) -> Option<Vec<String>> {
    if !verify(
        &head.owner,
        &head.proof.cert,
        &head_message(head),
        &head.proof.sig,
    ) {
        return None;
    }
    match (head.archived, &head.archive_sig) {
        (None, None) => {}
        (Some(state), Some(sig))
            if verify(
                &head.owner,
                &head.proof.cert,
                &archive_message(head, state),
                sig,
            ) => {}
        _ => return None,
    }
    match (head.mark, &head.mark_sig) {
        (None, None) => {}
        (Some(mark), Some(sig))
            if verify(
                &head.owner,
                &head.proof.cert,
                &mark_message(head, mark),
                sig,
            ) => {}
        _ => return None,
    }
    match (head.parent, &head.parent_sig) {
        (None, None) => {}
        (Some(parent), Some(sig))
            if verify(
                &head.owner,
                &head.proof.cert,
                &parent_message(head, parent),
                sig,
            ) => {}
        _ => return None,
    }
    line(head.chat, &head.owner, head.hops, &head.proof.handovers)
}

/// Whether a row is the owner's, checked with the head's certificate.
pub(crate) fn row_checks(head: &Head, seq: u64, owner_rev: u64, json: &str, sig: &[u8]) -> bool {
    verify(
        &head.owner,
        &head.proof.cert,
        &row_message(head.chat, &head.owner, head.hops, seq, owner_rev, json),
        sig,
    )
}

/// The line of a tombstone whose signature checks, else `None`.
pub(crate) fn checked_tombstone(tomb: &Tombstone) -> Option<Vec<String>> {
    let owner = tomb.owner.as_deref()?;
    if !verify(
        owner,
        &tomb.proof.cert,
        &tombstone_message(tomb.chat, owner, tomb.hops, tomb.deleted_ms),
        &tomb.proof.sig,
    ) {
        return None;
    }
    line(tomb.chat, owner, tomb.hops, &tomb.proof.handovers)
}

/// Whether line `a` is where line `b` started: `b` continues `a` (or is
/// it).
pub(crate) fn continues(a: &[String], b: &[String]) -> bool {
    a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| x == y)
}

/// Whether two lines are one: either continues the other.
#[cfg(test)]
pub(crate) fn same_line(a: &[String], b: &[String]) -> bool {
    continues(a, b) || continues(b, a)
}

/// The proof of a head or tombstone as it travels.
pub(crate) fn wire_proof(proof: &Proof) -> (String, String, Vec<WireHandover>) {
    (
        b64(&proof.cert),
        b64(&proof.sig),
        serde_json::from_str(&proof.handovers).unwrap_or_default(),
    )
}

/// A proof from the wire, kept exactly as signed.
pub(crate) fn proof_from_wire(cert: &str, sig: &str, handovers: &[WireHandover]) -> Option<Proof> {
    if handovers.len() > MAX_HOPS as usize {
        return None;
    }
    Some(Proof {
        cert: unb64(cert)?,
        sig: unb64(sig)?,
        handovers: serde_json::to_string(handovers).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aitvaras_mesh::{DeviceIdentity, MemoryNetwork};

    fn device(net: &MemoryNetwork) -> aitvaras_mesh::MemoryMesh {
        net.join_identity(DeviceIdentity::generate().expect("key"))
            .0
    }

    #[test]
    fn a_line_needs_every_handover_signed_by_the_device_that_gave_it() {
        let net = MemoryNetwork::new();
        let (a, b, c) = (device(&net), device(&net), device(&net));
        let (ha, hb, hc) = (
            a.local_id().to_hex(),
            b.local_id().to_hex(),
            c.local_id().to_hex(),
        );
        let chat = ChatId::from_slice(&[7; 16]).unwrap();
        assert_eq!(line(chat, &ha, 0, "[]"), Some(vec![ha.clone()]));
        let one = hand_over(&a, chat, "[]", &hb, 0).expect("a signs");
        let one_json = serde_json::to_string(&one).unwrap();
        assert_eq!(
            line(chat, &hb, 1, &one_json),
            Some(vec![ha.clone(), hb.clone()])
        );
        let two = hand_over(&b, chat, &one_json, &hc, 1).expect("b signs");
        let two_json = serde_json::to_string(&two).unwrap();
        let full = line(chat, &hc, 2, &two_json).expect("a line");
        assert_eq!(full, vec![ha.clone(), hb.clone(), hc.clone()]);
        // Not for another chat, owner or count of Moves.
        assert_eq!(
            line(ChatId::from_slice(&[8; 16]).unwrap(), &hc, 2, &two_json),
            None
        );
        assert_eq!(line(chat, &hb, 2, &two_json), None);
        assert_eq!(line(chat, &hc, 1, &two_json), None);
        // C can't claim a chat B never gave it: its own signature on B's
        // step doesn't count.
        let forged = hand_over(&c, chat, &one_json, &hc, 1).expect("c signs");
        let mut forged = forged;
        forged[1].from = hb.clone();
        let forged_json = serde_json::to_string(&forged).unwrap();
        assert_eq!(line(chat, &hc, 2, &forged_json), None);
        assert!(continues(std::slice::from_ref(&ha), &full));
        assert!(!continues(std::slice::from_ref(&hc), &full));
        assert!(same_line(&full, &[ha]));
    }
}
