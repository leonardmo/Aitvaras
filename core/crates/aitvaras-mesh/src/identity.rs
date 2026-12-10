use std::fmt;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use zeroize::Zeroizing;

use crate::{DeviceId, MeshError, SecretStore};

/// Name of the device identity in the [`SecretStore`].
const SECRET_NAME: &str = "device-identity";
const FORMAT_VERSION: u8 = 1;
/// The stored form while a key is being replaced: the key in use, then
/// the next one. One value, so the two can't come apart.
const REPLACING_VERSION: u8 = 2;

/// This device's key pair and self-signed certificate.
///
/// The certificate carries no name (empty subject, no SAN), so it says
/// nothing about the device or the app to anyone who sees it (D9).
pub struct DeviceIdentity {
    id: DeviceId,
    cert: CertificateDer<'static>,
    key: Zeroizing<Vec<u8>>,
}

impl DeviceIdentity {
    /// Creates a new Ed25519 key pair and certificate.
    pub fn generate() -> Result<Self, MeshError> {
        let setup = |e: rcgen::Error| MeshError::Setup(e.to_string());
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).map_err(setup)?;
        let mut params = rcgen::CertificateParams::default();
        params.distinguished_name = rcgen::DistinguishedName::new();
        let cert = params.self_signed(&key).map_err(setup)?;
        let cert = cert.der().clone();
        Ok(Self {
            id: DeviceId::from_certificate(&cert),
            cert,
            key: Zeroizing::new(key.serialize_der()),
        })
    }

    /// Loads this device's identity, creating and storing one on first use.
    /// Fails while a replaced key is unfinished: [`Self::load_replaced`]
    /// settles that first.
    pub fn load_or_create(store: &dyn SecretStore) -> Result<Self, MeshError> {
        if let Some(bytes) = store.load(SECRET_NAME)? {
            return Self::decode(&bytes);
        }
        let identity = Self::generate()?;
        store.store(SECRET_NAME, &identity.encode())?;
        Ok(identity)
    }

    /// Makes the key that replaces this device's stored one (`self`) and
    /// stores both, until [`Self::save`] keeps only the new one. The caller
    /// records in between, in its database, that the new one counts.
    pub fn stage_next(&self, store: &dyn SecretStore) -> Result<Self, MeshError> {
        let next = Self::generate()?;
        let mine = self.encode();
        let mut out = Zeroizing::new(vec![REPLACING_VERSION]);
        let len = u32::try_from(mine.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&mine);
        out.extend_from_slice(&next.encode());
        store.store(SECRET_NAME, &out)?;
        Ok(next)
    }

    /// Stores this key alone; a key it replaced is gone for good.
    pub fn save(&self, store: &dyn SecretStore) -> Result<(), MeshError> {
        store.store(SECRET_NAME, &self.encode())
    }

    /// The stored identity and, when a key was being replaced, whether the
    /// new one counts: it does if `in_use`, what the database recorded,
    /// names it. Changes nothing; `None` without a stored one.
    pub fn load_replaced(
        store: &dyn SecretStore,
        in_use: Option<DeviceId>,
    ) -> Result<Option<(Self, Replacing)>, MeshError> {
        let Some(bytes) = store.load(SECRET_NAME)? else {
            return Ok(None);
        };
        let bad = || MeshError::SecretStore("stored device identity is corrupt".into());
        let Some((&REPLACING_VERSION, rest)) = bytes.split_first() else {
            return Ok(Some((Self::decode(&bytes)?, Replacing::No)));
        };
        if rest.len() < 4 {
            return Err(bad());
        }
        let (len, rest) = rest.split_at(4);
        let len = u32::from_be_bytes([len[0], len[1], len[2], len[3]]) as usize;
        if rest.len() <= len {
            return Err(bad());
        }
        let (current, next) = rest.split_at(len);
        let (current, next) = (Self::decode(current)?, Self::decode(next)?);
        Ok(Some(if in_use == Some(next.id) {
            (next, Replacing::Replaced)
        } else {
            (current, Replacing::NotYet)
        }))
    }

    pub fn id(&self) -> DeviceId {
        self.id
    }

    /// Signs `message` with this device's key, for data other devices pass
    /// on (D9: signatures prove who wrote it, whoever relays it). Callers
    /// prefix their messages with their own context string, so a signature
    /// never doubles as one for TLS or another use.
    pub fn sign(&self, message: &[u8]) -> Option<Vec<u8>> {
        use aws_lc_rs::signature::Ed25519KeyPair;
        let pair = Ed25519KeyPair::from_pkcs8(&self.key)
            .or_else(|_| Ed25519KeyPair::from_pkcs8_maybe_unchecked(&self.key))
            .ok()?;
        Some(pair.sign(message).as_ref().to_vec())
    }

    /// This device's certificate: its id is the certificate's SHA-256, so
    /// anyone can check signatures against the id with it.
    pub fn certificate_der(&self) -> Vec<u8> {
        self.cert.to_vec()
    }

    pub(crate) fn certificate(&self) -> CertificateDer<'static> {
        self.cert.clone()
    }

    pub(crate) fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.to_vec()))
    }

    fn encode(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(5 + self.cert.len() + self.key.len()));
        out.push(FORMAT_VERSION);
        let cert_len = u32::try_from(self.cert.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&cert_len.to_be_bytes());
        out.extend_from_slice(&self.cert);
        out.extend_from_slice(&self.key);
        out
    }

    fn decode(bytes: &[u8]) -> Result<Self, MeshError> {
        let bad = || MeshError::SecretStore("stored device identity is corrupt".into());
        let (&version, rest) = bytes.split_first().ok_or_else(bad)?;
        if version != FORMAT_VERSION || rest.len() < 4 {
            return Err(bad());
        }
        let (len, rest) = rest.split_at(4);
        let len = u32::from_be_bytes([len[0], len[1], len[2], len[3]]) as usize;
        if rest.len() <= len {
            return Err(bad());
        }
        let (cert, key) = rest.split_at(len);
        // The key must still sign: catches a store that mixed up entries.
        rcgen::KeyPair::try_from(key).map_err(|_| bad())?;
        let cert = CertificateDer::from(cert.to_vec());
        Ok(Self {
            id: DeviceId::from_certificate(&cert),
            cert,
            key: Zeroizing::new(key.to_vec()),
        })
    }
}

/// How far replacing the stored key got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replacing {
    /// There's one key.
    No,
    /// It broke off before the new key counted: the old one still does.
    NotYet,
    /// The new key counts; the old one is still stored.
    Replaced,
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemorySecretStore;

    #[test]
    fn identity_persists_and_corruption_is_an_error() {
        let store = MemorySecretStore::new();
        let a = DeviceIdentity::load_or_create(&store).expect("create");
        let b = DeviceIdentity::load_or_create(&store).expect("load");
        assert_eq!(a.id(), b.id());
        assert_ne!(a.id(), DeviceIdentity::generate().expect("gen").id());

        store.store(SECRET_NAME, b"\x01garbage").expect("store");
        assert!(DeviceIdentity::load_or_create(&store).is_err());
        store.store(SECRET_NAME, b"").expect("store");
        assert!(DeviceIdentity::load_or_create(&store).is_err());
    }

    #[test]
    fn a_replaced_key_counts_once_recorded_and_only_then() {
        let store = MemorySecretStore::new();
        let old = DeviceIdentity::load_or_create(&store).expect("create");
        let loaded = |in_use| {
            let (id, state) = DeviceIdentity::load_replaced(&store, in_use)
                .expect("load")
                .expect("stored");
            (id.id(), state)
        };
        assert_eq!(loaded(None), (old.id(), Replacing::No));
        let new = old.stage_next(&store).expect("stage");
        assert_eq!(loaded(None), (old.id(), Replacing::NotYet));
        // What the database says of some other key changes nothing.
        assert_eq!(loaded(Some(old.id())), (old.id(), Replacing::NotYet));
        assert_eq!(loaded(Some(new.id())), (new.id(), Replacing::Replaced));
        // A caller that can't tell which counts gets neither.
        assert!(DeviceIdentity::load_or_create(&store).is_err());
        new.save(&store).expect("save");
        assert_eq!(loaded(None), (new.id(), Replacing::No));
        let bytes = store.load(SECRET_NAME).expect("load").expect("stored");
        assert!(
            !bytes.windows(old.key.len()).any(|w| w == &old.key[..]),
            "the old key is gone"
        );
        store
            .store(SECRET_NAME, &[2, 0, 0, 0, 9, 1])
            .expect("store");
        assert!(DeviceIdentity::load_replaced(&store, None).is_err());
    }

    #[test]
    fn signatures_check_against_the_id_and_nothing_else() {
        let me = DeviceIdentity::generate().expect("gen");
        let other = DeviceIdentity::generate().expect("gen");
        let sig = me.sign(b"aitvaras/test\0hello").expect("sign");
        let cert = me.certificate_der();
        assert!(crate::verify(
            &cert,
            &me.id(),
            b"aitvaras/test\0hello",
            &sig
        ));
        assert!(!crate::verify(
            &cert,
            &me.id(),
            b"aitvaras/test\0hellO",
            &sig
        ));
        assert!(!crate::verify(
            &cert,
            &other.id(),
            b"aitvaras/test\0hello",
            &sig
        ));
        let theirs = other.certificate_der();
        assert!(!crate::verify(
            &theirs,
            &me.id(),
            b"aitvaras/test\0hello",
            &sig
        ));
        assert!(!crate::verify(
            &theirs,
            &other.id(),
            b"aitvaras/test\0hello",
            &sig
        ));
        assert!(!crate::verify(b"garbage", &me.id(), b"x", &sig));
        assert!(!crate::verify(
            &cert,
            &me.id(),
            b"aitvaras/test\0hello",
            b"short"
        ));
    }

    #[test]
    fn debug_never_prints_the_key() {
        let id = DeviceIdentity::generate().expect("gen");
        let text = format!("{id:?}");
        assert!(!text.contains("key"), "{text}");
    }
}
