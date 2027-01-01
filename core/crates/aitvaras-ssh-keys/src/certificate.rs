//! A yes as an OpenSSH certificate.
//!
//! The device that asks sends a [`Request`]. The device the user is at shows
//! it, builds the certificate itself ([`Draft`]) and has its approval key
//! sign exactly that. The device that asked takes the answer only if every
//! field is what it asked for ([`check`]).

use serde::{Deserialize, Serialize};
use ssh_key::certificate::{Builder, CertType, Certificate};
use ssh_key::public::KeyData;
use ssh_key::{PublicKey, Signature, SigningKey};

use crate::{Approver, KeyError, ServerId, for_server};

/// No certificate is valid for longer.
pub const LONGEST: u64 = 7 * 24 * 60 * 60;
pub const USUAL: u64 = 8 * 60 * 60;
/// How long one for a single command is.
pub const ONE_COMMAND: u64 = 5 * 60;
/// How much the clocks may differ.
pub const CLOCKS: u64 = 5 * 60;
/// The most text of a command, as everywhere for a server.
const MOST_COMMAND: usize = 16 * 1024;

/// What a certificate allows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "allows")]
pub enum Allows {
    /// Signing in for so many seconds.
    Time { seconds: u64 },
    /// This one command and nothing else.
    Command { command: String },
}

/// What a device asks to be approved. It holds no name and no reason: the
/// device that signs looks the server up itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    /// Random; it makes this request that one.
    pub number: u64,
    pub server: ServerId,
    /// The login key that signs in, as `type base64`.
    pub login: String,
    pub allows: Allows,
}

impl Request {
    pub fn new(server: ServerId, login: &PublicKey, allows: Allows) -> Result<Self, KeyError> {
        let request = Request {
            number: getrandom::u64().map_err(|_| KeyError::Key)?,
            server,
            login: PublicKey::from(login.key_data().clone())
                .to_openssh()
                .map_err(|_| KeyError::Key)?,
            allows,
        };
        request.lasts()?;
        Ok(request)
    }

    /// How long its certificate is valid, if it may be at all.
    pub fn lasts(&self) -> Result<u64, KeyError> {
        match &self.allows {
            Allows::Time { seconds } if (60..=LONGEST).contains(seconds) => Ok(*seconds),
            Allows::Time { .. } => Err(KeyError::Mismatch),
            Allows::Command { command } => {
                let fine = !command.trim().is_empty()
                    && command.len() <= MOST_COMMAND
                    && !command.contains('\0');
                fine.then_some(ONE_COMMAND).ok_or(KeyError::Command)
            }
        }
    }

    fn login(&self) -> Result<KeyData, KeyError> {
        let key = PublicKey::from_openssh(&self.login).map_err(|_| KeyError::Key)?;
        Ok(key.key_data().clone())
    }

    /// What the server's log names it by. Nothing about the chat.
    fn label(&self) -> String {
        format!("aitvaras-{:016x}", self.number)
    }
}

/// A certificate still to be signed.
#[derive(Clone, Debug)]
pub struct Draft {
    request: Request,
    approver: Approver,
    nonce: [u8; 32],
    now: u64,
}

/// Stands for the secure hardware: it signed, or it still has to.
struct Hardware<'a> {
    approver: &'a Approver,
    signature: Option<Signature>,
    message: std::cell::RefCell<Vec<u8>>,
}

impl SigningKey for Hardware<'_> {
    fn public_key(&self) -> KeyData {
        self.approver.key().clone()
    }
}

impl signature::Signer<Signature> for Hardware<'_> {
    fn try_sign(&self, message: &[u8]) -> Result<Signature, signature::Error> {
        *self.message.borrow_mut() = message.to_vec();
        self.signature.clone().ok_or_else(signature::Error::new)
    }
}

impl Draft {
    /// `now` in seconds since 1970.
    pub fn new(request: Request, approver: Approver, now: u64) -> Result<Self, KeyError> {
        request.lasts()?;
        request.login()?;
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| KeyError::Key)?;
        Ok(Draft {
            request,
            approver,
            nonce,
            now,
        })
    }

    fn builder(&self) -> Result<Builder, KeyError> {
        let request = &self.request;
        let build = || -> ssh_key::Result<Builder> {
            let login = PublicKey::from_openssh(&request.login)?;
            let lasts = request.lasts().unwrap_or(0);
            let (from, until) = (
                self.now.saturating_sub(CLOCKS),
                self.now.saturating_add(lasts),
            );
            let mut builder = Builder::new(self.nonce, login.key_data().clone(), from, until)?;
            builder
                .serial(request.number)?
                .key_id(request.label())?
                .cert_type(CertType::User)?
                .valid_principal(request.server.as_str())?;
            if let Allows::Command { command } = &request.allows {
                builder.critical_option("force-command", for_server(command))?;
            }
            Ok(builder)
        };
        build().map_err(|_| KeyError::Key)
    }

    /// The bytes the approval key signs, with SHA-256 inside the hardware.
    pub fn to_sign(&self) -> Result<Vec<u8>, KeyError> {
        let hardware = Hardware {
            approver: &self.approver,
            signature: None,
            message: Default::default(),
        };
        // It ends where the signature would come.
        let _ = self.builder()?.sign(&hardware);
        let message = hardware.message.into_inner();
        (!message.is_empty())
            .then_some(message)
            .ok_or(KeyError::Key)
    }

    /// The certificate with the hardware's signature (DER), checked.
    pub fn finish(self, der: &[u8]) -> Result<String, KeyError> {
        let signed = p256::ecdsa::Signature::from_der(der).map_err(|_| KeyError::Signer)?;
        let signature = Signature::try_from(signed).map_err(|_| KeyError::Signer)?;
        let hardware = Hardware {
            approver: &self.approver,
            signature: Some(signature),
            message: Default::default(),
        };
        let certificate = (self.builder()?.sign(&hardware)).map_err(|_| KeyError::Signer)?;
        certificate
            .verify_signature()
            .map_err(|_| KeyError::Signer)?;
        certificate.to_openssh().map_err(|_| KeyError::Key)
    }
}

/// One that [`check`] took before.
pub fn read(text: &str) -> Result<Certificate, KeyError> {
    Certificate::from_openssh(text).map_err(|_| KeyError::Mismatch)
}

/// A certificate that is what was asked for.
#[derive(Clone, Debug)]
pub struct Checked {
    pub certificate: Certificate,
    /// When it ends, in seconds since 1970.
    pub ends: u64,
    /// Who signed it.
    pub approver: Approver,
}

/// Whether `text` is the answer to `request`, signed by one of `approvers`.
/// Whatever it holds beyond that makes it none.
pub fn check(
    text: &str,
    request: &Request,
    approvers: &[Approver],
    now: u64,
) -> Result<Checked, KeyError> {
    let certificate = Certificate::from_openssh(text).map_err(|_| KeyError::Mismatch)?;
    let approver = approvers
        .iter()
        .find(|approver| approver.key() == certificate.signature_key())
        .ok_or(KeyError::Signer)?;
    certificate
        .verify_signature()
        .map_err(|_| KeyError::Signer)?;
    // Built again from the request with the answer's own random part, time and
    // signature: a difference anywhere in it makes other bytes.
    let (from, until) = (certificate.valid_after(), certificate.valid_before());
    let again = Draft {
        nonce: (certificate.nonce().try_into()).map_err(|_| KeyError::Mismatch)?,
        now: from.checked_add(CLOCKS).ok_or(KeyError::Mismatch)?,
        request: request.clone(),
        approver: approver.clone(),
    };
    let hardware = Hardware {
        approver,
        signature: Some(certificate.signature().clone()),
        message: Default::default(),
    };
    let again = (again.builder()?.sign(&hardware)).map_err(|_| KeyError::Mismatch)?;
    let (Ok(got), Ok(wanted)) = (certificate.to_bytes(), again.to_bytes()) else {
        return Err(KeyError::Mismatch);
    };
    if got != wanted {
        return Err(KeyError::Mismatch);
    }
    if now.abs_diff(from + CLOCKS) > CLOCKS {
        return Err(KeyError::Clock);
    }
    Ok(Checked {
        ends: until,
        approver: approver.clone(),
        certificate,
    })
}
