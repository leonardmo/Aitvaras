//! The HTTP client of a server the user signed in to: every request goes out
//! with the current token. It stands in for `rmcp`'s `AuthClient`, which
//! renews once for everyone who waits, one after another: with a service that
//! ends the old token at each renewal, two projects would keep ending each
//! other's.

use std::collections::HashMap;
use std::sync::Arc;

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

type Headers = HashMap<HeaderName, HeaderValue>;
type Http = StreamableHttpError<reqwest::Error>;

#[derive(Clone)]
pub(crate) struct SignedInClient {
    http: reqwest::Client,
    account: Arc<Account>,
    manager: Arc<AuthorizationManager>,
}

impl SignedInClient {
    pub(crate) fn new(
        http: reqwest::Client,
        account: Arc<Account>,
        manager: AuthorizationManager,
    ) -> Self {
        Self {
            http,
            account,
            manager: Arc::new(manager),
        }
    }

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

impl StreamableHttpClient for SignedInClient {
    type Error = reqwest::Error;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session: Option<Arc<str>>,
        _: Option<String>,
        headers: Headers,
    ) -> Result<StreamableHttpPostResponse, Http> {
        self.with_token(|token| {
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
        self.with_token(|token| {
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
        self.with_token(|token| {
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
        self.with_token(|token| {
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
        self.with_token(|token| {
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
