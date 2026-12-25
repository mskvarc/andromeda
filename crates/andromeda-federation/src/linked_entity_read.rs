//! Which context sources a Linked Entity is read from, and by which operation
//! (clauses 4.5.23 and 4.20).
//!
//! No clause names the operation a broker reads a Linked Entity by. Many can be
//! asked for in one query, so a source that takes one is sent one, by whichever
//! binding it advertises. One that advertises the retrieval of an Entity alone
//! (Table 4.20-1 `retrieveEntity`) holds its part all the same, and is asked for one
//! Entity at a time. The rule is one for a `q` that crosses a Relationship and for a
//! join of split Entities, so that an answer shows the Entities it was selected by. A
//! join of whole Entities retrieves each, for its holder to nest what it links to, so it
//! asks no source that takes a query alone.
//!
//! Several registrations can lead to one source. A retrieval is handed all of them
//! together, so that a source that can't tell their requests apart is sent one.

use crate::{
    FederationService,
    error::FederationError,
    matched_registrations::MatchedRegistrations,
    operation::ForwardingOperation,
    outcome::{ForwardReadOutcome, ForwardedEntities},
    query_forwarding_error::QueryForwardingError,
    read_binding::{ReadIntent, read_binding_for},
    registration_selection::RegistrationServing,
    request::{ForwardQueryRequest, ForwardRetrieveRequest},
    silent_registrations::SilentRegistrations,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use indexmap::IndexMap;
use url::Url;

/// How the source of a registration is read for Linked Entities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkedEntityBinding {
    /// A query names many of them.
    Query,
    /// A retrieval names one.
    Retrieval,
}

impl LinkedEntityBinding {
    /// How the source of `registration` is read, `None` where it advertises neither a
    /// query nor the retrieval of an Entity.
    #[must_use]
    pub fn of(registration: &ContextSourceRegistration) -> Option<LinkedEntityBinding> {
        if read_binding_for(ReadIntent::Query, registration).is_some() {
            Some(LinkedEntityBinding::Query)
        } else if ForwardingOperation::RetrieveEntity.matches(registration) {
            Some(LinkedEntityBinding::Retrieval)
        } else {
            None
        }
    }
}

/// Those of `registrations` that lead to each source, which its endpoint names.
pub fn by_source(registrations: Vec<ContextSourceRegistration>) -> impl Iterator<Item = Vec<ContextSourceRegistration>> {
    let mut sources: IndexMap<Url, Vec<ContextSourceRegistration>> = IndexMap::new();
    for registration in registrations {
        // clone: the source is known by its endpoint once its registrations are handed over
        sources.entry(registration.access.endpoint.url().clone()).or_default().push(registration);
    }
    sources.into_values()
}

impl FederationService {
    /// Read the registrations whose sources the Linked Entities of `request` are read
    /// from: as [`FederationService::match_query`], with those that advertise the
    /// retrieval of an Entity alone.
    ///
    /// # Errors
    ///
    /// As [`FederationService::match_query`].
    pub async fn match_linked_entities(&self, target: &ContextTarget, request: &ForwardQueryRequest<'_>) -> Result<MatchedRegistrations, QueryForwardingError> {
        self.matched_serving(target, request, RegistrationServing::LinkedEntity).await
    }

    /// Retrieve a Linked Entity from the sources of `registrations`, as
    /// [`FederationService::forward_retrieve`], for the reading `silent` belongs to.
    ///
    /// A registration that gives the reading no response is sent no other request of it,
    /// and what its source holds of the other Entities is not known. The results say so by
    /// a warning, and their
    /// [`passed_over`](crate::matched_sources::MatchedSources::passed_over) says for which of them
    /// another retrieval of the reading has reported it.
    ///
    /// # Errors
    ///
    /// As [`FederationService::forward_retrieve`].
    pub async fn forward_linked_retrieve(
        &self,
        target: &ContextTarget,
        request: ForwardRetrieveRequest<'_>,
        registrations: Vec<ContextSourceRegistration>,
        silent: &SilentRegistrations,
    ) -> Result<ForwardReadOutcome<ForwardedEntities>, FederationError> {
        self.retrieved_from(target, request, registrations, Some(silent)).await
    }
}

#[cfg(test)]
mod tests {
    use crate::linked_entity_read::LinkedEntityBinding;
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use sonic_rs::json;

    /// Table 4.20-2: `retrieveOps` holds both operations.
    #[test]
    fn a_source_is_queried_where_it_can_be_and_retrieved_from_otherwise() {
        for (operations, binding) in [
            (&["retrieveOps"][..], Some(LinkedEntityBinding::Query)),
            (&["retrieveEntity", "queryBatch"], Some(LinkedEntityBinding::Query)),
            (&["retrieveEntity"], Some(LinkedEntityBinding::Retrieval)),
            (&["createEntity"], None),
        ] {
            let registration: ContextSourceRegistration = sonic_rs::from_value(&json!({
                "id": "urn:ngsi-ld:ContextSourceRegistration:1",
                "type": "ContextSourceRegistration",
                "endpoint": "http://broker-b:1056",
                "information": [{"entities": [{"type": "https://example.org/Room"}]}],
                "operations": operations,
                "status": "ok",
                "createdAt": "2024-01-01T00:00:00Z",
                "modifiedAt": "2024-01-01T00:00:00Z"
            }))
            .expect("a valid registration");
            pretty_assertions::assert_eq!(LinkedEntityBinding::of(&registration), binding, "{operations:?}");
        }
    }
}
