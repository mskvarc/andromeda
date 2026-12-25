//! The requests one reading of linked Entities sends (clauses 5.7.1 and 5.7.2).
//!
//! No clause names the operation a linked Entity is read by. A page of them is named in
//! one "Query Entities" by identifier and declared type, sent to every source that takes
//! a query, so the requests grow with the pages. A source that offers "Retrieve Entity"
//! alone holds its part all the same, and is asked for one Entity at a time.
//!
//! The queries and the retrievals of all pages of a reading are held to one bound
//! together, so that no source is asked for more at once because it takes no query.
//!
//! A page is one request to a source that takes a query, and one source that doesn't
//! respond costs it one timeout. The retrievals of a reading are held to the same: once a
//! registration gave one no response, its source is sent no other for it, and one warning
//! stands for them all. A source that answers an error status goes on being asked, since
//! it may answer for the next Entity.

use crate::linked_forwarding::{LinkedForwarding, linked_request, resolution_failure::source_failures};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{
    FederationService,
    forwarded_query::client_query::ClientQuery,
    matched_registrations::PhasedRegistrations,
    outcome::ForwardedEntities,
    query_forwarding_error::QueryForwardingError,
    request::{EntityMapInUse, ForwardQueryRequest, QueryDelivery, TriggeringRequest},
    result_budget::ResultBudget,
    silent_registrations::SilentRegistrations,
    split_entities::SplitEntities,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::{name_stage::Written, type_selection::TypeSelection};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use andromeda_ngsi_ld_request::{entity::GetEntityParams, query::entity::parameters::EntityQueryParameters};
use std::{fmt::Display, mem};
use tokio::sync::Semaphore;
use tracing::warn;

/// How many targets one query names. Their identifiers travel in the query string of the
/// request (clause 6.4.3.2), which this many keep within what an HTTP server reads.
pub(super) const TARGETS_PER_REQUEST: usize = 100;

/// Sends the requests of one reading of linked Entities.
pub(super) struct LinkedRequests<'f> {
    /// The forwarding service.
    federation: &'f FederationService,
    /// The branch read.
    live_target: &'f ContextTarget,
    /// Whether the Entities are split.
    split: SplitEntities,
    /// The context the requests are written in: the names are the IRIs they are, so none
    /// of a client's request is needed to read them.
    context: ContextSpec,
    /// One place for each query and each retrieval under way. A query goes to every source
    /// of its registrations, and a retrieval to one.
    places: Semaphore,
    /// The registrations that gave a retrieval no response.
    silent: SilentRegistrations,
}

/// What the source of one retrieval answered.
pub(super) struct RetrievedEntity {
    /// Its answers.
    pub(super) answers: Vec<ForwardedEntities>,
    /// The places among them of those that say what another retrieval of the reading
    /// has reported: that the registration got no response.
    passed_over: Vec<usize>,
}

impl RetrievedEntity {
    /// What the source left unanswered of the Entity `id` and no other retrieval reports,
    /// the warnings taken out of the answers.
    pub(super) fn left_unanswered(&mut self, id: &Identifier) -> Vec<LinkedResolutionFailure> {
        for place in &self.passed_over {
            if let Some(answer) = self.answers.get_mut(*place) {
                answer.warnings.clear();
            }
        }
        left_unanswered(&mut self.answers, |_| Some(id))
    }
}

impl LinkedForwarding {
    /// What sends the requests of one reading of Entities held as `split` says.
    pub(super) fn requests(&self, split: SplitEntities) -> LinkedRequests<'_> {
        LinkedRequests {
            federation: &self.federation,
            live_target: &self.live_target,
            split,
            context: ContextSpec::core_only(),
            places: Semaphore::new(self.federation.forwarding_concurrency().get().min(Semaphore::MAX_PERMITS)),
            silent: SilentRegistrations::default(),
        }
    }
}

impl LinkedRequests<'_> {
    /// The registrations whose sources the Entities `query` names are read from, by the
    /// phase each is asked in.
    ///
    /// # Errors
    ///
    /// As [`FederationService::match_linked_entities`].
    pub(super) async fn matched(&self, query: &EntityQueryParameters, budget: &ResultBudget) -> Result<PhasedRegistrations, QueryForwardingError> {
        let request = self.request(query, budget);
        let matched = self.federation.match_linked_entities(self.live_target, &request).await?;
        Ok(matched.into_phases())
    }

    /// What the sources of `registrations`, which take a query, answer `query`.
    ///
    /// # Errors
    ///
    /// As [`FederationService::forward_query`].
    pub(super) async fn queried(
        &self,
        query: &EntityQueryParameters,
        registrations: Vec<ContextSourceRegistration>,
        budget: &ResultBudget,
    ) -> Result<Vec<ForwardedEntities>, QueryForwardingError> {
        if registrations.is_empty() {
            return Ok(Vec::new());
        }
        // The places are never closed, so waiting for one does not fail.
        let _place = self.places.acquire().await;
        let request = self.request(query, budget);
        let outcome = self.federation.forward_query(self.live_target, request, registrations).await?;
        Ok(outcome.results)
    }

    /// What the source `registrations` lead to answers the retrieval of the Entity `id` of
    /// any of `types`, charged to `budget` as a page of a query is.
    ///
    /// # Errors
    ///
    /// Returns [`QueryForwardingError::TooManyResults`] once `budget` is exceeded, and the
    /// failures of [`FederationService::forward_linked_retrieve`].
    pub(super) async fn retrieved(
        &self,
        id: &Identifier,
        types: &[EntityTypeName],
        registrations: Vec<ContextSourceRegistration>,
        budget: &ResultBudget,
    ) -> Result<RetrievedEntity, QueryForwardingError> {
        let params = GetEntityParams {
            entity_type: selection_of(types.iter()),
            ..GetEntityParams::default()
        };
        let request = linked_request(id, ClientQuery::EntityRetrieve { id, params: &params }, &self.context);
        // The places are never closed, so waiting for one does not fail.
        let _place = self.places.acquire().await;
        budget.check()?;
        let retrieved = self.federation.forward_linked_retrieve(self.live_target, request, registrations, &self.silent);
        let outcome = retrieved.await?;
        for answer in &outcome.results {
            let ids = answer.entities.iter().map(|received| Some(received.state.id().clone())); // clone: the budget tells the entities of the sources apart
            budget.charge_page(answer.entities.len(), ids)?;
        }
        Ok(RetrievedEntity {
            answers: outcome.results,
            passed_over: outcome.sources.passed_over,
        })
    }

    /// The forwarded query `query` is.
    fn request<'q>(&'q self, query: &'q EntityQueryParameters, budget: &'q ResultBudget) -> ForwardQueryRequest<'q> {
        ForwardQueryRequest {
            client_query: ClientQuery::LinkedEntityQuery(query),
            delivery: QueryDelivery::Query,
            split: self.split,
            context: &self.context,
            // The read starts at this broker rather than being a hop of an inbound
            // one, so there is no `Via` chain to extend and no headers to pass
            // through.
            triggering: TriggeringRequest::default(),
            csf: None,
            geo: None,
            entity_map: EntityMapInUse::None,
            budget,
        }
    }
}

/// The selection of an entity of any of `types`, each named once.
pub(super) fn selection_of<'t>(types: impl Iterator<Item = &'t EntityTypeName>) -> Option<TypeSelection<Written>> {
    let mut types: Vec<&EntityTypeName> = types.collect();
    types.sort_unstable();
    types.dedup();
    TypeSelection::of_alternatives(types.into_iter().map(|declared| vec![declared.clone()]).collect()) // clone: the selection owns the names it alternates
}

/// The query naming the entities of a page, of any of the types beside them.
pub(super) fn query_for<'t>(page: impl Iterator<Item = (&'t Identifier, &'t [EntityTypeName])> + Clone) -> EntityQueryParameters {
    EntityQueryParameters {
        id: Some(page.clone().map(|(id, _)| id.clone()).collect()), // clone: the query owns the identifiers it names
        entity_type: selection_of(page.flat_map(|(_, types)| types)),
        ..EntityQueryParameters::default()
    }
}

/// What `answers` left unanswered, their warnings taken out of them.
///
/// A source that answered with a warning left something out and does not say what:
/// `asked_of` names an Entity it was asked for, which stands for them all.
pub(super) fn left_unanswered<'i>(
    answers: &mut [ForwardedEntities],
    asked_of: impl Fn(&ForwardedEntities) -> Option<&'i Identifier>,
) -> Vec<LinkedResolutionFailure> {
    let mut failures = Vec::new();
    for answer in answers.iter_mut().filter(|answer| !answer.warnings.is_empty()) {
        if let Some(id) = asked_of(answer) {
            failures.extend(source_failures(id, mem::take(&mut answer.warnings)));
        }
    }
    failures
}

/// The failure to read the Entity `id` for the reason `cause` states.
pub(super) fn unresolved(id: &Identifier, cause: &impl Display) -> LinkedResolutionFailure {
    warn!("Failed to ask the context sources for linked entity {} and those beside it: {}", id, cause);
    LinkedResolutionFailure::unreachable(id, cause)
}

#[cfg(test)]
mod tests {
    use crate::linked_forwarding::linked_requests::query_for;
    use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};

    /// Clause 5.12 matches a registration by the type and the identifier of what
    /// is asked for, so a page names every type its targets are declared of,
    /// each once.
    #[test]
    fn a_page_of_targets_is_asked_for_by_identifier_and_every_declared_type() {
        let target = |id: &str, types: &[&str]| -> (Identifier, Vec<EntityTypeName>) {
            let types = types.iter().map(|name| format!("https://example.com/{name}").parse().expect("a type"));
            (id.parse().expect("an identifier"), types.collect())
        };
        let page = [target("urn:r:1", &["Room"]), target("urn:r:2", &["Room", "Hall"])];
        let query = query_for(page.iter().map(|(id, types)| (id, types.as_slice())));
        let ids: Vec<String> = query.id.expect("identifiers").iter().map(ToString::to_string).collect();
        pretty_assertions::assert_eq!(ids, ["urn:r:1", "urn:r:2"]);
        pretty_assertions::assert_eq!(
            query.entity_type.expect("a type selection").to_string(),
            "https://example.com/Hall,https://example.com/Room"
        );
        assert!(query.q.is_none());
    }
}
