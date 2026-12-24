//! Fetching the whole entities the hops of a `q` filter name at context sources
//! (clauses 4.9 and 4.5.23.1).
//!
//! A join retrieves each Linked Entity on its own, for it to be nested under
//! the entity naming it. A filter has to be decided on every entity a query
//! selects, so the targets it names are asked for in pages: one "Query Entities"
//! by identifier and declared type (clause 5.7.2) for a page of them, to each
//! source whose registration covers one. The requests grow with the pages.

use crate::linked_forwarding::{LinkedForwarding, resolution_failure::source_failures};
use andromeda_entity::{
    error::EntityError,
    port::{linked_target::LinkedTarget, target_coverage::TargetCoverage},
    query::EntityQueryService,
};
use andromeda_federation::{
    error::FederationError,
    forwarded_query::client_query::ClientQuery,
    outcome::ForwardedEntities,
    query_forwarding_error::QueryForwardingError,
    request::{EntityMapInUse, ForwardQueryRequest, QueryDelivery, TriggeringRequest},
    result_budget::ResultBudget,
    split_entities::SplitEntities,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::source::RemoteResolution;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::{ContextSourceRegistration, info::RegistrationInfo};
use andromeda_ngsi_ld_query::{name_stage::Written, type_selection::TypeSelection};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;
use andromeda_registration::error::RegistrationError;
use futures::{Stream, StreamExt, TryStreamExt, stream};
use std::mem;
use tracing::warn;

/// How many targets one request names. Their identifiers travel in the query
/// string of the request (clause 6.4.3.2), which this many keep within what an
/// HTTP server reads.
pub(super) const TARGETS_PER_REQUEST: usize = 100;

impl LinkedForwarding {
    /// What the registrations a query of `types` is forwarded to register: those
    /// clause 5.12 matches by type that serve a query, the auxiliary ones apart,
    /// since they never supply a missing entity (clause 4.3.6.2).
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::StoreSaturated`] and
    /// [`EntityError::StoreUnavailable`] when the registrations cannot be read.
    pub(super) async fn coverage_of_types(&self, types: &[EntityTypeName]) -> Result<TargetCoverage, EntityError> {
        let budget = ResultBudget::new(self.federation.result_limits());
        let context = ContextSpec::core_only();
        let query = EntityQueryParameters {
            entity_type: selection_of(types.iter()),
            ..EntityQueryParameters::default()
        };
        // What a registration covers is the same however Entities are held, and
        // the query of types carries no filter the two readings differ in.
        let request = request_for(&query, SplitEntities::Complete, &context, &budget);
        match self.federation.match_query(&self.live_target, &request).await {
            Ok(matched) => {
                let phases = matched.into_phases();
                Ok(TargetCoverage {
                    holding: registered_by(phases.primary),
                    supplementing: registered_by(phases.auxiliary),
                })
            }
            Err(error) => unanswered(error).map(|_| TargetCoverage::default()),
        }
    }

    /// Fetch `targets` whole, each merged from every source answering a part
    /// of it, under one budget for the call (clause 4.12).
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when the sources answer more than
    /// the budget admits, and [`EntityError::Persistence`] when the
    /// registrations cannot be read. A source that cannot be reached leaves its
    /// targets out and is reported.
    pub(super) async fn targets_of_a_filter(&self, targets: &[LinkedTarget]) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        let budget = ResultBudget::new(self.federation.result_limits());
        // The names are written as the IRIs they are, so no `@context` of the
        // request is needed to read them.
        let context = ContextSpec::core_only();
        let pages = targets.chunks(TARGETS_PER_REQUEST);
        let queries: Vec<EntityQueryParameters> = pages
            .clone()
            .map(|page| query_for(page.iter().map(|target| (&target.id, target.types.as_slice()))))
            .collect();
        let asked = stream::iter(queries).map(|query| self.page_of_targets(query, &context, &budget));
        let firsts = pages.filter_map(|page| page.first()).map(|target| &target.id);
        let (answers, failures) = self.gathered(asked, firsts).await?;
        Ok(RemoteResolution {
            entities: EntityQueryService::merge_with_forwarded(Vec::new(), answers),
            failures,
        })
    }

    /// What the sources answered the pages `asked` asks for, and what they left
    /// unanswered, `firsts` naming the first target of each page.
    ///
    /// A source that answered a page with a warning left some of it out, and does
    /// not say which: the first target stands for the page.
    ///
    /// # Errors
    ///
    /// Returns the failure of a page.
    pub(super) async fn gathered<'t, F: Future<Output = Result<Vec<ForwardedEntities>, EntityError>>>(
        &self,
        asked: impl Stream<Item = F>,
        firsts: impl Iterator<Item = &'t Identifier>,
    ) -> Result<(Vec<ForwardedEntities>, Vec<LinkedResolutionFailure>), EntityError> {
        let pages: Vec<Vec<ForwardedEntities>> = asked.buffered(self.federation.forwarding_concurrency().get()).try_collect().await?;
        let mut answers = Vec::new();
        let mut failures: Vec<LinkedResolutionFailure> = Vec::new();
        for (page, first) in pages.into_iter().zip(firsts) {
            for mut answer in page {
                failures.extend(source_failures(first, mem::take(&mut answer.warnings)));
                answers.push(answer);
            }
        }
        Ok((answers, failures))
    }

    /// Ask every source covering one of the targets `query` names for them.
    async fn page_of_targets(&self, query: EntityQueryParameters, context: &ContextSpec, budget: &ResultBudget) -> Result<Vec<ForwardedEntities>, EntityError> {
        let request = || request_for(&query, SplitEntities::Complete, context, budget);
        let matched = match self.federation.match_query(&self.live_target, &request()).await {
            Ok(matched) => matched.into_phases(),
            Err(error) => return unanswered(error),
        };
        // Clause 4.3.6.2: an auxiliary context source only supplements an entity
        // that already exists, never supplies a missing one.
        self.answers_to(request(), matched.primary).await
    }

    /// What the sources of `registrations` answer `request` with.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when they answer more than the budget
    /// of the request admits.
    pub(super) async fn answers_to(
        &self,
        request: ForwardQueryRequest<'_>,
        registrations: Vec<ContextSourceRegistration>,
    ) -> Result<Vec<ForwardedEntities>, EntityError> {
        match self.federation.forward_query(&self.live_target, request, registrations).await {
            Ok(outcome) => Ok(outcome.results),
            Err(error) => unanswered(error),
        }
    }
}

/// The blocks `registrations` register.
fn registered_by(registrations: Vec<ContextSourceRegistration>) -> Vec<RegistrationInfo> {
    registrations.into_iter().flat_map(|registration| registration.coverage.information).collect()
}

/// The forwarded query `query` is, over Entities split as `split` says.
pub(super) fn request_for<'q>(
    query: &'q EntityQueryParameters,
    split: SplitEntities,
    context: &'q ContextSpec,
    budget: &'q ResultBudget,
) -> ForwardQueryRequest<'q> {
    ForwardQueryRequest {
        client_query: ClientQuery::EntityQuery(query),
        delivery: QueryDelivery::Query,
        split,
        context,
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

/// The selection of an entity of any of `types`, each named once.
fn selection_of<'t>(types: impl Iterator<Item = &'t EntityTypeName>) -> Option<TypeSelection<Written>> {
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

/// A page no source answered for `error`: the failure of the request when it is
/// this broker's own or its budget's, and a page without an entity otherwise.
///
/// A broker whose own registration store cannot be read does not know which
/// sources exist, so going on without them would hide every one unsaid.
pub(super) fn unanswered(error: QueryForwardingError) -> Result<Vec<ForwardedEntities>, EntityError> {
    match error {
        QueryForwardingError::TooManyResults(exceeded) => Err(exceeded.into()),
        QueryForwardingError::Federation(FederationError::Registration(RegistrationError::StoreSaturated)) => Err(EntityError::StoreSaturated),
        QueryForwardingError::Federation(FederationError::Registration(RegistrationError::StoreUnavailable)) => Err(EntityError::StoreUnavailable),
        error @ (QueryForwardingError::Federation(_) | QueryForwardingError::TooManyInstances(_)) => {
            warn!(%error, "the entities a q filter names could not be asked of the context sources");
            Ok(Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::linked_forwarding::filter_targets::query_for;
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
