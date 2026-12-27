//! What the user hears about their devices on every one with a screen
//! (D9): a device that waits for the OK, a new one, and a removed one.
//!
//! What was said before is stored, so each is said once, and a device that
//! was off says it at its next start.

use std::collections::BTreeMap;

use aitvaras_model::{Notification, NotificationKind};
use aitvaras_store::accepted::{self, DeviceRole, RecordKind};
use aitvaras_store::devices::{self, Standing};
use aitvaras_store::{StoreError, WriteCtx};
use serde::{Deserialize, Serialize};

use crate::remote::join::{GroupState, state_of, waiting_at};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Said {
    Waits,
    In,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Announced {
    /// By mesh ID, with the name it had.
    devices: BTreeMap<String, (Said, String)>,
    /// This device was removed.
    removed: bool,
}

/// The notification for a waiting device; the app takes it back once the
/// device doesn't wait any more.
pub(crate) fn waiting_id(device: &str) -> String {
    format!("device-waiting-{device}")
}

/// The notification for a device that asks to use another one; the app
/// takes it back once the request ended.
pub(crate) fn asks_id(used: &str, device: &str) -> String {
    format!("device-asks-{used}-{device}")
}

/// What the user hears of `row`'s request to use `used`, called `host`
/// (`None`: this device).
pub(crate) fn asks(used: &str, host: Option<&str>, row: &crate::AccessRow) -> Notification {
    Notification {
        id: asks_id(used, &row.device),
        title: crate::access::wants_to_use(row, host),
        body: format!(
            "Allow it only if you asked for this and it shows the code {}.",
            row.code
        ),
        kind: NotificationKind::NeedsYou,
        chat: None,
        silent: false,
    }
}

fn called(name: &str) -> String {
    if name.is_empty() {
        "A device".into()
    } else {
        format!("\u{201c}{name}\u{201d}")
    }
}

/// Compares the user's devices with what was said before, notes the
/// difference and returns what to say now. The first time only notes it.
pub(crate) fn news(ctx: &mut WriteCtx<'_>, me: &str) -> Result<Vec<Notification>, StoreError> {
    let stored = accepted::announced(ctx.conn())?;
    let before: Option<Announced> = stored.and_then(|text| serde_json::from_str(&text).ok());
    let conn = ctx.conn();
    let state = state_of(conn, me)?;
    let mut now = Announced {
        devices: BTreeMap::new(),
        removed: matches!(state, GroupState::Removed { .. }),
    };
    let waiting = waiting_at(conn, me, "", DeviceRole::Screen)?;
    for w in waiting.iter().filter(|w| w.can_approve) {
        now.devices
            .insert(w.id.clone(), (Said::Waits, w.name.clone()));
    }
    for d in accepted::group(conn)? {
        if d.mesh_id != me {
            now.devices.insert(d.mesh_id, (Said::In, d.name));
        }
    }
    let Some(before) = before else {
        ctx.set_announced(&serde_json::to_string(&now)?)?;
        return Ok(Vec::new());
    };
    if before == now {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    let mut say = |id: String, title: String, body: String, kind| {
        out.push(Notification {
            id,
            title,
            body,
            kind,
            chat: None,
            silent: false,
        });
    };
    if let GroupState::Removed { by } = &state
        && !before.removed
    {
        let by = by.as_ref().map(|by| format!(" on {}", called(by)));
        say(
            "device-removed-here".into(),
            "This device was removed".into(),
            format!(
                "It was removed from your devices{}. Pair it again to bring it back.",
                by.unwrap_or_default()
            ),
            NotificationKind::Notice,
        );
    }
    // A device that just joined the others doesn't list them all as new.
    let alone = !before.devices.values().any(|(said, _)| *said == Said::In);
    for (id, (said, name)) in &now.devices {
        let known = before.devices.get(id).map(|(said, _)| *said);
        match said {
            Said::Waits if known.is_none() => {
                let w = waiting.iter().find(|w| w.id == *id);
                let on = w
                    .map(|w| w.introduced_by.as_str())
                    .filter(|by| !by.is_empty())
                    .map(|by| format!("Paired on {}. ", called(by)));
                say(
                    waiting_id(id),
                    format!("{} waits for your OK", called(name)),
                    format!(
                        "{}Let it in only if it shows the code {}.",
                        on.unwrap_or_default(),
                        w.map(|w| w.code.as_str()).unwrap_or_default()
                    ),
                    NotificationKind::NeedsYou,
                );
            }
            Said::In if known != Some(Said::In) => {
                let joined = alone
                    && !accepted::proofs_about(ctx.conn(), id)?
                        .iter()
                        .any(|r| r.kind == RecordKind::Introduce && r.signer == me);
                if !joined {
                    say(
                        format!("device-new-{id}"),
                        format!("New device: {}", called(name)),
                        "It belongs to your devices now. If you didn't add it, remove it in \
                         Settings."
                            .into(),
                        NotificationKind::Notice,
                    );
                }
            }
            _ => {}
        }
    }
    for (id, (_, name)) in &before.devices {
        if now.devices.contains_key(id) || devices::standing(ctx.conn(), id)? != Standing::Removed {
            continue;
        }
        let by = accepted::remover(ctx.conn(), id)?.map(|by| format!(" on {}", called(&by)));
        say(
            format!("device-removed-{id}"),
            format!("{} was removed", called(name)),
            format!(
                "It was removed from your devices{}.",
                by.unwrap_or_default()
            ),
            NotificationKind::Notice,
        );
    }
    ctx.set_announced(&serde_json::to_string(&now)?)?;
    Ok(out)
}
