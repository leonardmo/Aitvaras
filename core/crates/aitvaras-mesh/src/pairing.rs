//! Pairing: a one-time secret shown as a QR code or a link to paste.
//!
//! The listening device opens a window and shows a [`PairingLink`] with its
//! fingerprint, its addresses and a fresh 256-bit secret. The joining device
//! connects with mutual TLS, pinning the listener's fingerprint from the
//! link, and proves it knows the secret with an HMAC over the TLS exporter
//! value (RFC 8446 §7.5) of this very connection, so the proof can't be
//! replayed on another connection or relayed by a man in the middle. The
//! listener answers with its own proof. Then both pin each other.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_lc_rs::hmac;
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tokio::sync::watch;
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::{DeviceId, PairingError};

/// How long a pairing window stays open: long enough to copy a link from a
/// server's terminal into the app without hurrying. The link still works
/// only once, and its 256-bit secret can't be guessed in that time.
pub const PAIRING_WINDOW: Duration = Duration::from_secs(10 * 60);

const LINK_PREFIX: &str = "aitvaras-pair:1:";
const MAX_LINK_ADDRS: usize = 16;
const PROOF_CONTEXT: &[u8] = b"aitvaras pairing v1";
/// Label for the TLS exporter value the proofs are bound to.
pub(crate) const EXPORTER_LABEL: &[u8] = b"EXPORTER-aitvaras-pairing-v1";

pub(crate) type Secret = Zeroizing<[u8; 32]>;
pub(crate) type Binding = [u8; 32];

/// What the QR code or the pasted link carries.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub listener: DeviceId,
    pub addrs: Vec<SocketAddr>,
    secret: Secret,
}

impl PairingLink {
    /// The text to show as a QR code or to copy.
    pub fn encode(&self) -> String {
        let mut bytes = Vec::with_capacity(64 + self.addrs.len() * 19);
        bytes.extend_from_slice(self.listener.as_bytes());
        bytes.extend_from_slice(&self.secret[..]);
        for addr in self.addrs.iter().take(MAX_LINK_ADDRS) {
            match addr.ip() {
                IpAddr::V4(ip) => {
                    bytes.push(4);
                    bytes.extend_from_slice(&ip.octets());
                }
                IpAddr::V6(ip) => {
                    bytes.push(6);
                    bytes.extend_from_slice(&ip.octets());
                }
            }
            bytes.extend_from_slice(&addr.port().to_be_bytes());
        }
        let text = format!("{LINK_PREFIX}{}", URL_SAFE_NO_PAD.encode(&bytes));
        bytes.fill(0);
        text
    }

    pub fn parse(text: &str) -> Result<Self, PairingError> {
        let bad = PairingError::InvalidLink;
        let body = text.trim().strip_prefix(LINK_PREFIX).ok_or(bad.clone())?;
        if body.len() > 1024 {
            return Err(bad);
        }
        let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(body).map_err(|_| bad.clone())?);
        if bytes.len() < 64 {
            return Err(bad);
        }
        let mut id = [0u8; 32];
        id.copy_from_slice(&bytes[..32]);
        let mut secret = Zeroizing::new([0u8; 32]);
        secret.copy_from_slice(&bytes[32..64]);
        let mut rest = &bytes[64..];
        let mut addrs = Vec::new();
        while let Some((&tag, tail)) = rest.split_first() {
            let ip_len = match tag {
                4 => 4,
                6 => 16,
                _ => return Err(bad),
            };
            if tail.len() < ip_len + 2 || addrs.len() == MAX_LINK_ADDRS {
                return Err(bad);
            }
            let ip = if tag == 4 {
                let mut o = [0u8; 4];
                o.copy_from_slice(&tail[..4]);
                IpAddr::V4(Ipv4Addr::from(o))
            } else {
                let mut o = [0u8; 16];
                o.copy_from_slice(&tail[..16]);
                IpAddr::V6(Ipv6Addr::from(o))
            };
            let port = u16::from_be_bytes([tail[ip_len], tail[ip_len + 1]]);
            if port == 0 {
                return Err(bad);
            }
            addrs.push(SocketAddr::new(ip, port));
            rest = &tail[ip_len + 2..];
        }
        if addrs.is_empty() {
            return Err(bad);
        }
        Ok(Self {
            listener: DeviceId::from_bytes(id),
            addrs,
            secret,
        })
    }

    pub(crate) fn secret(&self) -> &Secret {
        &self.secret
    }

    #[doc(hidden)]
    /// Test hook: the same link with a different secret.
    pub fn with_random_secret(&self) -> Self {
        Self {
            secret: random_secret(),
            ..self.clone()
        }
    }
}

impl fmt::Debug for PairingLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingLink")
            .field("listener", &self.listener)
            .field("addrs", &self.addrs.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Role {
    Joiner = 1,
    Listener = 2,
}

pub(crate) fn random_secret() -> Secret {
    let mut secret = Zeroizing::new([0u8; 32]);
    // The system RNG failing means the OS is broken; a zero secret would be
    // a disaster, so this is the one place a panic is the right answer.
    #[allow(clippy::expect_used)]
    SystemRandom::new()
        .fill(&mut secret[..])
        .expect("system random number generator failed");
    secret
}

fn proof_message(role: Role, binding: &Binding, joiner: &DeviceId, listener: &DeviceId) -> Vec<u8> {
    let mut msg = Vec::with_capacity(PROOF_CONTEXT.len() + 1 + 96);
    msg.extend_from_slice(PROOF_CONTEXT);
    msg.push(role as u8);
    msg.extend_from_slice(binding);
    msg.extend_from_slice(joiner.as_bytes());
    msg.extend_from_slice(listener.as_bytes());
    msg
}

pub(crate) fn proof(
    secret: &Secret,
    role: Role,
    binding: &Binding,
    joiner: &DeviceId,
    listener: &DeviceId,
) -> [u8; 32] {
    let key = hmac::Key::new(hmac::HMAC_SHA256, &secret[..]);
    let tag = hmac::sign(&key, &proof_message(role, binding, joiner, listener));
    let mut out = [0u8; 32];
    out.copy_from_slice(tag.as_ref());
    out
}

/// Constant-time check (aws-lc-rs `hmac::verify`).
pub(crate) fn verify_proof(
    secret: &Secret,
    role: Role,
    binding: &Binding,
    joiner: &DeviceId,
    listener: &DeviceId,
    candidate: &[u8],
) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, &secret[..]);
    hmac::verify(
        &key,
        &proof_message(role, binding, joiner, listener),
        candidate,
    )
    .is_ok()
}

struct Window {
    secret: Secret,
    listener: DeviceId,
    closes_at: Instant,
}

/// The listening side's pairing window. Clones share state.
#[derive(Clone)]
pub(crate) struct PairingState {
    window: Arc<Mutex<Option<Window>>>,
    /// When the open window ends, for whoever shows the link.
    ends: Arc<watch::Sender<Option<Instant>>>,
}

impl Default for PairingState {
    fn default() -> Self {
        PairingState {
            window: Arc::default(),
            ends: Arc::new(watch::channel(None).0),
        }
    }
}

impl fmt::Debug for PairingState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingState")
            .field("open", &self.is_open())
            .finish()
    }
}

impl PairingState {
    /// Opens (or reopens, with a new secret) the window.
    pub(crate) fn open(&self, listener: DeviceId, addrs: Vec<SocketAddr>) -> PairingLink {
        let secret = random_secret();
        let link = PairingLink {
            listener,
            addrs,
            secret: secret.clone(),
        };
        if let Ok(mut w) = self.window.lock() {
            let closes_at = Instant::now() + PAIRING_WINDOW;
            *w = Some(Window {
                secret,
                listener,
                closes_at,
            });
            self.ends.send_replace(Some(closes_at));
        }
        link
    }

    /// When the open window ends. It turns `None` when the window is used
    /// or closed; the end itself isn't announced.
    pub(crate) fn window(&self) -> watch::Receiver<Option<Instant>> {
        self.ends.subscribe()
    }

    pub(crate) fn close(&self) {
        if let Ok(mut w) = self.window.lock() {
            *w = None;
            self.ends.send_replace(None);
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        let Ok(mut w) = self.window.lock() else {
            return false;
        };
        match w.as_ref() {
            Some(win) if Instant::now() < win.closes_at => true,
            Some(_) => {
                *w = None;
                false
            }
            None => false,
        }
    }

    /// Whether `candidate` proves the open window's secret, without using
    /// the window up.
    pub(crate) fn proves(&self, binding: &Binding, joiner: &DeviceId, candidate: &[u8]) -> bool {
        if !self.is_open() {
            return false;
        }
        let Ok(w) = self.window.lock() else {
            return false;
        };
        w.as_ref().is_some_and(|win| {
            verify_proof(
                &win.secret,
                Role::Joiner,
                binding,
                joiner,
                &win.listener,
                candidate,
            )
        })
    }

    /// Checks the joiner's proof. On success the window closes (one use)
    /// and the listener's proof is returned. Wrong proofs don't close it:
    /// a 256-bit secret can't be guessed, and closing on failures would only
    /// let anyone on the network block pairing.
    pub(crate) fn verify(
        &self,
        binding: &Binding,
        joiner: &DeviceId,
        candidate: &[u8],
    ) -> Result<[u8; 32], PairingError> {
        let mut w = self.window.lock().map_err(|_| PairingError::WindowClosed)?;
        let Some(win) = w.as_mut() else {
            return Err(PairingError::WindowClosed);
        };
        if Instant::now() >= win.closes_at {
            *w = None;
            return Err(PairingError::WindowClosed);
        }
        let listener = win.listener;
        if verify_proof(
            &win.secret,
            Role::Joiner,
            binding,
            joiner,
            &listener,
            candidate,
        ) {
            let reply = proof(&win.secret, Role::Listener, binding, joiner, &listener);
            *w = None;
            self.ends.send_replace(None);
            Ok(reply)
        } else {
            Err(PairingError::WrongSecret)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> DeviceId {
        DeviceId::from_bytes([n; 32])
    }

    fn addr() -> SocketAddr {
        "192.0.2.10:4433".parse().expect("addr")
    }

    #[test]
    fn link_round_trip_and_garbage() {
        let state = PairingState::default();
        let v6: SocketAddr = "[2001:db8::1]:9".parse().expect("addr");
        let link = state.open(id(1), vec![addr(), v6]);
        let parsed = PairingLink::parse(&link.encode()).expect("parse");
        assert_eq!(parsed, link);

        for bad in [
            "",
            "aitvaras-pair:1:",
            "aitvaras-pair:2:AAAA",
            "aitvaras-pair:1:!!!",
            &link.encode()[..40],
            &format!("{}AAAA", link.encode()),
        ] {
            assert_eq!(
                PairingLink::parse(bad),
                Err(PairingError::InvalidLink),
                "{bad}"
            );
        }
        let no_addrs = PairingLink {
            addrs: vec![],
            ..link.clone()
        };
        assert!(PairingLink::parse(&no_addrs.encode()).is_err());
        assert!(PairingLink::parse(&format!("{LINK_PREFIX}{}", "A".repeat(4000))).is_err());
    }

    #[test]
    fn debug_hides_the_secret() {
        let link = PairingState::default().open(id(1), vec![addr()]);
        let text = format!("{link:?}");
        assert!(!text.contains("secret"), "{text}");
    }

    #[tokio::test]
    async fn proof_is_single_use_and_bound_to_the_connection() {
        let state = PairingState::default();
        let link = state.open(id(1), vec![addr()]);
        let binding = [7u8; 32];
        let p = proof(link.secret(), Role::Joiner, &binding, &id(2), &id(1));

        // A proof for another connection (binding) or another joiner fails.
        assert_eq!(
            state.verify(&[8u8; 32], &id(2), &p),
            Err(PairingError::WrongSecret)
        );
        assert_eq!(
            state.verify(&binding, &id(3), &p),
            Err(PairingError::WrongSecret)
        );
        // The listener's role can't be reflected back as the joiner's.
        let reflected = proof(link.secret(), Role::Listener, &binding, &id(2), &id(1));
        assert_eq!(
            state.verify(&binding, &id(2), &reflected),
            Err(PairingError::WrongSecret)
        );

        let reply = state.verify(&binding, &id(2), &p).expect("valid");
        assert!(verify_proof(
            link.secret(),
            Role::Listener,
            &binding,
            &id(2),
            &id(1),
            &reply
        ));
        // Replaying the same valid proof: the window is gone.
        assert_eq!(
            state.verify(&binding, &id(2), &p),
            Err(PairingError::WindowClosed)
        );
    }

    #[tokio::test]
    async fn wrong_proofs_do_not_close_the_window() {
        let state = PairingState::default();
        let link = state.open(id(1), vec![addr()]);
        for _ in 0..100 {
            assert_eq!(
                state.verify(&[0; 32], &id(2), &[0; 32]),
                Err(PairingError::WrongSecret)
            );
        }
        let good = proof(link.secret(), Role::Joiner, &[0; 32], &id(2), &id(1));
        assert!(state.verify(&[0; 32], &id(2), &good).is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn window_expires() {
        let state = PairingState::default();
        let link = state.open(id(1), vec![addr()]);
        assert!(state.is_open());
        tokio::time::advance(PAIRING_WINDOW).await;
        assert!(!state.is_open());
        let good = proof(link.secret(), Role::Joiner, &[0; 32], &id(2), &id(1));
        assert_eq!(
            state.verify(&[0; 32], &id(2), &good),
            Err(PairingError::WindowClosed)
        );
    }
}
