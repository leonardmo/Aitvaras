//! Signing in to the user's HTTP MCP servers in the browser (#123).
//!
//! The gateway is the OAuth client, once per server and device: every chat,
//! agent and project folder uses the same sign-in, and no CLI ever sees a
//! token. Discovery, registration, PKCE, the resource indicator and the
//! refresh come from `rmcp`; this module decides what it may be used with
//! ([`check_metadata`]), takes the browser's answer ([`SignIns::begin`]) and
//! keeps the tokens in the OS secret store ([`Account`]).
//!
//! Everything a server or its sign-in service says is outside text (D19):
//! errors shown to the user or an agent are our own words, never theirs.

use std::collections::HashMap;
use std::fmt;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aitvaras_model::{McpServerDefinition, McpTransport};
use aitvaras_store::mcp::McpServerRecord;
use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::FuturesUnordered;
use reqwest::Url;
use rmcp::transport::auth::{
    AuthError, AuthorizationManager, AuthorizationMetadata, CredentialRefreshGuard,
    CredentialStore, InMemoryCredentialStore, OAuthAddressPolicy, OAuthClientConfig,
    StoredCredentials,
};
use rmcp::transport::streamable_http_client::{
    AuthRequiredError, InsufficientScopeError, StreamableHttpError,
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::secrets::McpSecrets;
use crate::upstream::UpstreamError;

/// How long a sign-in waits for the browser.
pub const WINDOW: Duration = Duration::from_secs(600);
/// How long finding the sign-in service and registering with it may take.
const PREPARE: Duration = Duration::from_secs(45);
/// How long one browser request may take to arrive.
const REQUEST: Duration = Duration::from_secs(5);
const MAX_REQUEST: usize = 16 * 1024;
/// Browser connections read at the same time; more are closed.
const MAX_OPEN: usize = 32;
const CALLBACK: &str = "/callback";
/// The secret's name. A setting can't have it (`:`): `validate` refuses it,
/// and so does the start of a server, for a definition from another device.
pub(crate) const SECRET: &str = "oauth:session";
/// How the user sees this app on the sign-in page.
const CLIENT_NAME: &str = "Aitvaras";

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SignInError {
    /// The server has no browser sign-in Aitvaras can use, so it takes a key
    /// or nothing.
    #[error("this server has no browser sign-in Aitvaras can use")]
    Unsupported,
    #[error("this server's sign-in isn't safe to use: {0}")]
    Unsafe(&'static str),
    #[error("the server's sign-in service didn't answer as expected")]
    Unreachable,
    #[error(
        "this device's saved keys aren't open yet: open Add device in Settings and choose Try Again"
    )]
    Locked,
    #[error("the sign-in couldn't be saved in this device's secret store")]
    NotSaved,
    #[error("the sign-in was declined on the sign-in page")]
    Declined,
    #[error("nobody signed in within ten minutes")]
    Expired,
    #[error("the sign-in was cancelled")]
    Cancelled,
}

/// Whether a server has a sign-in in the browser that Aitvaras can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInOffer {
    Yes,
    No,
    /// It can't be reached, or didn't say.
    Unknown,
}

/// A started sign-in. Nothing opens by itself: the app opens `url` when the
/// user taps, next to `host` in large type (agents.md, "Signing in").
#[derive(Clone, PartialEq, Eq)]
pub struct Prompt {
    pub id: Uuid,
    pub url: String,
    pub host: String,
}

impl fmt::Debug for Prompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The URL carries the sign-in's `state`.
        f.debug_struct("Prompt")
            .field("id", &self.id)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// Where a server's sign-in stands on this device, as far as this run knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInState {
    /// The server refused a request without a (valid) sign-in. `again`: it
    /// had one before.
    Needed {
        again: bool,
    },
    Waiting(Prompt),
    Failed(SignInError),
    SignedIn,
}

/// Whether the gateway may sign in to this server: HTTPS, or a server on
/// this device, and no `Authorization` header of its own.
pub fn can_sign_in(definition: &McpServerDefinition) -> bool {
    let McpTransport::Http { url, headers } = &definition.transport else {
        return false;
    };
    let own_header = headers
        .iter()
        .any(|header| header.name.trim().eq_ignore_ascii_case("authorization"));
    !own_header && Url::parse(url).is_ok_and(|url| private_enough(&url, is_loopback(&url)))
}

fn is_loopback(url: &Url) -> bool {
    match url.host_str() {
        Some("localhost") => true,
        Some(host) => host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

/// HTTPS, or anything on this device when the server itself is on it.
fn private_enough(url: &Url, server_is_here: bool) -> bool {
    url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && (url.scheme() == "https"
            || (url.scheme() == "http" && server_is_here && is_loopback(url)))
}

/// What the metadata must say before anything is sent anywhere or shown.
/// `rmcp` has already matched the issuer with where the metadata came from.
fn check_metadata(server: &Url, metadata: &AuthorizationMetadata) -> Result<(), SignInError> {
    let here = is_loopback(server);
    let policy = OAuthAddressPolicy::new(server);
    let endpoint = |text: &str| -> Result<Url, SignInError> {
        let url = Url::parse(text)
            .map_err(|_| SignInError::Unsafe("it names an address that isn't valid"))?;
        if !private_enough(&url, here) {
            return Err(SignInError::Unsafe("it names an address without HTTPS"));
        }
        if !policy.allows_url(&url) || (is_loopback(&url) && !here) {
            return Err(SignInError::Unsafe(
                "it names an address in a private network",
            ));
        }
        if url.fragment().is_some() {
            return Err(SignInError::Unsafe("it names an address that isn't valid"));
        }
        Ok(url)
    };
    let page = endpoint(&metadata.authorization_endpoint)?;
    // Would shadow the ones the request sets.
    if page.query_pairs().any(|(name, _)| {
        matches!(
            name.as_ref(),
            "state"
                | "redirect_uri"
                | "client_id"
                | "code_challenge"
                | "code_challenge_method"
                | "response_type"
                | "response_mode"
                | "resource"
                | "scope"
        )
    }) {
        return Err(SignInError::Unsafe(
            "its sign-in page's address sets reserved fields",
        ));
    }
    endpoint(&metadata.token_endpoint)?;
    if let Some(registration) = &metadata.registration_endpoint {
        endpoint(registration)?;
    }
    // The MCP specification: without this field the service doesn't support
    // PKCE, and a client must not go on.
    if !metadata
        .code_challenge_methods_supported
        .as_ref()
        .is_some_and(|methods| methods.iter().any(|method| method == "S256"))
    {
        return Err(SignInError::Unsafe(
            "its sign-in service doesn't support PKCE",
        ));
    }
    Ok(())
}

/// Finds the server's sign-in service and checks it.
async fn discover(
    manager: &AuthorizationManager,
    url: &Url,
    challenge: Option<&str>,
) -> Result<AuthorizationMetadata, SignInError> {
    let found = manager
        .resolve_metadata_from_challenge(challenge)
        .await
        .map_err(|error| match error {
            AuthError::AuthorizationServerMismatch { .. }
            | AuthError::AuthorizationServerMissingIssuer { .. }
            | AuthError::ProtectedResourceMetadataInvalid { .. } => {
                SignInError::Unsafe("its sign-in service doesn't match what the server names")
            }
            _ => SignInError::Unreachable,
        })?;
    // Endpoints nobody published are a guess, not a sign-in.
    if !found.source.is_discovered() {
        return Err(SignInError::Unsupported);
    }
    check_metadata(url, &found.metadata)?;
    Ok(found.metadata)
}

async fn new_manager(url: &Url) -> Result<AuthorizationManager, SignInError> {
    AuthorizationManager::new(url.clone())
        .await
        .map_err(|_| SignInError::Unreachable)
}

/// One sign-in as the secret store keeps it.
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    /// This sign-in, not the account: a new one starts the server again.
    id: Uuid,
    /// The server it was made for. A definition that names another address
    /// never gets these tokens.
    url: String,
    /// Some services give one even to an app that asked for none.
    client_secret: Option<String>,
    /// The challenge its service was found with: some servers name it only
    /// there.
    #[serde(default)]
    challenge: Option<String>,
    credentials: StoredCredentials,
}

impl Saved {
    fn secrets(&self) -> Vec<Zeroizing<String>> {
        let tokens = self
            .credentials
            .token_response
            .as_ref()
            .and_then(|tokens| serde_json::to_value(tokens).ok());
        let token = |name: &str| {
            tokens
                .as_ref()
                .and_then(|tokens| tokens.get(name))
                .and_then(|value| value.as_str())
                .map(str::to_owned)
        };
        [
            token("access_token"),
            token("refresh_token"),
            token("id_token"),
            self.client_secret.clone(),
        ]
        .into_iter()
        .flatten()
        .filter(|secret| !secret.is_empty())
        .map(Zeroizing::new)
        .collect()
    }
}

/// One server's sign-in on this device, shared by everything that uses it.
pub(crate) struct Account {
    server: Uuid,
    secrets: Arc<dyn McpSecrets>,
    /// `None`: not read from the secret store yet.
    saved: Mutex<Option<Option<Saved>>>,
    /// Held across a refresh and its save, and while a new sign-in is saved:
    /// services that rotate refresh tokens end a sign-in whose old token
    /// comes twice.
    refreshing: Arc<tokio::sync::Mutex<()>>,
    /// Held while one request renews the tokens, so the others that wait for
    /// new ones find them. Taken before `refreshing`.
    renewing: tokio::sync::Mutex<()>,
    /// What the server last said it wants (`WWW-Authenticate`).
    challenge: Mutex<Option<String>>,
    /// The sign-in that works, but grants less than the server wants.
    too_little: Mutex<Option<Uuid>>,
    /// The address that refused a call on a running connection. Some servers
    /// let anyone connect and list their tools.
    refused_call: Mutex<Option<String>>,
    /// The address whose sign-in service refused this app.
    refused_app: Mutex<Option<String>>,
}

impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Account")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Account {
    /// `Err`: the store is locked, so whether there is one isn't known.
    fn load(&self) -> Result<Option<Saved>, SignInError> {
        let mut saved = lock(&self.saved);
        if saved.is_none() {
            let text = self.secrets.get(self.server, SECRET);
            if text.is_none() && self.secrets.locked() {
                return Err(SignInError::Locked);
            }
            // Nothing isn't remembered: a store that refused to answer looks
            // the same.
            *saved = text
                .and_then(|text| serde_json::from_str(&text).ok())
                .map(Some);
        }
        Ok(saved.clone().flatten())
    }

    fn known(&self) -> Option<Saved> {
        self.load().ok().flatten()
    }

    fn for_url(&self, url: &str) -> Option<Saved> {
        self.known().filter(|saved| saved.url == url)
    }

    /// Writes `new` if `still` agrees with what is there at that moment. The
    /// check and the write are one step, on a thread that runs to its end
    /// even when the caller is dropped, so a sign-in the user cancelled or
    /// removed meanwhile can't come back.
    async fn replace(
        self: &Arc<Self>,
        new: Option<Saved>,
        still: impl FnOnce(Option<&Saved>) -> bool + Send + 'static,
    ) -> Result<(), SignInError> {
        let text = Zeroizing::new(match &new {
            Some(new) => serde_json::to_string(new).map_err(|_| SignInError::NotSaved)?,
            // The app's stores can't delete, so nothing is what's left.
            None => String::new(),
        });
        let account = self.clone();
        // The Mac's Keychain can take a moment.
        tokio::task::spawn_blocking(move || {
            account.load()?;
            let mut saved = lock(&account.saved);
            if !still(saved.as_ref().and_then(Option::as_ref)) {
                return Err(SignInError::Cancelled);
            }
            account
                .secrets
                .save(account.server, SECRET, &text)
                .map_err(|_| {
                    if account.secrets.locked() {
                        SignInError::Locked
                    } else {
                        SignInError::NotSaved
                    }
                })?;
            *saved = Some(new);
            Ok(())
        })
        .await
        .map_err(|_| SignInError::NotSaved)?
    }

    /// The sign-in's id for `url`: what a running server connection is
    /// compared with.
    pub(crate) fn session(&self, url: &str) -> Option<Uuid> {
        self.for_url(url).map(|saved| saved.id)
    }

    /// The current tokens, to hide them where a server sends one back.
    pub(crate) fn tokens(&self) -> Vec<Zeroizing<String>> {
        self.known()
            .map(|saved| saved.secrets())
            .unwrap_or_default()
    }

    pub(crate) async fn renewing(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.renewing.lock().await
    }

    /// The `rmcp` client side for this sign-in, or `None` without one.
    pub(crate) async fn manager(
        self: &Arc<Self>,
        url: &str,
    ) -> Result<Option<AuthorizationManager>, SignInError> {
        let Some(saved) = self.for_url(url) else {
            return Ok(None);
        };
        let parsed = Url::parse(url).map_err(|_| SignInError::Unreachable)?;
        let mut manager = new_manager(&parsed).await?;
        let metadata = discover(&manager, &parsed, saved.challenge.as_deref()).await?;
        manager.set_metadata(metadata);
        manager.set_credential_store(Tokens {
            account: self.clone(),
            session: saved.id,
        });
        // False when the server now names another sign-in service: its tokens
        // are for the old one.
        let kept = manager
            .initialize_from_store()
            .await
            .map_err(|_| SignInError::Unreachable)?;
        if !kept {
            return Ok(None);
        }
        if let Some(secret) = saved.client_secret {
            manager
                .configure_client(
                    OAuthClientConfig::new(saved.credentials.client_id, url)
                        .with_client_secret(secret),
                )
                .map_err(|_| SignInError::Unreachable)?;
        }
        Ok(Some(manager))
    }
}

/// [`Account`] as `rmcp` reads and refreshes it. Bound to one sign-in: a
/// refresh that began before the user signed in again must not overwrite the
/// new one.
struct Tokens {
    account: Arc<Account>,
    session: Uuid,
}

impl Tokens {
    fn current(&self) -> Option<Saved> {
        self.account
            .known()
            .filter(|saved| saved.id == self.session)
    }

    async fn drop_tokens(&self) -> Result<(), AuthError> {
        if self.current().is_none() {
            return Ok(());
        }
        let session = self.session;
        self.account
            .replace(None, move |now| now.is_some_and(|now| now.id == session))
            .await
            .map_err(store_error)
    }
}

fn store_error(error: SignInError) -> AuthError {
    AuthError::CredentialStoreError(error.to_string())
}

#[async_trait]
impl CredentialStore for Tokens {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        Ok(self.current().map(|saved| saved.credentials))
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let Some(saved) = self.current() else {
            return Err(store_error(SignInError::Cancelled));
        };
        let new = Saved {
            credentials,
            ..saved
        };
        let session = self.session;
        self.account
            .replace(Some(new), move |now| {
                now.is_some_and(|now| now.id == session)
            })
            .await
            .map_err(store_error)
    }

    async fn clear(&self) -> Result<(), AuthError> {
        self.drop_tokens().await
    }

    async fn on_refresh_token_rejected(&self, _: &StoredCredentials) -> Result<(), AuthError> {
        self.drop_tokens().await
    }

    async fn acquire_refresh_guard(&self) -> Result<Option<CredentialRefreshGuard>, AuthError> {
        let guard = self.account.refreshing.clone().lock_owned().await;
        Ok(Some(CredentialRefreshGuard::new(guard)))
    }
}

/// A server's refusal that a sign-in answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Wanted {
    /// What the server said it wants (`WWW-Authenticate`).
    challenge: Option<String>,
    /// The sign-in works; it only grants too little for this request.
    pub(crate) more: bool,
}

/// Whether `error` says the server wants a sign-in.
pub(crate) fn wants_sign_in(error: &(dyn std::error::Error + 'static)) -> Option<Wanted> {
    let wanted = |challenge, more| Some(Wanted { challenge, more });
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(needed) = error.downcast_ref::<AuthRequiredError>() {
            return wanted(Some(needed.www_authenticate_header.clone()), false);
        }
        if let Some(needed) = error.downcast_ref::<InsufficientScopeError>() {
            return wanted(Some(needed.www_authenticate_header.clone()), true);
        }
        if refused(error) == Some(401) {
            return wanted(None, false);
        }
        match error.downcast_ref::<AuthError>() {
            Some(AuthError::AuthorizationRequired) => return wanted(None, false),
            // The service no longer knows this app: only a new sign-in, which
            // registers it again, helps.
            Some(AuthError::TokenRefreshFailed(reason))
                if reason.contains("invalid_client") || reason.contains("unauthorized_client") =>
            {
                return wanted(None, false);
            }
            _ => {}
        }
        next = error.source();
    }
    None
}

/// The status of a refusal that doesn't say what the server wants (no
/// `WWW-Authenticate`).
pub(crate) fn refused(error: &(dyn std::error::Error + 'static)) -> Option<u16> {
    status(error).filter(|status| matches!(status, 401 | 403))
}

/// The HTTP status `error` stands for. `rmcp` has most of them only as text,
/// which it writes itself.
pub(crate) fn status(error: &(dyn std::error::Error + 'static)) -> Option<u16> {
    match error.downcast_ref::<StreamableHttpError<reqwest::Error>>()? {
        StreamableHttpError::HttpStatus(error) => Some(error.status),
        StreamableHttpError::SessionExpired => Some(404),
        StreamableHttpError::UnexpectedServerResponse(text) => {
            text.strip_prefix("HTTP ")?.get(..3)?.parse().ok()
        }
        _ => None,
    }
}

struct Flow {
    id: Uuid,
    stop: CancellationToken,
}

/// Every server's sign-in on this device.
pub(crate) struct SignIns {
    secrets: Arc<dyn McpSecrets>,
    accounts: Mutex<HashMap<Uuid, Arc<Account>>>,
    /// The browser windows waited for, one per server.
    flows: Mutex<HashMap<Uuid, Flow>>,
    states: watch::Sender<HashMap<Uuid, SignInState>>,
    window: Duration,
}

impl SignIns {
    pub(crate) fn new(secrets: Arc<dyn McpSecrets>, window: Duration) -> Arc<Self> {
        Arc::new(Self {
            secrets,
            accounts: Mutex::default(),
            flows: Mutex::default(),
            states: watch::Sender::default(),
            window,
        })
    }

    pub(crate) fn watch(&self) -> watch::Receiver<HashMap<Uuid, SignInState>> {
        self.states.subscribe()
    }

    /// The account of a server that may have one.
    pub(crate) fn account(&self, record: &McpServerRecord) -> Option<Arc<Account>> {
        can_sign_in(&record.definition).then(|| self.account_of(record.id))
    }

    fn account_of(&self, server: Uuid) -> Arc<Account> {
        lock(&self.accounts)
            .entry(server)
            .or_insert_with(|| {
                Arc::new(Account {
                    server,
                    secrets: self.secrets.clone(),
                    saved: Mutex::new(None),
                    refreshing: Arc::default(),
                    renewing: tokio::sync::Mutex::new(()),
                    challenge: Mutex::new(None),
                    too_little: Mutex::new(None),
                    refused_call: Mutex::new(None),
                    refused_app: Mutex::new(None),
                })
            })
            .clone()
    }

    fn set(&self, server: Uuid, state: SignInState) {
        self.states.send_if_modified(|states| {
            if states.get(&server) == Some(&state) {
                return false;
            }
            states.insert(server, state);
            true
        });
    }

    /// The server refused a request for want of a sign-in. Returns what the
    /// agent hears. `used` is the sign-in the request's connection began
    /// with.
    pub(crate) fn needed(
        &self,
        server: Uuid,
        url: &str,
        used: Option<Uuid>,
        wanted: Wanted,
    ) -> UpstreamError {
        let account = self.account_of(server);
        // It may have one that can't be read yet.
        let Ok(saved) = account.load() else {
            return UpstreamError::SecretsLocked;
        };
        // The user signed in again meanwhile: this says nothing about that.
        if let Some(now) = account.session(url)
            && used != Some(now)
        {
            return UpstreamError::Renewed;
        }
        if wanted.challenge.is_some() {
            *lock(&account.challenge) = wanted.challenge;
        }
        if wanted.more {
            *lock(&account.too_little) = saved.as_ref().map(|saved| saved.id);
        }
        // A browser window that's open stays: it's the answer to this.
        if !lock(&self.flows).contains_key(&server) {
            let before = self.states.borrow().get(&server).cloned();
            let again = saved.is_some()
                || matches!(
                    before,
                    Some(SignInState::SignedIn | SignInState::Needed { again: true })
                );
            self.set(server, SignInState::Needed { again });
        }
        UpstreamError::SignIn
    }

    /// A call was refused, so connecting without a sign-in proves nothing.
    pub(crate) fn call_refused(&self, server: Uuid, url: &str) {
        *lock(&self.account_of(server).refused_call) = Some(url.to_owned());
    }

    /// The server connected without a sign-in.
    pub(crate) fn connected_without(&self, server: Uuid, url: &str) {
        if lock(&self.account_of(server).refused_call).as_deref() != Some(url) {
            self.not_needed(server);
        }
    }

    /// The server has a key, or works without a sign-in: whatever it said
    /// about one before no longer counts.
    pub(crate) fn not_needed(&self, server: Uuid) {
        if !lock(&self.flows).contains_key(&server) {
            self.states
                .send_if_modified(|states| states.remove(&server).is_some());
        }
    }

    pub(crate) fn connected(&self, server: Uuid) {
        let account = self.account_of(server);
        // Another connection with a sign-in that grants too little changes
        // nothing: the user still has to sign in again.
        *lock(&account.refused_call) = None;
        let too_little = *lock(&account.too_little);
        let still = too_little.is_some() && too_little == account.known().map(|saved| saved.id);
        if !still && !lock(&self.flows).contains_key(&server) {
            self.set(server, SignInState::SignedIn);
        }
    }

    /// Whether this device keeps a sign-in to the server.
    pub(crate) fn has_saved(&self, record: &McpServerRecord) -> bool {
        let McpTransport::Http { url, .. } = &record.definition.transport else {
            return false;
        };
        self.account(record)
            .is_some_and(|account| account.for_url(url).is_some())
    }

    /// Whether a sign-in was tried at this address and its service takes no
    /// app like this one, which only trying says.
    pub(crate) fn refused_app(&self, record: &McpServerRecord) -> bool {
        let McpTransport::Http { url, .. } = &record.definition.transport else {
            return false;
        };
        self.account(record)
            .is_some_and(|account| lock(&account.refused_app).as_ref() == Some(url))
    }

    /// Whether the server names a sign-in in the browser. Starts none.
    pub(crate) async fn offer(&self, record: &McpServerRecord) -> SignInOffer {
        let (Some(account), McpTransport::Http { url, .. }) =
            (self.account(record), &record.definition.transport)
        else {
            return SignInOffer::No;
        };
        let challenge = lock(&account.challenge).clone();
        let Ok(url) = Url::parse(url) else {
            return SignInOffer::No;
        };
        let Ok(manager) = new_manager(&url).await else {
            return SignInOffer::Unknown;
        };
        match discover(&manager, &url, challenge.as_deref()).await {
            // Without registration this app can't use it (`prepare`).
            Ok(metadata) if metadata.registration_endpoint.is_none() => SignInOffer::No,
            Ok(_) => SignInOffer::Yes,
            // The server says that it has one, but nothing usable is there now.
            Err(SignInError::Unsupported)
                if challenge.is_some_and(|text| {
                    text.to_ascii_lowercase().contains("resource_metadata")
                }) =>
            {
                SignInOffer::Unknown
            }
            Err(SignInError::Unsupported | SignInError::Unsafe(_)) => SignInOffer::No,
            Err(_) => SignInOffer::Unknown,
        }
    }

    /// Starts a sign-in: finds the service, registers this app there and
    /// listens for the browser. A new one replaces the server's last one.
    pub(crate) async fn begin(
        self: &Arc<Self>,
        record: &McpServerRecord,
    ) -> Result<Prompt, SignInError> {
        let (Some(account), McpTransport::Http { url, .. }) =
            (self.account(record), &record.definition.transport)
        else {
            self.set(record.id, SignInState::Failed(SignInError::Unsupported));
            return Err(SignInError::Unsupported);
        };
        // Before the user signs in for nothing.
        if self.secrets.locked() {
            return Err(SignInError::Locked);
        }
        let id = Uuid::new_v4();
        let stop = CancellationToken::new();
        self.start_flow(record.id, id, &stop);
        let prepared = tokio::select! {
            () = stop.cancelled() => Err(SignInError::Cancelled),
            prepared = tokio::time::timeout(PREPARE, prepare(url, &account, &stop)) => {
                prepared.unwrap_or(Err(SignInError::Unreachable))
            }
        };
        let waiting = match prepared {
            Ok(waiting) => waiting,
            Err(error) => {
                self.end_flow(record.id, id, SignInState::Failed(error.clone()));
                return Err(error);
            }
        };
        let prompt = Prompt {
            id,
            url: waiting.page.to_string(),
            host: host(&waiting.page),
        };
        let server = record.id;
        // Only while this is still the server's sign-in.
        if !self.is_open(server, id) {
            return Err(SignInError::Cancelled);
        }
        self.set(server, SignInState::Waiting(prompt.clone()));
        let (sign_ins, window) = (self.clone(), self.window);
        tokio::spawn(async move {
            let done = tokio::select! {
                () = stop.cancelled() => Err(SignInError::Cancelled),
                done = tokio::time::timeout(window, waiting.finish()) => {
                    done.unwrap_or(Err(SignInError::Expired))
                }
            };
            sign_ins.end_flow(
                server,
                id,
                match done {
                    Ok(()) => SignInState::SignedIn,
                    Err(error) => SignInState::Failed(error),
                },
            );
        });
        Ok(prompt)
    }

    fn start_flow(&self, server: Uuid, id: Uuid, stop: &CancellationToken) {
        let flow = Flow {
            id,
            stop: stop.clone(),
        };
        if let Some(old) = lock(&self.flows).insert(server, flow) {
            old.stop.cancel();
        }
    }

    fn is_open(&self, server: Uuid, id: Uuid) -> bool {
        lock(&self.flows)
            .get(&server)
            .is_some_and(|flow| flow.id == id)
    }

    /// Ends the flow `id` unless another one has taken its place.
    fn end_flow(&self, server: Uuid, id: Uuid, state: SignInState) {
        {
            let mut flows = lock(&self.flows);
            if flows.get(&server).is_none_or(|flow| flow.id != id) {
                return;
            }
            flows.remove(&server);
        }
        self.set(server, state);
    }

    /// Ends the sign-in the user is no longer waiting for.
    pub(crate) fn cancel(&self, server: Uuid) {
        let flow = lock(&self.flows).remove(&server);
        if let Some(flow) = flow {
            flow.stop.cancel();
            self.set(server, SignInState::Failed(SignInError::Cancelled));
        }
    }

    /// Forgets the server's tokens, its open sign-in included. While the
    /// secret store is locked it can't, and says so.
    pub(crate) async fn forget(&self, server: Uuid) -> Result<(), SignInError> {
        let flow = lock(&self.flows).remove(&server);
        if let Some(flow) = &flow {
            flow.stop.cancel();
        }
        let account = self.account_of(server);
        let result = {
            let _guard = account.refreshing.clone().lock_owned().await;
            match account.load() {
                Ok(Some(_)) => account.replace(None, |_| true).await,
                // Nothing is written where nothing was kept.
                Ok(None) => Ok(()),
                Err(error) => Err(error),
            }
        };
        match &result {
            Ok(()) => {
                self.states
                    .send_if_modified(|states| states.remove(&server).is_some());
            }
            // Its browser page leads nowhere now.
            Err(error) if flow.is_some() => {
                self.set(server, SignInState::Failed(error.clone()));
            }
            Err(_) => {}
        }
        result
    }

    pub(crate) fn stop(&self) {
        for flow in lock(&self.flows).values() {
            flow.stop.cancel();
        }
    }
}

/// The host as the card shows it; a name in another script stays in its
/// `xn--` form, so a look-alike stands out.
fn host(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// A sign-in that waits for the browser.
struct WaitingForBrowser {
    listener: TcpListener,
    /// `127.0.0.1:<port>`, which every real callback names.
    authority: String,
    state: Zeroizing<String>,
    page: Url,
    manager: AuthorizationManager,
    /// Where `rmcp` puts the new tokens before they're saved.
    fresh: InMemoryCredentialStore,
    client_secret: Option<String>,
    challenge: Option<String>,
    url: String,
    account: Arc<Account>,
    stop: CancellationToken,
}

async fn prepare(
    url: &str,
    account: &Arc<Account>,
    stop: &CancellationToken,
) -> Result<WaitingForBrowser, SignInError> {
    let server = Url::parse(url).map_err(|_| SignInError::Unreachable)?;
    let saved = account.for_url(url);
    let mut challenge = lock(&account.challenge).clone();
    let mut manager = new_manager(&server).await?;
    let mut scopes = Vec::new();
    let metadata = match discover(&manager, &server, challenge.as_deref()).await {
        // The last refusal doesn't say where the service is, or there was
        // none since the app started: the one it was found with does.
        Err(SignInError::Unsupported | SignInError::Unreachable)
            if let Some(before) = saved.as_ref().and_then(|saved| saved.challenge.clone()) =>
        {
            scopes = manager.select_initial_scopes(&[]).await;
            let found = discover(&manager, &server, Some(&before)).await?;
            challenge = Some(before);
            found
        }
        found => found?,
    };
    if metadata.registration_endpoint.is_none() {
        return Err(SignInError::Unsupported);
    }
    manager.set_metadata(metadata);
    let fresh = InMemoryCredentialStore::new();
    manager.set_credential_store(fresh.clone());

    // What it had, plus what the server asks for now.
    let found = manager.select_initial_scopes(&[]).await;
    let granted = saved.map(|saved| saved.credentials.granted_scopes);
    for scope in found.into_iter().chain(granted.unwrap_or_default()) {
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    let scopes: Vec<&str> = scopes.iter().map(String::as_str).collect();

    // The address instead of `localhost`, which another program could answer
    // on ::1 (RFC 8252, 8.3). Each sign-in has a port of its own.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| SignInError::Unreachable)?;
    let port = listener
        .local_addr()
        .map_err(|_| SignInError::Unreachable)?
        .port();
    let authority = format!("127.0.0.1:{port}");
    let client = manager
        .register_client(
            CLIENT_NAME,
            &format!("http://{authority}{CALLBACK}"),
            &scopes,
        )
        .await
        .map_err(|error| match error {
            // Only a clear answer says that apps can't register there: a busy
            // service (408, 429) takes them later.
            AuthError::RegistrationFailed(reason)
                if reason.starts_with("HTTP 4")
                    && !["HTTP 408", "HTTP 429"]
                        .iter()
                        .any(|busy| reason.starts_with(busy)) =>
            {
                *lock(&account.refused_app) = Some(url.to_owned());
                SignInError::Unsupported
            }
            _ => SignInError::Unreachable,
        })?;
    let page = manager
        .get_authorization_url(&scopes)
        .await
        .map_err(|_| SignInError::Unreachable)?;
    let page = Url::parse(&page).map_err(|_| SignInError::Unreachable)?;
    let state = page
        .query_pairs()
        .find(|(name, _)| name == "state")
        .map(|(_, value)| Zeroizing::new(value.into_owned()))
        .filter(|state| !state.is_empty())
        .ok_or(SignInError::Unreachable)?;
    Ok(WaitingForBrowser {
        listener,
        authority,
        state,
        page,
        manager,
        fresh,
        client_secret: client.client_secret,
        challenge,
        url: url.to_owned(),
        account: account.clone(),
        stop: stop.clone(),
    })
}

/// What a browser request brings.
enum Callback {
    /// Not this sign-in's answer: another path, a wrong `state`, garbage.
    Foreign,
    Declined,
    Code {
        code: Zeroizing<String>,
        issuer: Option<String>,
    },
}

impl WaitingForBrowser {
    /// Takes requests until one is this sign-in's answer. Anything else gets
    /// a 404 and changes nothing: any program on this device can connect,
    /// but only the browser that was sent to the page knows the `state`.
    async fn finish(self) -> Result<(), SignInError> {
        // Read side by side: browsers open connections they don't use, and
        // one that says nothing must not hold up the answer.
        let mut requests = FuturesUnordered::new();
        loop {
            tokio::select! {
                accepted = self.listener.accept() => match accepted {
                    Ok((mut stream, _)) if requests.len() < MAX_OPEN => requests.push(async move {
                        let request = tokio::time::timeout(REQUEST, read_request(&mut stream)).await;
                        (stream, request.ok().flatten())
                    }),
                    Ok(_) => {}
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                },
                Some((stream, request)) = requests.next(), if !requests.is_empty() => {
                    if let Some(result) = self.answer(stream, request).await {
                        return result;
                    }
                }
            }
        }
    }

    async fn answer(
        &self,
        mut stream: TcpStream,
        request: Option<Zeroizing<String>>,
    ) -> Option<Result<(), SignInError>> {
        let callback = match request {
            Some(request) => self.parse(&request),
            None => Callback::Foreign,
        };
        let (status, text, result) = match callback {
            Callback::Foreign => ("404 Not Found", "Nothing here.", None),
            Callback::Declined => (
                "200 OK",
                "You weren't signed in. You can close this window and go back to Aitvaras.",
                Some(Err(SignInError::Declined)),
            ),
            Callback::Code { code, issuer } => {
                match self.exchange(&code, issuer.as_deref()).await {
                    // Another service's answer: ours may still come.
                    None => (
                        "400 Bad Request",
                        "This answer isn't for this sign-in.",
                        None,
                    ),
                    Some(Ok(())) => (
                        "200 OK",
                        "You're signed in. You can close this window and go back to Aitvaras.",
                        Some(Ok(())),
                    ),
                    Some(Err(error)) => (
                        "200 OK",
                        "The sign-in didn't work. Go back to Aitvaras to see why.",
                        Some(Err(error)),
                    ),
                }
            }
        };
        let _ = tokio::time::timeout(REQUEST, respond(&mut stream, status, text)).await;
        result
    }

    fn parse(&self, request: &str) -> Callback {
        let mut lines = request.split("\r\n");
        let mut first = lines.next().unwrap_or_default().split(' ');
        let (Some("GET"), Some(target), Some(version)) = (first.next(), first.next(), first.next())
        else {
            return Callback::Foreign;
        };
        // A page that points a name of its own at this device sends its name.
        let hosts: Vec<&str> = lines
            .filter_map(|line| line.split_once(':'))
            .filter(|(name, _)| name.eq_ignore_ascii_case("host"))
            .map(|(_, value)| value.trim())
            .collect();
        if !version.starts_with("HTTP/1.") || hosts != [self.authority.as_str()] {
            return Callback::Foreign;
        }
        let Ok(url) = Url::parse(&format!("http://{}{target}", self.authority)) else {
            return Callback::Foreign;
        };
        if !target.starts_with('/') || url.path() != CALLBACK {
            return Callback::Foreign;
        }
        // Each at most once: with two, which one counts is anyone's guess.
        let one = |wanted: &str| -> Result<Option<String>, ()> {
            let mut values = url
                .query_pairs()
                .filter(|(name, _)| name == wanted)
                .map(|(_, value)| value.into_owned());
            let first = values.next();
            values.next().is_none().then_some(first).ok_or(())
        };
        let (Ok(state), Ok(code), Ok(error), Ok(issuer)) =
            (one("state"), one("code"), one("error"), one("iss"))
        else {
            return Callback::Foreign;
        };
        if state.as_deref() != Some(self.state.as_str()) {
            return Callback::Foreign;
        }
        match (code, error) {
            (_, Some(_)) => Callback::Declined,
            (Some(code), None) if !code.is_empty() => Callback::Code {
                code: Zeroizing::new(code),
                issuer,
            },
            _ => Callback::Foreign,
        }
    }

    /// The tokens for `code`, saved. `None` when the answer names another
    /// sign-in service than the one asked (RFC 9207).
    async fn exchange(&self, code: &str, issuer: Option<&str>) -> Option<Result<(), SignInError>> {
        match self
            .manager
            .exchange_code_for_token_with_issuer(code, &self.state, issuer)
            .await
        {
            Ok(_) => {}
            Err(
                AuthError::AuthorizationServerMismatch { .. }
                | AuthError::AuthorizationServerMissingIssuer { .. },
            ) => return None,
            Err(_) => return Some(Err(SignInError::Unreachable)),
        }
        Some(self.keep().await)
    }

    async fn keep(&self) -> Result<(), SignInError> {
        let credentials = self
            .fresh
            .load()
            .await
            .ok()
            .flatten()
            .ok_or(SignInError::Unreachable)?;
        // After a refresh of the old sign-in, never under it.
        let _guard = self.account.refreshing.clone().lock_owned().await;
        let new = Saved {
            id: Uuid::new_v4(),
            url: self.url.clone(),
            client_secret: self.client_secret.clone(),
            challenge: self.challenge.clone(),
            credentials,
        };
        let stop = self.stop.clone();
        self.account
            .replace(Some(new), move |_| !stop.is_cancelled())
            .await?;
        *lock(&self.account.challenge) = None;
        Ok(())
    }
}

/// The request's head, or `None` for one that's too long or not text.
async fn read_request(stream: &mut TcpStream) -> Option<Zeroizing<String>> {
    let mut head = Zeroizing::new(Vec::new());
    let mut chunk = Zeroizing::new([0u8; 1024]);
    while !head.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let read = stream.read(chunk.as_mut_slice()).await.ok()?;
        if read == 0 || head.len() + read > MAX_REQUEST {
            return None;
        }
        head.extend_from_slice(&chunk[..read]);
    }
    std::str::from_utf8(&head)
        .ok()
        .map(|text| Zeroizing::new(text.to_owned()))
}

/// A plain page in our own words: nothing from the request comes back, and
/// the address with the code goes nowhere else.
async fn respond(stream: &mut TcpStream, status: &str, text: &str) -> std::io::Result<()> {
    let page = format!(
        "<!doctype html><meta charset=utf-8><meta name=color-scheme content=\"light dark\">\
         <title>Aitvaras</title><p style=\"font:17px system-ui;margin:20vh auto;\
         max-width:28em;padding:0 1em\">{text}</p>"
    );
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        page.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(page.as_bytes()).await?;
    stream.shutdown().await
}
