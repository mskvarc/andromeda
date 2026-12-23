//! Which registrations may hold a part of the entity a temporal retrieval names
//! (clause 5.7.3.4).

use crate::{
    FederationService,
    error::FederationError,
    request::{ForwardRetrieveRequest, TemporalAnswer},
    temporal::RetrieveReads,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

impl FederationService {
    /// The registrations `request` would be forwarded to, each named once. No
    /// source is contacted.
    ///
    /// # Errors
    ///
    /// As for [`FederationService::forward_temporal_retrieve`].
    pub async fn retrieval_holders(&self, target: &ContextTarget, request: ForwardRetrieveRequest<'_>) -> Result<Vec<Identifier>, FederationError> {
        match self.retrieve_reads(target, request, TemporalAnswer::AsRequested).await? {
            RetrieveReads::Settled(_) => Ok(Vec::new()),
            RetrieveReads::Targets(targets) => {
                let mut holders: Vec<Identifier> = targets.into_iter().map(|(registration, _)| registration.id).collect();
                holders.dedup();
                Ok(holders)
            }
        }
    }
}
