//! HTTP handling for the query entity operation.
//!
//! The operation has two HTTP bindings. Clause 6.4.3.2 carries the query in a
//! query string, clause 6.23.3.1 carries it in a clause 5.2.23 body, and clause
//! 6.23.1 says of the latter that "the behaviour of this clause mirrors the one
//! in clause 6.4.3.2". They therefore differ only in how the query reaches the
//! broker: once it has been decoded, [`run`] is the operation, and both
//! bindings hand it the same [`EntityQueryRequest`].

use crate::{
    entity::{
        AcceptFormat,
        EntityResultExt,
        EntityTenantState,
        NgsiLdProtocolHeaders,
        NgsiLdRequestEnvelope,
        ProblemResponse,
        RequestProjection,
        Response,
        followed_query::{FollowedQuery, followed_query},
        query_admission::{AdmittedQuery, admit_request},
        query_answering::PageAnswering,
        query_assembled_page::{AssembledRead, answer_assembled_page},
        query_binding::QueryBinding,
        query_forwarding::QueryForwarding,
        query_page::{QueryPage, requested_window},
        query_streamed_page::{StreamedRead, answer_streamed_page},
        split_reading::SplitReading,
    },
    state::EntityRouteServices,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::query::local_read::LocalRead;
use andromeda_federation::split_entities::SplitEntities;
use andromeda_http_extraction::{
    api_root::ApiRoot,
    context_target,
    entity_query_source::EntityQuerySource,
    pagination_policy::RequestPagination,
    response_context_request::ResponseContextRequest,
};
use andromeda_http_response::page_pointing::PagePointing;
use andromeda_jsonld::user_context_admission::{AdmittedContext, SubmittedContext, admit_user_context};
use andromeda_linked_retrieval::join::RetrievingJoin;
use andromeda_ngsi_ld_query::{candidate_filters::CandidateFilters, entity_selection::ConsideredEntities};
use andromeda_ngsi_ld_render::page_ceiling::PageByteCeiling;
use andromeda_ngsi_ld_request::{geometry_media_type::require_geojson_for_geometry_property, query::entity::parameters::EntityQueryParameters};
use axum::http::{HeaderMap, Uri as HttpUri};
use futures::future::OptionFuture;
use std::sync::Arc;
use typed_builder::TypedBuilder;

/// One "Query Entities" as its binding decoded it.
///
/// Everything here is what the operation needs and nothing is specific to the
/// binding that supplied it: the query string binding of clause 6.4.3.2 fills
/// [`EntityQueryRequest::query`] from the URL, the POST binding of clause
/// 6.23.3.1 fills it from the clause 5.2.23 body, and from there on the two are
/// the same request.
#[derive(TypedBuilder)]
pub(crate) struct EntityQueryRequest {
    /// The tenant-scoped capabilities the query runs against.
    pub(crate) services: Arc<EntityRouteServices>,
    /// The context branch the query reads.
    pub(crate) target: ContextTarget,
    /// The representation the response was negotiated to (clause 6.3.4).
    pub(crate) accept: AcceptFormat,
    /// The clause 6.3.x protocol headers: the `NGSILD-EntityMap` the request
    /// runs under, the `Via` chain it arrived with, and the extension headers
    /// that add to the query.
    pub(crate) protocol: NgsiLdProtocolHeaders,
    /// The URI the client addressed, which names the `instance` of every
    /// problem the operation reports and anchors its pagination links.
    pub(crate) uri: HttpUri,
    /// The `apiRoot` a wrapper the response `Link` names is served under.
    pub(crate) api_root: ApiRoot,
    /// The request's headers, replayed onto every forwarded copy so a
    /// registration's `contextSourceInfo` can pass one of them through
    /// (clause 6.3.19).
    pub(crate) headers: HeaderMap,
    /// The JSON-LD context the query's terms expand under (clause 6.3.5),
    /// admitted (clause 5.5.7).
    pub(crate) context: AdmittedContext,
    /// The query itself, in the raw form the binding decoded it to.
    pub(crate) query: EntityQueryParameters,
    /// Which binding decoded it, which decides how the query is forwarded, what
    /// the response's pointers to its neighbouring pages are built over, and
    /// whether the broker holds the query for them.
    pub(crate) binding: QueryBinding,
    /// How the broker pages its collections (clause 5.5.9), and the
    /// `@context` the query is paged under.
    pub(crate) pagination: RequestPagination,
    /// The most bytes the page may render to.
    pub(crate) ceiling: PageByteCeiling,
}

/// Query Entities through its query-string binding (clause 6.4.3.2), the
/// query written in the URL or held by the broker for a followed pointer of a
/// query sent by POST.
pub(crate) async fn query(
    context_target::ExistingTargetedTenantState { services, target, snapshot: _ }: EntityTenantState,
    accept: AcceptFormat,
    NgsiLdRequestEnvelope { uri, incoming_via: _, headers }: NgsiLdRequestEnvelope,
    ResponseContextRequest { context, api_root, ceiling }: ResponseContextRequest,
    protocol: NgsiLdProtocolHeaders,
    pagination: RequestPagination,
    source: EntityQuerySource,
) -> Result<Response, ProblemResponse> {
    let (context, query, binding, pagination) = match source {
        EntityQuerySource::Query(query) => {
            // Clause 5.5.7 addresses the request's `@context` on every
            // operation that expands one, so a query admits it before anything
            // is read under it.
            let context = admit_user_context(services.entity_query.engine(), SubmittedContext::from(context))
                .await
                .with_entity_instance(&uri)?;
            (context, *query, QueryBinding::QueryString, pagination)
        }
        EntityQuerySource::Posted(reference) => {
            let FollowedQuery { context, query, pagination } = followed_query(&services, reference, &context, pagination, &uri).await?;
            (context, query, QueryBinding::PostedReference, pagination)
        }
    };
    run(EntityQueryRequest::builder()
        .services(services)
        .target(target)
        .accept(accept)
        .protocol(protocol)
        .uri(uri)
        .api_root(api_root)
        .headers(headers)
        .context(context)
        .query(query)
        .binding(binding)
        .pagination(pagination)
        .ceiling(ceiling)
        .build())
    .await
}

/// Run "Query Entities" (clause 5.7.2) over a decoded request, whichever
/// binding decoded it.
///
/// # Errors
///
/// The classified failure of resolving the Entity Map the query runs under, of
/// reading the local entities, of merging what the context sources contributed,
/// of walking the clause 4.5.23 join, or of rendering the negotiated
/// representation; and the Table 6.4.3.2-3 `NotImplemented` answer when the one
/// source holding all of the data declined that representation.
pub(crate) async fn run(request: EntityQueryRequest) -> Result<Response, ProblemResponse> {
    let EntityQueryRequest {
        services: state,
        target,
        accept,
        protocol,
        uri,
        api_root,
        headers,
        context,
        query,
        binding,
        pagination,
        ceiling,
    } = request;
    Box::pin(async move {
        let service = &state.entity_query;
        let (mut query, admitted) = admit_request(&state, &target, &context, protocol, query, &binding, &uri).await?;
        let pagination = admitted.paged(pagination);
        // Clauses 5.7.2.4 and 6.3.4: refused before the store is read.
        require_geojson_for_geometry_property(query.geometry_property.as_ref(), accept.media_type()).with_entity_instance(&uri)?;

        let window = requested_window(&pagination, &query, binding.page_pointers()).with_entity_instance(&uri)?;

        let is_local = !target.permits_federation() || query.is_local();
        let split = state.forwarding.split_entities(query.split_entities);
        let candidates = if !is_local && split == SplitEntities::Split {
            CandidateFilters::Deferred
        } else {
            CandidateFilters::Applied
        };

        // Clause 5.5.14: an EntityMap "fixes the Entities to be considered for
        // subsequent requests based on it", so a request left considering none
        // (its identifiers and the map's do not intersect) has no entity for
        // any context source to hold, and contacting them could only widen the
        // answer the map fixes.
        let considers_nothing = matches!(ConsideredEntities::of_request(query.id.as_deref()), ConsideredEntities::NoEntity);

        // Forwarding reads the query as the client wrote it, so it runs before
        // the split-entities filters are held back from the local query below.
        let forwarding = (!is_local && !considers_nothing).then(|| QueryForwarding {
            forwarding: &state.forwarding,
            target: &target,
            uri: &uri,
            query: &query,
            admitted: &admitted,
            split,
            context: &context,
            headers: &headers,
            delivery: binding.delivery(),
        });
        let forwarded = OptionFuture::from(forwarding.as_ref().map(QueryForwarding::run)).await.transpose()?;

        // Clause 5.7.2.4: with `splitEntities`, `q`, the geoquery, `scopeQ` and
        // the Attribute list are decided on the merged entities rather than by
        // any one holder.
        let reading = SplitReading::of(&mut query, candidates, forwarded.as_ref());
        let pointing = PagePointing::new(binding.page_pointers(), pagination.context, pagination.query, pagination.pointed);
        let page = QueryPage::of(window, query.count, forwarded.as_ref(), pointing);

        // Clause 4.21: the request's `pick`/`omit` (or `attrs`) govern the
        // merged entities, which hold every member their sources returned, and,
        // through the list in force, every Linked Entity the traversal reaches
        // (clause 5.7.2.5). Both read it off the compilation the query already
        // ran, which has to outlive the join that borrows its terms.
        let request_projection = RequestProjection::of_query(service, &query, &context).await.with_entity_instance(&uri)?;
        let AdmittedQuery {
            fallback_language,
            prefer,
            map_use,
            opts,
            language,
            ..
        } = admitted;
        let local = reading.page_read(&query, &context, language.targeting, opts.sys_attrs);
        // Clauses 4.3.6.7 and 4.5.23.1: a hop of `q` also reaches what a context
        // source holds, an entity or a further part of one stored here, which
        // the store has to be told of before it selects, counts and pages.
        let mut hops = service.source_held_hops_of(&target, local, split).await.with_entity_instance(&uri)?;
        let followed = hops.take_reached();
        let hops = hops;
        let local = LocalRead { reached: Some(&hops), ..local };
        // A page is written as it is read unless something must see every
        // Entity of it first: an Entity a context source returned, the
        // `splitEntities` filters decided over the merge, or a clause 4.5.23
        // join walked from the whole page. A page whose `q` could not follow a
        // hop is put together too, where the warnings of an answer are written.
        let streamed = page
            .store_cut()
            .filter(|_| !reading.is_split() && RetrievingJoin::from_mode(query.join).is_none() && hops.failures().is_empty());
        let answering = PageAnswering {
            state: &state,
            target: &target,
            context: &context,
            api_root: &api_root,
            accept: &accept,
            preferences: prefer.rendering_preferences(),
            opts: &opts,
            fallback_language: fallback_language.as_ref(),
            query: &query,
            binding: &binding,
            page: &page,
            uri: &uri,
            ceiling,
        };
        if let Some(cut) = streamed {
            let read = StreamedRead {
                local,
                map_listing: reading.map_listing(local),
                projection: request_projection.projection(),
                forwarded,
                cut,
            };
            return answer_streamed_page(&answering, read, map_use, language.warning).await;
        }
        let read = AssembledRead {
            local,
            reading,
            projection: &request_projection,
            forwarded,
            followed,
        };
        answer_assembled_page(&answering, read, map_use, language.warning).await
    })
    .await
}
