//! The query-string binding of "Query Temporal Evolution of Entities"
//! (clause 6.18.3.2), and the request both bindings hand the operation.
//!
//! Clause 6.24.1 says of the POST binding of clause 6.24.3.1 that "the
//! behaviour of this clause mirrors the one in clause 6.18.3.2", so once a
//! binding has decoded the query the two are one [`TemporalQueryRequest`], which
//! [`crate::temporal::query::run`] runs.

use crate::{
    extension_gate::TemporalExtensionGate,
    request_context_admission::admit_request_context,
    state::TemporalRouteServices,
    temporal::{
        AcceptFormatNoGeo,
        NgsiLdProtocolHeaders,
        NgsiLdRequestEnvelope,
        ProblemResponse,
        Response,
        TemporalQueryParameters,
        TenantState,
        query::{
            followed_query::{FollowedQuery, followed_query},
            page::PageSource,
            run,
        },
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_extraction::{
    admitted_temporal_query::AdmittedTemporalQuery,
    api_root::ApiRoot,
    context_target,
    pagination_policy::RequestPagination,
    response_context_request::ResponseContextRequest,
    temporal_query_source::TemporalQuerySource,
};
use andromeda_jsonld::user_context_admission::{AdmittedContext, SubmittedContext};
use andromeda_ngsi_ld_render::page_ceiling::PageByteCeiling;
use andromeda_posted_query::posted_query::PostedQuery;
use axum::http::{HeaderMap, Uri};
use std::sync::Arc;
use typed_builder::TypedBuilder;

/// One "Query Temporal Evolution of Entities" as its binding decoded it.
///
/// Everything here is what the operation needs and nothing is specific to the
/// binding that supplied it: the query string binding of clause 6.18.3.2 fills
/// [`TemporalQueryRequest::params`] from the URL, the POST binding of clause
/// 6.24.3.1 fills it from the clause 5.2.23 body, and from there on the two are
/// the same request.
#[derive(TypedBuilder)]
pub(crate) struct TemporalQueryRequest {
    /// The tenant-scoped capabilities the query runs against.
    pub(crate) services: Arc<TemporalRouteServices>,
    /// The context branch the query reads.
    pub(crate) target: ContextTarget,
    /// The representation the response was negotiated to (clause 6.3.4).
    pub(crate) accept: AcceptFormatNoGeo,
    /// The clause 6.3.x protocol headers: the `NGSILD-EntityMap` the request
    /// runs under, the `Via` chain it arrived with, and the extension headers
    /// that add to the query.
    pub(crate) protocol: NgsiLdProtocolHeaders,
    /// The URI the client addressed, which names the `instance` of every
    /// problem the operation reports and anchors its pagination links.
    pub(crate) uri: Uri,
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
    pub(crate) params: TemporalQueryParameters,
    /// The element page the query answers with, decided by the broker's
    /// pagination policy from the query and from what the clause 6.3.10
    /// pointers to the neighbouring pages are built over: the request URI of
    /// the query-string binding, or the posted query the broker holds.
    pub(crate) page: PageSource,
    /// The query a client sent by POST on this request, which the broker holds
    /// when its page points at another page; absent on the query-string
    /// binding, whether the query is written in the URL or followed by a
    /// pointer.
    #[builder(default = None)]
    pub(crate) posted: Option<Box<PostedQuery>>,
    /// The most bytes the page may render to.
    pub(crate) ceiling: PageByteCeiling,
}

/// GET /ngsi-ld/v1/temporal/entities: Query Temporal Evolution of Entities
/// carried in the request's query string (clause 6.18.3.2), or held by the
/// broker for a followed pointer of a query sent by POST.
///
/// # Errors
///
/// The classified refusal of a grouping the deployment does not enable, and
/// every failure clause 5.7.4 raises while the query runs.
pub(crate) async fn query(
    context_target::ExistingTargetedTenantState { services, target, snapshot: _ }: TenantState,
    accept: AcceptFormatNoGeo,
    NgsiLdRequestEnvelope { uri, incoming_via: _, headers }: NgsiLdRequestEnvelope,
    ResponseContextRequest { context, api_root, ceiling }: ResponseContextRequest,
    protocol: NgsiLdProtocolHeaders,
    pagination: RequestPagination,
    source: TemporalQuerySource<TemporalExtensionGate>,
) -> Result<Response, ProblemResponse> {
    let (context, params, page) = match source {
        TemporalQuerySource::Query(admitted) => {
            let AdmittedTemporalQuery { params, .. } = *admitted;
            // Clause 5.5.7: the request `@context` is admitted before the
            // query is forwarded or anything is expanded against it.
            let context = admit_request_context(services.temporal.engine(), SubmittedContext::from(context), &uri).await?;
            // Clause 6.18.3.2 carries the whole query in the request URI, so a
            // pointer built from it retrieves the next page on its own. The page
            // is decided once the query is compiled, under its identity.
            (context, params, PageSource::OverRequestUri(pagination))
        }
        TemporalQuerySource::Posted { reference, admission } => {
            let FollowedQuery { context, params, page } = followed_query(&services, reference, &admission, &context, pagination, &uri).await?;
            (context, params, PageSource::Decided(page))
        }
    };
    // Boxed: a temporal query parameter set is wide enough that the operation's
    // future overflows the task-local budget the `large_futures` lint guards.
    Box::pin(run(TemporalQueryRequest::builder()
        .services(services)
        .target(target)
        .accept(accept)
        .protocol(protocol)
        .uri(uri)
        .api_root(api_root)
        .headers(headers)
        .context(context)
        .params(params)
        .page(page)
        .ceiling(ceiling)
        .build()))
    .await
}
