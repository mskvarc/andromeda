//! Asking the Context Sources a snapshot entity query reaches (clauses 5.7.2.4
//! and 5.16.1.4).

use crate::executor::{SnapshotExecutor, pending_sources::PendingSources};
use andromeda_federation::{
    error::FederationError,
    expanded_registration_filters::ExpandedRegistrationFilters,
    forwarded_query::client_query::ClientQuery,
    instance_budget::InstanceBudgetExceeded,
    query_forwarding_error::QueryForwardingError,
    request::{EntityMapInUse, ForwardQueryRequest, QueryDelivery, TriggeringRequest},
    result_budget::{ResultBudget, ResultBudgetExceeded},
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_query::query_error::QueryError;
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;

/// What walking every matching Context Source came to.
pub(super) enum WalkedSources {
    /// Every source answered, or failed with a warning of its own.
    Answered(PendingSources),
    /// The forwarding could not run at all.
    Unreachable(FederationError),
    /// The sources answered with more distinct entities, or more rows, than
    /// one query gathers.
    TooManyResults(ResultBudgetExceeded),
    /// The sources answered with more attribute instances than one query
    /// gathers.
    TooManyInstances(InstanceBudgetExceeded),
}

impl SnapshotExecutor {
    /// The query's context source filter and geoquery expanded under `context`,
    /// which select the registrations the query reaches exactly as Query
    /// Entities selects them (clauses 4.3.6.1, 4.9 and 5.10.2.4). A query
    /// limited to the local scope reaches none.
    pub(super) async fn entity_registration_filters(
        &self,
        params: &EntityQueryParameters,
        context: &ContextSpec,
    ) -> Result<ExpandedRegistrationFilters, QueryError> {
        if params.is_local() {
            return Ok(ExpandedRegistrationFilters::default());
        }
        let query = &self.sources.entity_query;
        ExpandedRegistrationFilters::expand(query.engine(), context, params.csf.as_ref(), params.geo.0.as_ref(), query.geo_admission()).await
    }

    /// Walk every matching Context Source to the end of its answer (clause
    /// 5.16.1.4), charging what they send to `budget`.
    pub(super) async fn walk_sources(
        &self,
        params: &EntityQueryParameters,
        context: &ContextSpec,
        filters: &ExpandedRegistrationFilters,
        budget: &ResultBudget,
    ) -> WalkedSources {
        let forwarding = &self.sources.forwarding;
        let request = ForwardQueryRequest {
            client_query: ClientQuery::EntityQuery(params),
            // A Snapshot materialises its members through the GET query
            // binding (clause 5.5.15).
            delivery: QueryDelivery::Query,
            split: forwarding.split_entities(params.split_entities),
            context,
            triggering: TriggeringRequest::default(),
            csf: filters.csf(),
            geo: filters.geo(),
            entity_map: EntityMapInUse::None,
            budget,
        };
        let forwarded = match forwarding.match_query(&self.sources.live_target, &request).await {
            Ok(matched) => forwarding.forward_query(&self.sources.live_target, request, matched.into_registrations()).await,
            Err(error) => Err(error),
        };
        match forwarded {
            Ok(outcome) => WalkedSources::Answered(PendingSources { answers: outcome.results }),
            Err(QueryForwardingError::TooManyResults(exceeded)) => WalkedSources::TooManyResults(exceeded),
            Err(QueryForwardingError::TooManyInstances(exceeded)) => WalkedSources::TooManyInstances(exceeded),
            Err(QueryForwardingError::Federation(error)) => WalkedSources::Unreachable(error),
        }
    }
}
