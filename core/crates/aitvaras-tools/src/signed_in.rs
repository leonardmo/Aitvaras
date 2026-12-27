//! The HTTP client of a web server. Where the user signed in, every request
//! goes out with the current token. For that it stands in for `rmcp`'s
//! `AuthClient`, which renews once for everyone who waits, one after another:
//! with a service that ends the old token at each renewal, two projects would
//! keep ending each other's.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use aitvaras_contain::lock;
use futures::stream::BoxStream;
use reqwest::header::{HeaderName, HeaderValue};
use rmcp::model::ClientJsonRpcMessage;
use rmcp::transport::auth::{AuthError, AuthorizationManager};
use rmcp::transport::streamable_http_client::{
    StreamableHttpClient, StreamableHttpError, StreamableHttpPostResponse,
    StreamableHttpResponseLimits,
};
use sse_stream::{Error as SseError, Sse};

use crate::oauth::{Account, refused};
use crate::problem::{Refusal, Sent};

type Headers = HashMap<HeaderName, HeaderValue>;
type Http = StreamableHttpError<reqwest::Error>;

#[derive(Clone)]
pub(crate) struct ServerClient {
    http: reqwest::Client,
    sign_in: Option<SignIn>,
    sent: Sent,
    /// The first request that failed. `rmcp` drops the error when a server
    /// takes the handshake's first message and refuses its second.
    failed: Arc<Mutex<Option<Refusal>>>,
}

#[derive(Clone)]
struct SignIn {
    account: Arc<Account>,
    manager: Arc<AuthorizationManager>,
}

impl ServerClient {
    /// `has_key`: the requests carry a key of the user's.
    pub(crate) fn new(http: reqwest::Client, has_key: bool) -> Self {
        Self {
            http,
            sign_in: None,
            sent: if has_key { Sent::Key } else { Sent::Nothing },
            failed: Arc::default(),
        }
    }

    pub(crate) fn signed_in(self, account: Arc<Account>, manager: AuthorizationManager) -> Self {
        Self {
            sign_in: Some(SignIn {
                account,
                manager: Arc::new(manager),
            }),
            sent: Sent::SignIn,
            ..self
        }
    }

    pub(crate) fn sent(&self) -> Sent {
        self.sent
    }

    pub(crate) fn first_refusal(&self) -> Option<Refusal> {
        lock(&self.failed).clone()
    }

    async fn send<T, F>(&self, call: impl Fn(Option<String>) -> F) -> Result<T, Http>
    where
        F: Future<Output = Result<T, Http>>,
    {
        let result = match &self.sign_in {
            Some(sign_in) => sign_in.with_token(call).await,
            None => call(None).await,
        };
        if let Err(error) = &result {
            lock(&self.failed).get_or_insert_with(|| Refusal::new(error, self.sent));
        }
        result
    }
}

impl SignIn {
    /// Runs `call` with the current token. A server that refuses it gets one
    /// more try with a renewed one. Without a token the request goes out as
    /// it is, and the server's answer says what it wants.
    async fn with_token<T, F>(&self, call: impl Fn(Option<String>) -> F) -> Result<T, Http>
    where
        F: Future<Output = Result<T, Http>>,
    {
        let token = match self.token(None).await {
            Ok(token) => Some(token),
            Err(AuthError::AuthorizationRequired) => None,
            Err(error) => return Err(error.into()),
        };
        let refusal = match call(token.clone()).await {
            Err(error)
                if matches!(error, StreamableHttpError::AuthRequired(_))
                    || refused(&error) == Some(401) =>
            {
                error
            }
            result => return result,
        };
        let Some(sent) = token else {
            return Err(refusal);
        };
        match self.token(Some(sent.clone())).await {
            Ok(fresh) if fresh != sent => call(Some(fresh)).await,
            Ok(_) | Err(AuthError::AuthorizationRequired | AuthError::TokenRefreshRejected(_)) => {
                Err(refusal)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The current token, renewed if it has run out or is the `refused` one.
    ///
    /// On a task of its own: a service that changes the refresh token has
    /// already dropped the old one, so the answer must be saved even when the
    /// call that asked is stopped.
    async fn token(&self, refused: Option<String>) -> Result<String, AuthError> {
        let (account, manager) = (self.account.clone(), self.manager.clone());
        tokio::spawn(async move {
            // Whoever waited here finds the renewed one.
            let _one = account.renewing().await;
            let token = manager.get_access_token().await?;
            if refused.as_ref() != Some(&token) {
                return Ok(token);
            }
            manager.refresh_token().await?;
            manager.get_access_token().await
        })
        .await
        .map_err(|_| AuthError::InternalError("the renewal stopped".into()))?
    }
}

impl StreamableHttpClient for ServerClient {
    type Error = reqwest::Error;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session: Option<Arc<str>>,
        _: Option<String>,
        headers: Headers,
    ) -> Result<StreamableHttpPostResponse, Http> {
        self.send(|token| {
            self.http.post_message(
                uri.clone(),
                message.clone(),
                session.clone(),
                token,
                headers.clone(),
            )
        })
        .await
    }

    async fn post_message_with_response_limits(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session: Option<Arc<str>>,
        _: Option<String>,
        headers: Headers,
        limits: StreamableHttpResponseLimits,
    ) -> Result<StreamableHttpPostResponse, Http> {
        self.send(|token| {
            self.http.post_message_with_response_limits(
                uri.clone(),
                message.clone(),
                session.clone(),
                token,
                headers.clone(),
                limits,
            )
        })
        .await
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session: Arc<str>,
        _: Option<String>,
        headers: Headers,
    ) -> Result<(), Http> {
        self.send(|token| {
            self.http
                .delete_session(uri.clone(), session.clone(), token, headers.clone())
        })
        .await
    }

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session: Option<Arc<str>>,
        last_event: Option<String>,
        _: Option<String>,
        headers: Headers,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, Http> {
        self.send(|token| {
            self.http.get_stream(
                uri.clone(),
                session.clone(),
                last_event.clone(),
                token,
                headers.clone(),
            )
        })
        .await
    }

    async fn get_stream_with_max_sse_event_size(
        &self,
        uri: Arc<str>,
        session: Option<Arc<str>>,
        last_event: Option<String>,
        _: Option<String>,
        headers: Headers,
        max: usize,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, Http> {
        self.send(|token| {
            self.http.get_stream_with_max_sse_event_size(
                uri.clone(),
                session.clone(),
                last_event.clone(),
                token,
                headers.clone(),
                max,
            )
        })
        .await
    }
}
