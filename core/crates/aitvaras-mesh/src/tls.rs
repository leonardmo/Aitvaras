//! rustls configuration: TLS 1.3 only, post-quantum hybrid key exchange
//! only, Ed25519 only, and certificates checked by pinned fingerprint.
//!
//! The only decision made here is "is this certificate's fingerprint one we
//! pinned?". Handshake signatures are verified by rustls itself
//! (`verify_tls13_signature`), which proves the peer holds the pinned key.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, aws_lc_rs};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig,
    SignatureScheme,
};

use crate::pairing::PairingState;
use crate::{DeviceId, DeviceIdentity, MeshError, TrustStore};

/// ALPN protocol id. Deliberately neutral: it doesn't name the app (D9).
pub(crate) const ALPN: &[u8] = b"m1";

/// aws-lc-rs with only the X25519+ML-KEM-768 hybrid group: no classical-only
/// fallback, so there's nothing to downgrade to.
pub(crate) fn provider() -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768],
        ..aws_lc_rs::default_provider()
    })
}

fn setup(e: Error) -> MeshError {
    MeshError::Setup(e.to_string())
}

pub(crate) fn server_config(
    identity: &DeviceIdentity,
    trust: TrustStore,
    pairing: PairingState,
) -> Result<ServerConfig, MeshError> {
    let provider = provider();
    let verifier = PinnedClientVerifier {
        trust,
        pairing,
        algorithms: provider.signature_verification_algorithms,
    };
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(setup)?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_single_cert(vec![identity.certificate()], identity.private_key())
        .map_err(setup)?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    config.max_early_data_size = 0; // no 0-RTT: early data is replayable
    config.send_tls13_tickets = 0;
    Ok(config)
}

/// A client config that accepts exactly one server: `expected`.
pub(crate) fn client_config(
    identity: &DeviceIdentity,
    expected: DeviceId,
) -> Result<ClientConfig, MeshError> {
    let provider = provider();
    let verifier = PinnedServerVerifier {
        expected,
        algorithms: provider.signature_verification_algorithms,
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(setup)?
        .dangerous() // a custom verifier: pinning instead of a CA
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(vec![identity.certificate()], identity.private_key())
        .map_err(setup)?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    config.enable_early_data = false;
    config.resumption = rustls::client::Resumption::disabled();
    Ok(config)
}

/// Fingerprint of the single certificate the peer presented.
pub(crate) fn peer_id(certs: &[CertificateDer<'_>]) -> Option<DeviceId> {
    match certs {
        [only] => Some(DeviceId::from_certificate(only)),
        _ => None,
    }
}

fn unknown_key() -> Error {
    Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)
}

fn check_tls13_signature(
    algorithms: &WebPkiSupportedAlgorithms,
    message: &[u8],
    cert: &CertificateDer<'_>,
    dss: &DigitallySignedStruct,
) -> Result<HandshakeSignatureValid, Error> {
    if dss.scheme != SignatureScheme::ED25519 {
        return Err(Error::PeerIncompatible(
            rustls::PeerIncompatible::NoSignatureSchemesInCommon,
        ));
    }
    rustls::crypto::verify_tls13_signature(message, cert, dss, algorithms)
}

#[derive(Debug)]
struct PinnedServerVerifier {
    expected: DeviceId,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if intermediates.is_empty() && DeviceId::from_certificate(end_entity) == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(unknown_key())
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls13RequiredForQuic,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        check_tls13_signature(&self.algorithms, message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

/// Accepts pinned devices. While the user has a pairing window open it also
/// lets an unknown device finish the handshake, but such a connection can
/// only run the pairing exchange (checked again after the handshake).
#[derive(Debug)]
struct PinnedClientVerifier {
    trust: TrustStore,
    pairing: PairingState,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for PinnedClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        if !intermediates.is_empty() {
            return Err(unknown_key());
        }
        let id = DeviceId::from_certificate(end_entity);
        if self.trust.may_connect(&id) || self.pairing.is_open() {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(unknown_key())
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls13RequiredForQuic,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        check_tls13_signature(&self.algorithms, message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    //! Handshakes over rustls's in-memory connections, to check what QUIC
    //! can't show directly: the negotiated version and key exchange group,
    //! and that downgrades fail.
    use super::*;
    use rustls::{ClientConnection, ServerConnection};

    fn handshake(
        client: ClientConfig,
        server: ServerConfig,
    ) -> Result<(ClientConnection, ServerConnection), Error> {
        let name = ServerName::try_from("192.0.2.1").map_err(|_| Error::General("name".into()))?;
        let mut c = ClientConnection::new(Arc::new(client), name)?;
        let mut s = ServerConnection::new(Arc::new(server))?;
        for _ in 0..20 {
            let mut buf = Vec::new();
            while c.wants_write() {
                c.write_tls(&mut buf)
                    .map_err(|e| Error::General(e.to_string()))?;
            }
            let mut rd = &buf[..];
            while !rd.is_empty() {
                s.read_tls(&mut rd)
                    .map_err(|e| Error::General(e.to_string()))?;
            }
            s.process_new_packets()?;
            let mut buf = Vec::new();
            while s.wants_write() {
                s.write_tls(&mut buf)
                    .map_err(|e| Error::General(e.to_string()))?;
            }
            let mut rd = &buf[..];
            while !rd.is_empty() {
                c.read_tls(&mut rd)
                    .map_err(|e| Error::General(e.to_string()))?;
            }
            c.process_new_packets()?;
            if !c.is_handshaking() && !s.is_handshaking() {
                return Ok((c, s));
            }
        }
        Err(Error::General("handshake did not finish".into()))
    }

    struct Pair {
        a: DeviceIdentity,
        b: DeviceIdentity,
        trust_b: TrustStore,
    }

    fn pair() -> Pair {
        let a = DeviceIdentity::generate().expect("a");
        let b = DeviceIdentity::generate().expect("b");
        let trust_b = TrustStore::new();
        trust_b.pin(a.id());
        Pair { a, b, trust_b }
    }

    #[test]
    fn pinned_handshake_is_tls13_with_post_quantum_key_exchange() {
        let p = pair();
        let server = server_config(&p.b, p.trust_b.clone(), PairingState::default()).expect("s");
        let client = client_config(&p.a, p.b.id()).expect("c");
        let (c, s) = handshake(client, server).expect("handshake");
        assert_eq!(c.protocol_version(), Some(rustls::ProtocolVersion::TLSv1_3));
        assert_eq!(
            c.negotiated_key_exchange_group().map(|g| g.name()),
            Some(rustls::NamedGroup::X25519MLKEM768)
        );
        assert_eq!(c.alpn_protocol(), Some(ALPN));
        let peer = s.peer_certificates().and_then(peer_id);
        assert_eq!(peer, Some(p.a.id()));
    }

    #[test]
    fn unpinned_client_and_substituted_server_are_rejected() {
        let p = pair();
        let stranger = DeviceIdentity::generate().expect("stranger");
        let server = server_config(&p.b, p.trust_b.clone(), PairingState::default()).expect("s");
        let client = client_config(&stranger, p.b.id()).expect("c");
        assert!(handshake(client, server).is_err(), "unpinned client got in");

        // Key substitution: the stranger answers where B is expected.
        let trust = TrustStore::new();
        trust.pin(p.a.id());
        let fake = server_config(&stranger, trust, PairingState::default()).expect("s");
        let client = client_config(&p.a, p.b.id()).expect("c");
        assert!(
            handshake(client, fake).is_err(),
            "client accepted a substituted key"
        );
    }

    #[test]
    fn classical_key_exchange_downgrade_fails() {
        let p = pair();
        let server = server_config(&p.b, p.trust_b.clone(), PairingState::default()).expect("s");
        let mut client = client_config(&p.a, p.b.id()).expect("c");
        let classical = Arc::new(CryptoProvider {
            kx_groups: vec![aws_lc_rs::kx_group::X25519],
            ..aws_lc_rs::default_provider()
        });
        // Same verifier and identity, only the key exchange differs.
        let verifier = PinnedServerVerifier {
            expected: p.b.id(),
            algorithms: classical.signature_verification_algorithms,
        };
        client = ClientConfig::builder_with_provider(classical)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("v")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_client_auth_cert(vec![p.a.certificate()], p.a.private_key())
            .map(|mut c| {
                c.alpn_protocols = client.alpn_protocols.clone();
                c
            })
            .expect("c");
        assert!(
            handshake(client, server).is_err(),
            "classical-only handshake succeeded"
        );
    }

    #[test]
    fn tls12_downgrade_fails() {
        let p = pair();
        let server = server_config(&p.b, p.trust_b.clone(), PairingState::default()).expect("s");
        let tls12 = Arc::new(aws_lc_rs::default_provider());
        let verifier = PinnedServerVerifier {
            expected: p.b.id(),
            algorithms: tls12.signature_verification_algorithms,
        };
        let mut client = ClientConfig::builder_with_provider(tls12)
            .with_protocol_versions(&[&rustls::version::TLS12])
            .expect("v")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_client_auth_cert(vec![p.a.certificate()], p.a.private_key())
            .expect("c");
        client.alpn_protocols = vec![ALPN.to_vec()];
        assert!(
            handshake(client, server).is_err(),
            "TLS 1.2 handshake succeeded"
        );
    }

    #[test]
    fn wrong_alpn_fails() {
        let p = pair();
        let server = server_config(&p.b, p.trust_b.clone(), PairingState::default()).expect("s");
        let mut client = client_config(&p.a, p.b.id()).expect("c");
        client.alpn_protocols = vec![b"h3".to_vec()];
        assert!(handshake(client, server).is_err());
    }

    #[test]
    fn certificate_names_nothing() {
        let id = DeviceIdentity::generate().expect("id");
        let der = id.certificate();
        for needle in [&b"aitvaras"[..], b"Aitvaras", b"rcgen"] {
            assert!(
                !der.windows(needle.len()).any(|w| w == needle),
                "certificate contains {:?}",
                String::from_utf8_lossy(needle)
            );
        }
    }
}
