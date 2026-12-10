//! Checking a device's signature on data that other devices relay.

use rustls::pki_types::CertificateDer;

use crate::DeviceId;

/// Whether `signature` over `message` was made by the device `id`, whose
/// certificate is `certificate`. The certificate must be the one `id`
/// names (its SHA-256), and only Ed25519 is accepted.
pub fn verify(certificate: &[u8], id: &DeviceId, message: &[u8], signature: &[u8]) -> bool {
    if DeviceId::from_certificate(certificate) != *id {
        return false;
    }
    let der = CertificateDer::from(certificate);
    let Ok(cert) = webpki::EndEntityCert::try_from(&der) else {
        return false;
    };
    cert.verify_signature(webpki::aws_lc_rs::ED25519, message, signature)
        .is_ok()
}
