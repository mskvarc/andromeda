//! Sending a built request through the pre-send guard.

use crate::{FederationService, forwarding_client::ForwardingClient};
use andromeda_outbound_http::{endpoint_refusal::EndpointRefusal, safe_resend};
use thiserror::Error;

/// Why a guarded send produced no response.
#[derive(Debug, Error)]
pub(crate) enum GuardedSendError {
    /// The guard refused the endpoint; nothing was sent.
    #[error(transparent)]
    Refused(#[from] EndpointRefusal),
    /// The request could not be built or sent.
    #[error(transparent)]
    Send(#[from] reqwest::Error),
}

impl ForwardingClient {
    /// Send `request` unless the guard refuses its endpoint, and a read once
    /// more when the connection it went out on closed before the answer began.
    ///
    /// Every request to a Context Source goes out through here, so the guard
    /// cannot be skipped for one kind of forwarding.
    pub(crate) async fn send_guarded(&self, request: reqwest::Request) -> Result<reqwest::Response, GuardedSendError> {
        self.guard.check(request.url()).await?;
        Ok(safe_resend::execute(&self.http_client, request).await?)
    }
}

impl FederationService {
    /// Build `request` and send it through the guard.
    pub(crate) async fn send_guarded(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, GuardedSendError> {
        self.client.send_guarded(request.build()?).await
    }
}
