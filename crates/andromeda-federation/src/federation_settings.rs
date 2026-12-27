//! What the federation services of every tenant are configured with.

use crate::answer_limits::AnswerLimits;
use andromeda_configuration::schema::{
    federation::{FederationConfig, forwarding::ForwardingConfigError},
    request_limits::RequestLimitsConfig,
};

/// The settings one broker builds the service of each tenant with, and the
/// budget of answers those services share.
#[derive(Clone, Debug)]
pub struct FederationSettings {
    /// How requests are forwarded, and what a federated query means.
    pub config: FederationConfig,
    /// How much of the sources' answers is read, and how much of them is held at
    /// once over all tenants.
    pub answers: AnswerLimits,
}

impl FederationSettings {
    /// The settings of a broker configured with `config`, which holds an answer of
    /// a source to the limits of `requests`.
    ///
    /// # Errors
    ///
    /// As [`AnswerLimits::configured`].
    pub fn configured(config: FederationConfig, requests: &RequestLimitsConfig) -> Result<FederationSettings, ForwardingConfigError> {
        let answers = AnswerLimits::configured(&config.forwarding, requests)?;
        Ok(FederationSettings { config, answers })
    }
}
