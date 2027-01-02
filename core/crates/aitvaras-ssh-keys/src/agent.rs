//! The login key for one sign-in, without a file (D48).
//!
//! `ssh` asks a key agent to sign. This one lives in Aitvaras's own process
//! for one connection. It answers only the `ssh` that Aitvaras started, only
//! for the server of the certificate, and only once.

use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use signature::{Signer, Verifier};
use ssh_encoding::{Decode, Decoder, Encode};
use ssh_key::private::{Ed25519Keypair, PrivateKey};
use ssh_key::public::KeyData;
use ssh_key::{Certificate, PublicKey, Signature};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::KeyError;

/// Far more than a sign-in needs.
const MOST_MESSAGE: usize = 64 * 1024;
/// How long a program may wait until Aitvaras knows which `ssh` is its own.
const KNOWN_WITHIN: Duration = Duration::from_secs(5);

/// A device's login key. It never gives the private half.
pub trait LoginKey: Send + Sync + fmt::Debug {
    fn public(&self) -> PublicKey;
    fn sign(&self, data: &[u8]) -> Result<Signature, KeyError>;
}

/// One that exists only in this process's memory: for a device without secure
/// hardware. A restart makes a new one.
pub struct MemoryKey(PrivateKey);

impl MemoryKey {
    pub fn new() -> Result<Self, KeyError> {
        let mut seed = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *seed).map_err(|_| KeyError::Key)?;
        Ok(MemoryKey(PrivateKey::from(Ed25519Keypair::from_seed(
            &seed,
        ))))
    }
}

impl fmt::Debug for MemoryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryKey")
    }
}

impl LoginKey for MemoryKey {
    fn public(&self) -> PublicKey {
        PublicKey::from(self.0.public_key().key_data().clone())
    }

    fn sign(&self, data: &[u8]) -> Result<Signature, KeyError> {
        self.0.try_sign(data).map_err(|_| KeyError::Key)
    }
}

/// The public half and a signature (DER) of a P-256 key in secure hardware.
pub fn hardware_signature(der: &[u8]) -> Result<Signature, KeyError> {
    let signature = p256::ecdsa::Signature::from_der(der).map_err(|_| KeyError::Key)?;
    Signature::try_from(signature).map_err(|_| KeyError::Key)
}

/// What one sign-in is for.
#[derive(Debug)]
struct Purpose {
    login: Arc<dyn LoginKey>,
    /// The certificate, as `ssh` names it.
    blob: Vec<u8>,
    user: String,
    hosts: Vec<KeyData>,
    used: AtomicBool,
}

/// The agent for one connection. It ends when this is dropped.
#[derive(Debug)]
pub struct Agent {
    socket: PathBuf,
    /// The process it answers.
    only: watch::Sender<Option<i32>>,
    task: tokio::task::JoinHandle<()>,
}

impl Agent {
    /// Listens at `socket`, in a folder that only this user can open. `hosts`
    /// are the host keys the server may show, as `type base64`.
    pub fn open(
        socket: &Path,
        login: Arc<dyn LoginKey>,
        certificate: &Certificate,
        user: &str,
        hosts: &BTreeSet<String>,
    ) -> io::Result<Self> {
        let hosts = hosts
            .iter()
            .filter_map(|host| PublicKey::from_openssh(host).ok())
            .map(|host| host.key_data().clone())
            .collect();
        let purpose = Arc::new(Purpose {
            login,
            blob: certificate.to_bytes().map_err(io::Error::other)?,
            user: user.to_owned(),
            hosts,
            used: AtomicBool::new(false),
        });
        let listener = UnixListener::bind(socket)?;
        let (only, known) = watch::channel(None);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (purpose, known) = (Arc::clone(&purpose), known.clone());
                tokio::spawn(async move {
                    let _ = serve(stream, &purpose, known).await;
                });
            }
        });
        Ok(Agent {
            socket: socket.to_owned(),
            only,
            task,
        })
    }

    /// The `ssh` it may answer. Until this is known it answers nobody.
    pub fn only(&self, process: u32) {
        self.only.send_replace(i32::try_from(process).ok());
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.socket);
    }
}

async fn serve(
    mut stream: UnixStream,
    purpose: &Arc<Purpose>,
    mut known: watch::Receiver<Option<i32>>,
) -> io::Result<()> {
    let caller = stream.peer_cred()?.pid();
    let only = tokio::time::timeout(KNOWN_WITHIN, known.wait_for(Option::is_some)).await;
    let only = only.ok().and_then(Result::ok).and_then(|only| *only);
    if caller.is_none() || caller != only {
        return Ok(());
    }
    let mut session = None;
    loop {
        let length = stream.read_u32().await? as usize;
        if length == 0 || length > MOST_MESSAGE {
            return Ok(());
        }
        let mut message = vec![0; length];
        stream.read_exact(&mut message).await?;
        let (purpose, before) = (Arc::clone(purpose), session.take());
        // Secure hardware takes a moment.
        let (reply, now) = tokio::task::spawn_blocking(move || {
            let mut session = before;
            (purpose.answer(&message, &mut session), session)
        })
        .await
        .map_err(io::Error::other)?;
        session = now;
        let length = u32::try_from(reply.len()).map_err(io::Error::other)?;
        stream.write_u32(length).await?;
        stream.write_all(&reply).await?;
    }
}

// The agent protocol's message numbers (draft-ietf-sshm-ssh-agent).
const FAILURE: u8 = 5;
const SUCCESS: u8 = 6;
const LIST: u8 = 11;
const LISTED: u8 = 12;
const SIGN: u8 = 13;
const SIGNED: u8 = 14;
const EXTENSION: u8 = 27;
const EXTENSION_FAILURE: u8 = 28;
/// A sign-in, in what `ssh` has signed.
const SIGN_IN: u8 = 50;

impl Purpose {
    fn answer(&self, message: &[u8], session: &mut Option<Vec<u8>>) -> Vec<u8> {
        let Some((kind, mut rest)) = message
            .split_first()
            .and_then(|(kind, rest)| Some((*kind, Decoder::from_bytes(rest).ok()?)))
        else {
            return vec![FAILURE];
        };
        let reply = match kind {
            LIST => self.list(),
            SIGN => self.sign(&mut rest, session.as_deref()),
            EXTENSION => match self.bind(&mut rest) {
                Some(id) if session.is_none() => {
                    *session = Some(id);
                    return vec![SUCCESS];
                }
                _ => return vec![EXTENSION_FAILURE],
            },
            _ => None,
        };
        reply.unwrap_or_else(|| vec![FAILURE])
    }

    fn list(&self) -> Option<Vec<u8>> {
        let mut out = vec![LISTED];
        1u32.encode(&mut out).ok()?;
        self.blob.encode(&mut out).ok()?;
        "aitvaras".encode(&mut out).ok()?;
        Some(out)
    }

    /// `ssh` says which server it talks to, with that server's signature over
    /// the session. The session's name, if it is the right server.
    fn bind(&self, rest: &mut Decoder<&[u8]>) -> Option<Vec<u8>> {
        if String::decode(rest).ok()? != "session-bind@openssh.com" {
            return None;
        }
        let host = Vec::<u8>::decode(rest).ok()?;
        let session = Vec::<u8>::decode(rest).ok()?;
        let signature = Vec::<u8>::decode(rest).ok()?;
        let forwarded = u8::decode(rest).ok()?;
        let host = key(&host)?;
        let signature = Signature::try_from(&signature[..]).ok()?;
        let fine = forwarded == 0
            && rest.remaining_len() == 0
            && !session.is_empty()
            && self.hosts.contains(&host)
            && host.verify(&session, &signature).is_ok();
        fine.then_some(session)
    }

    /// Signs only the sign-in with this certificate, as this user, in the
    /// session with the right server, and only once.
    fn sign(&self, rest: &mut Decoder<&[u8]>, session: Option<&[u8]>) -> Option<Vec<u8>> {
        let blob = Vec::<u8>::decode(rest).ok()?;
        let data = Vec::<u8>::decode(rest).ok()?;
        if blob != self.blob || !self.is_sign_in(&data, session?)? {
            return None;
        }
        if self.used.swap(true, Ordering::SeqCst) {
            return None;
        }
        let signature = self.login.sign(&data).ok()?;
        let mut bytes = Vec::new();
        signature.encode(&mut bytes).ok()?;
        let mut out = vec![SIGNED];
        bytes.encode(&mut out).ok()?;
        Some(out)
    }

    fn is_sign_in(&self, data: &[u8], session: &[u8]) -> Option<bool> {
        let data = &mut Decoder::from_bytes(data).ok()?;
        let same = Vec::<u8>::decode(data).ok()? == session
            && u8::decode(data).ok()? == SIGN_IN
            && String::decode(data).ok()? == self.user
            && String::decode(data).ok()? == "ssh-connection";
        let method = String::decode(data).ok()?;
        let signs = u8::decode(data).ok()? == 1;
        let _algorithm = String::decode(data).ok()?;
        let ours = Vec::<u8>::decode(data).ok()? == self.blob;
        let host = match method.as_str() {
            "publickey" => true,
            "publickey-hostbound-v00@openssh.com" => {
                let host = Vec::<u8>::decode(data).ok()?;
                let host = key(&host)?;
                self.hosts.contains(&host)
            }
            _ => false,
        };
        Some(same && signs && ours && host && data.remaining_len() == 0)
    }
}

fn key(bytes: &[u8]) -> Option<KeyData> {
    KeyData::decode(&mut Decoder::from_bytes(bytes).ok()?).ok()
}
