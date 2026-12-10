//! Giving this device a new key, so it can come back after it was removed
//! (D11; devices-and-sync.md, "Removing a device").
//!
//! The key lives in the secret store, what it signed and who is paired in
//! files and the database, so the swap can break off anywhere. One commit
//! decides ([`aitvaras_store::devices::replace_key`]):
//!
//! 1. The secret store gets the old and the new key, as one value.
//! 2. **The database commits**: the old key is removed, it has signed every
//!    chat of this device over to the new one, and the new one is the key
//!    in use.
//! 3. The saved pairings go (they're with the old key), then the old key
//!    does, and the running mesh takes the new one.
//!
//! Before 2 the old key counts and the new one is dropped; after it the
//! rest is done at the next start, or before the next pairing.

use std::path::Path;
use std::sync::Arc;

use aitvaras_mesh::{DeviceId, DeviceIdentity, Mesh, Replacing, SecretStore};
use aitvaras_peer::Peers;
use aitvaras_store::{Store, devices};

use crate::error::CoreError;
use crate::mirrors::proof;

pub(crate) fn failed(e: aitvaras_mesh::MeshError) -> CoreError {
    CoreError::Invalid {
        message: format!("Can't use this device's key: {e}"),
    }
}

/// The key that counts, and whether everything about it is settled.
/// Blocking.
pub(crate) fn settle(
    store: &Store,
    secrets: &dyn SecretStore,
    peers_file: &Path,
) -> Result<(DeviceIdentity, Result<(), CoreError>), CoreError> {
    let in_use = store
        .read(devices::key_in_use)?
        .and_then(|hex| DeviceId::from_hex(&hex));
    let Some((identity, state)) = DeviceIdentity::load_replaced(secrets, in_use).map_err(failed)?
    else {
        let new = DeviceIdentity::load_or_create(secrets).map_err(failed)?;
        return Ok((new, Ok(())));
    };
    let settled = match state {
        Replacing::No => Ok(()),
        Replacing::NotYet => identity.save(secrets).map_err(failed),
        Replacing::Replaced => finish(store, secrets, peers_file, &identity),
    };
    Ok((identity, settled))
}

/// Step 3, up to the old key's end.
fn finish(
    store: &Store,
    secrets: &dyn SecretStore,
    peers_file: &Path,
    identity: &DeviceIdentity,
) -> Result<(), CoreError> {
    // A power loss must not take the commit back once the old key is gone.
    store.make_durable()?;
    Peers::default()
        .save(peers_file)
        .map_err(|e| CoreError::Storage {
            message: e.to_string(),
        })?;
    identity.save(secrets).map_err(failed)
}

/// Steps 1 and 2: `current` gives way to a new key. `mesh` still signs
/// with `current`.
pub(crate) async fn replace(
    store: &Store,
    secrets: Arc<dyn SecretStore>,
    mesh: Arc<dyn Mesh>,
    current: DeviceIdentity,
) -> Result<(), CoreError> {
    let old = current.id();
    let next = blocking(move || current.stage_next(secrets.as_ref()).map_err(failed)).await?;
    let (old, new) = (old.to_hex(), next.id().to_hex());
    store
        .write(move |ctx| {
            devices::replace_key(ctx, &old, &new, &mut |chat, hops, held| {
                // A chat whose line doesn't end here proves nothing to hand
                // on; one that moved too often can't.
                proof::line(chat, &old, hops, held)?;
                let handovers = proof::hand_over(mesh.as_ref(), chat, held, &new, hops)?;
                serde_json::to_string(&handovers).ok()
            })
        })
        .await?;
    Ok(())
}

pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| CoreError::Storage {
            message: "cancelled".into(),
        })?
}
