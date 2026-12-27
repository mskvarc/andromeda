//! The HTTP client forwarded requests are sent with, built from the
//! forwarding configuration: its timeouts, the address space it refuses to
//! reach on a client's behalf, how much it reads of an answer, and no automatic
//! response decompression, so a source's answer is relayed with the encoding it
//! was sent in.

use crate::{answer_limits::AnswerLimits, error::FederationError, federation_invariant::FederationInvariant};
use andromeda_configuration::schema::federation::forwarding::ForwardingConfig;
use andromeda_outbound_http::{
    address_policy::AddressPolicy,
    client::{DEFAULT_POOL_IDLE_TIMEOUT, OutboundHttpPolicy},
    endpoint_guard::PrivateIpGuard,
};

/// The forwarding client and the guard its address policy places in front of
/// every request.
#[derive(Clone)]
pub(crate) struct ForwardingClient {
    /// The client, with the configured timeouts and automatic response
    /// decompression disabled.
    pub(crate) http_client: reqwest::Client,
    /// Refuses a Context Source endpoint resolving into address space the
    /// broker will not reach on a client's behalf.
    pub(crate) guard: PrivateIpGuard,
    /// How much is read of what a source answers.
    pub(crate) answers: AnswerLimits,
}

impl ForwardingClient {
    /// The client `config` describes, its answers held to `answers`.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Internal`] when the HTTP client cannot be
    /// built.
    pub(crate) fn configured(config: &ForwardingConfig, answers: AnswerLimits) -> Result<ForwardingClient, FederationError> {
        let policy = OutboundHttpPolicy {
            timeout: config.request_timeout(),
            pool_idle_timeout: DEFAULT_POOL_IDLE_TIMEOUT,
            addresses: AddressPolicy::new(
                config.private_addresses,
                config.allowed_addresses.clone(), // clone: the configuration keeps its lists
                config.denied_addresses.clone(),  // clone: the configuration keeps its lists
            ),
        };
        let http_client = policy
            .client_builder()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(config.connect_timeout())
            .build()
            .map_err(|error| FederationError::from(FederationInvariant::HttpClient(error)))?;
        Ok(ForwardingClient {
            http_client,
            guard: policy.guard(),
            answers,
        })
    }
}
