//! Handlers creating an `EntityMap` from a query on `/entityMaps` and
//! `/temporal/entityMaps`, by GET and by POST (clauses 5.14.4, 5.14.5, 6.34
//! and 6.35).

use crate::{
    creation::{CreationRendering, MapCreation, create_map, registration_filters},
    error::EntityMapResultExt,
    membership_window::membership_window,
    state::{EntityMapRouteServices, EntityMapTenantState},
    validation::{validate_entity_map_query, validate_temporal_entity_map_query},
};
use andromeda_entity::query::local_read::{LocalRead, MemberDatasets};
use andromeda_entity_map::fingerprint::{FingerprintedRequest, fingerprint_of};
use andromeda_federation::{entity_map::EntityMapQuery, request::TriggeringRequest, split_entities::SplitEntities};
use andromeda_http_extraction::{
    accept::AcceptFormatNoGeo,
    admitted_temporal_query::{AdmittedTemporalPostQuery, AdmittedTemporalQuery, admitted_body_parameters},
    api_root::ApiRoot,
    body_only_query::BodyOnlyQuery,
    entity_query::EntityQuery,
    follow_up_context::under_follow_up_context,
    jsonld::JsonLd,
    pagination_policy::RequestPagination,
    prefer::PreferHeader,
    request_envelope::NgsiLdRequestEnvelope,
    response_context_request::ResponseContextRequest,
    tenant_state,
};
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_http_temporal::extension_gate::TemporalExtensionGate;
use andromeda_jsonld::user_context_admission::{SubmittedContext, admit_user_context};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    page_window::PageWindow,
    projection::{attrs_selection::AttrsAdmission, instance_system_times::InstanceSystemTimes},
    temporal::contributed_entities::ContributedEntities,
};
use andromeda_ngsi_ld_request::{
    empty::EmptyParams,
    follow_up_inputs::FollowUpInputs,
    query::{
        entity::{admitted::AdmittedEntityQuery, parameters::EntityQueryParameters},
        temporal::admitted::AdmittedTemporalRequest,
    },
    query_narrowing::ExecutionScope,
};
use andromeda_temporal::{candidate_listing::CandidateListing, query_reading::QueryReading, requested_identifiers::RequestedIdentifiers};
use axum::response::Response;
use std::sync::Arc;

/// Whether a creation's local candidates are held to every filter of the
/// request.
///
/// Clauses 5.14.4.4 and 5.14.5.4: under split entities a request that is not
/// limited to the local scope maps every local Entity its selectors match,
/// because a locally held part that fails the other filters may belong to an
/// Entity that meets them once gathered; each request that later runs under
/// the map evaluates them over the merged result.
const fn candidate_filters(split: SplitEntities, scope: ExecutionScope) -> CandidateFilters {
    match (split, scope) {
        (SplitEntities::Split, ExecutionScope::Distributed) => CandidateFilters::Deferred,
        (SplitEntities::Split, ExecutionScope::Local) | (SplitEntities::Complete, ExecutionScope::Distributed | ExecutionScope::Local) => {
            CandidateFilters::Applied
        }
    }
}

/// Resolve the local membership `window` selects of an entity query (clause
/// 5.14.4.4), held to the filters `split`, what `splitEntities` resolved to,
/// leaves to the local candidates.
async fn local_entity_ids(
    state: &Arc<EntityMapRouteServices>,
    query: &AdmittedEntityQuery,
    window: &PageWindow,
    split: SplitEntities,
    rendering: &CreationRendering<'_>,
) -> Result<Vec<Identifier>, ProblemResponse> {
    let uri = rendering.uri;
    let read = LocalRead {
        query,
        context: rendering.context,
        language_targeting: state.entity_query.language_targeting(),
        filters: candidate_filters(split, query.execution_scope()),
        instance_times: InstanceSystemTimes::Unneeded,
        member_datasets: MemberDatasets::Named,
        reached: None,
    };
    // Clause 4.5.23.1: the map lists an entity whose `q` holds through a hop to
    // an entity a context source holds, as the query it is made for answers it.
    let reached = state
        .entity_query
        .source_held_hops_of(&state.live_target, read, split)
        .await
        .with_entity_map_instance(uri)?;
    let read = LocalRead {
        reached: Some(&reached),
        ..read
    };
    let compiled = state.entity_query.compiled_read(read).await.with_entity_map_instance(uri)?;
    state
        .entity_query
        .query_ids(&state.live_target, &compiled, window)
        .await
        .with_entity_map_instance(uri)
}

/// Create the map an entity query selects, over either binding (clause 5.14.4.4).
async fn create_from_entity_query(
    state: &Arc<EntityMapRouteServices>,
    query: &AdmittedEntityQuery,
    window: &PageWindow,
    rendering: &CreationRendering<'_>,
    triggering: TriggeringRequest<'_>,
) -> Result<Response, ProblemResponse> {
    let registration_filters = registration_filters(state, EntityMapQuery::Entities(query), rendering).await?;
    let written = state
        .entity_query
        .compile_query_cached(query, rendering.context, state.entity_query.language_targeting())
        .await
        .with_entity_map_instance(rendering.uri)?;
    let fingerprint = under_follow_up_context(rendering.context, |context| {
        fingerprint_of(FingerprintedRequest::QueryEntities {
            selection: &written.selection,
            csf: registration_filters.csf(),
            inputs: &FollowUpInputs::of_entity_query(query, context),
        })
    })
    .with_entity_map_instance(rendering.uri)?;
    let split = state.forwarding.split_entities(query.split_entities);
    let local_ids = local_entity_ids(state, query, window, split, rendering).await?;
    create_map(
        state,
        MapCreation {
            local_ids,
            lifetime: query.entity_map_lifetime.as_ref(),
            fingerprint,
            filters: registration_filters,
            query: EntityMapQuery::Entities(query),
            local: query.is_local(),
        },
        rendering,
        triggering,
    )
    .await
}

/// Create the map a temporal query selects, over either binding (clause 5.14.5.4).
async fn create_from_temporal_query(
    state: &Arc<EntityMapRouteServices>,
    params: &AdmittedTemporalRequest,
    window: &PageWindow,
    rendering: &CreationRendering<'_>,
    triggering: TriggeringRequest<'_>,
) -> Result<Response, ProblemResponse> {
    let registration_filters = registration_filters(state, EntityMapQuery::TemporalEntities(params), rendering).await?;
    let written = state
        .temporal
        .compile_temporal_query(
            params,
            QueryReading {
                context: rendering.context,
                language_targeting: state.temporal.language_targeting(),
            },
            AttrsAdmission::ReifiedScopeAdmitted,
        )
        .await
        .with_entity_map_instance(rendering.uri)?;
    let fingerprint = under_follow_up_context(rendering.context, |context| {
        fingerprint_of(FingerprintedRequest::QueryTemporal {
            query: &written,
            csf: registration_filters.csf(),
            inputs: &FollowUpInputs::of_temporal(params, context),
        })
    })
    .with_entity_map_instance(rendering.uri)?;
    // Table 6.18.3.2-1: the temporal window, `timeproperty` and `lastN` bound
    // the candidates the same way they bound a temporal query.
    let local_ids = state
        .temporal
        // Clause 5.14.5.4: the map being created fixes what this request
        // matched, identifiers included.
        .query_ids(
            &state.live_target,
            params,
            window,
            QueryReading {
                context: rendering.context,
                language_targeting: state.temporal.language_targeting(),
            },
            CandidateListing {
                identifiers: RequestedIdentifiers::Narrow,
                filters: candidate_filters(state.forwarding.split_entities(params.split_entities), params.execution_scope()),
                contributed: ContributedEntities::default(),
            },
        )
        .await
        .with_entity_map_instance(rendering.uri)?;
    create_map(
        state,
        MapCreation {
            local_ids,
            lifetime: params.entity_map_lifetime.as_ref(),
            fingerprint,
            filters: registration_filters,
            query: EntityMapQuery::TemporalEntities(params),
            local: params.is_local(),
        },
        rendering,
        triggering,
    )
    .await
}

/// GET /ngsi-ld/v1/entityMaps: create an entity map from query entities (section 5.14.4, section 6.34.3.1).
pub(crate) async fn create_from_query(
    tenant_state::ExistingTenantState(state): EntityMapTenantState,
    accept: AcceptFormatNoGeo,
    NgsiLdRequestEnvelope { uri, incoming_via, headers }: NgsiLdRequestEnvelope,
    ResponseContextRequest { context, api_root, ceiling: _ }: ResponseContextRequest,
    prefer: PreferHeader,
    pagination: RequestPagination,
    EntityQuery(query): EntityQuery,
) -> Result<Response, ProblemResponse> {
    let context = admit_user_context(state.entity_query.engine(), SubmittedContext::from(context))
        .await
        .with_entity_map_instance(&uri)?;
    let query = validate_entity_map_query(query, state.entity_query.filter_admission(), accept.media_type(), &uri)?;
    let window = membership_window(&pagination, &query.page, &query.ordering, &uri)?;
    create_from_entity_query(
        &state,
        &query,
        &window,
        &CreationRendering::builder()
            .context(&context)
            .accept(accept)
            .prefer(prefer)
            .uri(&uri)
            .api_root(&api_root)
            .build(),
        TriggeringRequest {
            via: incoming_via.as_ref(),
            headers: Some(&headers),
        },
    )
    .await
}

/// POST /ngsi-ld/v1/entityMaps: create an entity map from query body (section 5.14.4, section 6.34.3.2).
pub(crate) async fn create_from_query_post(
    tenant_state::ExistingTenantState(state): EntityMapTenantState,
    accept: AcceptFormatNoGeo,
    NgsiLdRequestEnvelope { uri, incoming_via, headers }: NgsiLdRequestEnvelope,
    api_root: ApiRoot,
    prefer: PreferHeader,
    pagination: RequestPagination,
    BodyOnlyQuery(JsonLd { body, context }): BodyOnlyQuery,
) -> Result<Response, ProblemResponse> {
    // Clause 6.3.5: the query is read against the one context the body
    // extractor resolved, admitted first (clause 5.5.7).
    let context = admit_user_context(state.entity_query.engine(), context).await.with_entity_map_instance(&uri)?;
    let body = body.admitted(&context).await?;
    let query = EntityQueryParameters::try_from(body).with_entity_map_instance(&uri)?;
    let query = validate_entity_map_query(query, state.entity_query.filter_admission(), accept.media_type(), &uri)?;
    let window = membership_window(&pagination, &query.page, &query.ordering, &uri)?;
    create_from_entity_query(
        &state,
        &query,
        &window,
        &CreationRendering::builder()
            .context(&context)
            .accept(accept)
            .prefer(prefer)
            .uri(&uri)
            .api_root(&api_root)
            .build(),
        TriggeringRequest {
            via: incoming_via.as_ref(),
            headers: Some(&headers),
        },
    )
    .await
}

/// GET /ngsi-ld/v1/temporal/entityMaps: create an entity map from temporal query (section 5.14.5, section 6.35.3.1).
pub(crate) async fn create_temporal_from_query(
    tenant_state::ExistingTenantState(state): EntityMapTenantState,
    accept: AcceptFormatNoGeo,
    NgsiLdRequestEnvelope { uri, incoming_via, headers }: NgsiLdRequestEnvelope,
    ResponseContextRequest { context, api_root, ceiling: _ }: ResponseContextRequest,
    prefer: PreferHeader,
    pagination: RequestPagination,
    AdmittedTemporalQuery { params, .. }: AdmittedTemporalQuery<TemporalExtensionGate>,
) -> Result<Response, ProblemResponse> {
    let context = admit_user_context(state.entity_query.engine(), SubmittedContext::from(context))
        .await
        .with_entity_map_instance(&uri)?;
    let params = validate_temporal_entity_map_query(params, state.temporal.linked_retrieval(), state.temporal.filter_admission(), &uri)?;
    let window = membership_window(&pagination, &params.page, &params.ordering, &uri)?;
    create_from_temporal_query(
        &state,
        &params,
        &window,
        &CreationRendering::builder()
            .context(&context)
            .accept(accept)
            .prefer(prefer)
            .uri(&uri)
            .api_root(&api_root)
            .build(),
        TriggeringRequest {
            via: incoming_via.as_ref(),
            headers: Some(&headers),
        },
    )
    .await
}

/// POST /ngsi-ld/v1/temporal/entityMaps: create an entity map from temporal query body (section 5.14.5, section 6.35.3.2).
pub(crate) async fn create_temporal_from_query_post(
    tenant_state::ExistingTenantState(state): EntityMapTenantState,
    accept: AcceptFormatNoGeo,
    NgsiLdRequestEnvelope { uri, incoming_via, headers }: NgsiLdRequestEnvelope,
    api_root: ApiRoot,
    prefer: PreferHeader,
    pagination: RequestPagination,
    AdmittedTemporalPostQuery { body, url, admission, context }: AdmittedTemporalPostQuery<TemporalExtensionGate, EmptyParams>,
) -> Result<Response, ProblemResponse> {
    // Clause 6.3.5: the query is read against the one context the body
    // extractor resolved, admitted first (clause 5.5.7).
    let context = admit_user_context(state.entity_query.engine(), context).await.with_entity_map_instance(&uri)?;
    let body = body.admitted(&context).await?;
    let params = admitted_body_parameters(body, url, &admission).map_err(|report| ProblemResponse::classified(report, uri.clone()))?;
    let params = validate_temporal_entity_map_query(params, state.temporal.linked_retrieval(), state.temporal.filter_admission(), &uri)?;
    let window = membership_window(&pagination, &params.page, &params.ordering, &uri)?;
    create_from_temporal_query(
        &state,
        &params,
        &window,
        &CreationRendering::builder()
            .context(&context)
            .accept(accept)
            .prefer(prefer)
            .uri(&uri)
            .api_root(&api_root)
            .build(),
        TriggeringRequest {
            via: incoming_via.as_ref(),
            headers: Some(&headers),
        },
    )
    .await
}
