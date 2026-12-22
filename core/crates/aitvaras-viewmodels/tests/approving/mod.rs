//! The user's OK for a new device, as the apps give it.
#![allow(dead_code, clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use aitvaras_mesh::{DeviceId, TrustStore};
use aitvaras_viewmodels::{Core, GroupState, WaitingDevice};

/// Waits until `core` shows the device with this code as waiting.
pub async fn shown(core: &Arc<Core>, code: &str) -> WaitingDevice {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let waiting = core.waiting_devices().await.unwrap();
        if let Some(device) = waiting.into_iter().find(|w| w.code == code) {
            return device;
        }
        assert!(tokio::time::Instant::now() < deadline, "never shown");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The user says yes on `approver` to `new`, which just paired with
/// another device, and it gets in.
pub async fn let_in(approver: &Arc<Core>, new: &Arc<Core>) {
    let GroupState::Waiting { code, .. } = new.group_state().await.unwrap() else {
        panic!("it doesn't wait: {:?}", new.group_state().await);
    };
    let device = shown(approver, &code).await;
    assert!(
        approver
            .approve_device(&device.id, device.has_screen)
            .await
            .unwrap()
    );
    joined(new).await;
}

pub async fn joined(new: &Arc<Core>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while new.group_state().await.unwrap() != GroupState::Member {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{:?}",
            new.group_state().await
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // And its devices show.
    let others = new.store().read(aitvaras_store::accepted::group).unwrap();
    while others.iter().filter(|d| new.on(&d.mesh_id).is_ok()).count() + 1 < others.len() {
        assert!(tokio::time::Instant::now() < deadline, "not listed");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// What a stand-in without a core answers to a hello; `None` for anything
/// else.
pub fn hello(body: &[u8]) -> Option<Vec<u8>> {
    use aitvaras_peer::protocol::{Compatibility, Envelope, Request, Response};
    let request: Envelope<Request> = serde_json::from_slice(body).ok()?;
    matches!(request.body, Request::Hello { .. }).then(|| {
        Envelope::new(Response::Hello {
            app_version: "1.0.0".into(),
            compatibility: Compatibility::Same,
        })
        .encode()
    })
}

/// After `new` paired: the user says yes on the first of `others` that
/// can, if anyone has to.
pub async fn let_in_by_any(others: &[&Arc<Core>], new: &Arc<Core>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while let GroupState::Waiting { code, .. } = new.group_state().await.unwrap() {
        for other in others {
            let waiting = other.waiting_devices().await.unwrap();
            if let Some(w) = waiting.iter().find(|w| w.code == code && w.can_approve) {
                match other.approve_device(&w.id, w.has_screen).await {
                    // Another one's yes got here in between.
                    Ok(_) | Err(aitvaras_viewmodels::CoreError::NotFound { .. }) => {}
                    Err(error) => panic!("{error}"),
                }
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "nobody could");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    joined(new).await;
}

/// `core` accepts a device that has no core of its own here (a stand-in
/// for a hacked or older one), as if the user approved it and let it use
/// this device.
pub async fn accept(core: &Arc<Core>, trust: &TrustStore, id: DeviceId) {
    let hex = id.to_hex();
    core.store()
        .write(move |ctx| ctx.accept_device(&hex, None, "", false))
        .await
        .unwrap();
    core.set_device_access(&id.to_hex(), true, None)
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !trust.is_pinned(&id) {
        assert!(tokio::time::Instant::now() < deadline, "never trusted");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Lets all these devices use each other (D35), as the user would on each
/// one's page, once each knows the others.
pub async fn may_use_each_other(devices: &[&Arc<Core>]) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    for used in devices {
        for user in devices.iter().filter(|user| !Arc::ptr_eq(user, used)) {
            let id = user.device_id().unwrap();
            while let Err(error) = used.set_device_access(&id, true, None).await {
                assert!(tokio::time::Instant::now() < deadline, "{error}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}
