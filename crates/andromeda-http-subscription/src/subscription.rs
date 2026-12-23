//! Handlers for the `/subscriptions` endpoints.

use crate::{
    create_admission::{AdmittedCreate, admitted_create},
    error::SubscriptionResultExt,
    listing::ListingRequest,
    state::{SubscriptionTenantState, SubscriptionTenantStateOrCreate},
};
use andromeda_http_context_registry::response_rendering::ResponseContextSource;
use andromeda_http_extraction::{
    accept::AcceptFormatNoGeo,
    api_root::ApiRoot,
    context::ContextUrl,
    context_target::ExistingTargetedTenantState,
    jsonld::JsonLd,
    pagination_policy::RequestPagination,
    path_segment::SubscriptionId,
    prefer::PreferHeader,
    query::ValidatedQuery,
    resource_location::{ResourceCollection, ResourceLocator},
    response_context_request::ResponseContextRequest,
    typed_path::TypedPath,
    via::IncomingVia,
};
use andromeda_http_headers::via::Via;
use andromeda_http_response::{problem_response::ProblemResponse, rendered_response::RenderedResponse, single::NgsiLdResponse};
use andromeda_jsonld::user_context_admission::admit_user_context;
use andromeda_ngsi_ld_lexicon::context_source_pseudonym::ContextSourcePseudonym;
use andromeda_ngsi_ld_model::subscription_request::SubscriptionRequest;
use andromeda_ngsi_ld_render::subscription::SubscriptionView;
use andromeda_ngsi_ld_request::{empty::EmptyParams, subscription_listing::SubscriptionListParams, sys_attrs_parameters::SysAttrsParams};
use andromeda_subscription::{subscription_context::SubscriptionContext, subscription_listing::SubscriptionListing};
use axum::{
    extract::OriginalUri,
    http::StatusCode,
    response::{IntoResponse, Response},
};

/// POST /ngsi-ld/v1/subscriptions: create a new subscription. A tenant that
/// does not exist is created, once the request is admitted.
pub(crate) async fn create(
    // Clause 6.3.20: the operation defines no parameter, so any is an
    // `InvalidRequest`; it is read first, before the tenant is resolved.
    ValidatedQuery(EmptyParams {}): ValidatedQuery<EmptyParams>,
    tenant: SubscriptionTenantStateOrCreate,
    OriginalUri(uri): OriginalUri,
    api_root: ApiRoot,
    IncomingVia(incoming_via): IncomingVia,
    locator: ResourceLocator,
    JsonLd { body, context }: JsonLd<SubscriptionRequest>,
) -> Result<Response, ProblemResponse> {
    let ExistingTargetedTenantState { services: state, target, .. } = tenant
        .admitted(async |admission| admitted_create(&admission.subscriptions, body.clone(), context.clone(), &uri).await.map(drop))
        .await?;
    let AdmittedCreate { context, admitted } = admitted_create(&state.admission.subscriptions, body, context, &uri).await?;
    let service = &state.subscriptions;
    // Table 6.3.18-2: the created subscription must not forward a companion copy
    // back to any context source its request already passed through.
    let encountered_sources = pseudonyms_of(incoming_via.as_ref());

    let id = service
        .create(
            &target,
            admitted,
            SubscriptionContext::Request {
                context: &context,
                host: &state.context_hosting.for_request(&api_root),
            },
            &encountered_sources,
        )
        .await
        .with_subscription_instance(&uri)?;

    Ok(locator.locate(StatusCode::CREATED.into_response(), ResourceCollection::Subscriptions, &id))
}

/// GET /ngsi-ld/v1/subscriptions/{subscription_id}: retrieve a subscription.
pub(crate) async fn get(
    ExistingTargetedTenantState { services: state, target, .. }: SubscriptionTenantState,
    OriginalUri(uri): OriginalUri,
    api_root: ApiRoot,
    accept: AcceptFormatNoGeo,
    ContextUrl(context): ContextUrl,
    TypedPath(SubscriptionId(subscription_id)): TypedPath<SubscriptionId>,
    ValidatedQuery(params): ValidatedQuery<SysAttrsParams>,
) -> Result<Response, ProblemResponse> {
    let service = &state.subscriptions;
    let options = params.parse_options().with_subscription_instance(&uri)?;

    let subscription = service
        .get_for_response(&target, &subscription_id, &context)
        .await
        .with_subscription_instance(&uri)?;
    let view = SubscriptionView::of(&subscription, options.sys_attrs);

    // Clause 6.3.5: a GET is rendered under the context its `Link` header
    // names, or the default context. The subscription's own `jsonldContext`
    // governs its notifications (clause 5.8.1.4), not this response, and it
    // stays in the clause 5.2.12 document as a member.
    let ready = ResponseContextSource::new(&state.engine, &context, &state.context_hosting, &api_root)
        .start_rendering_normalized(accept.media_type(), PreferHeader::default().rendering_preferences())
        .await
        .with_subscription_instance(&uri)?
        .with_body(&view);
    let rendered = RenderedResponse::resource(ready).with_subscription_instance(&uri)?;
    Ok(NgsiLdResponse::ok(rendered).into_response())
}

/// GET /ngsi-ld/v1/subscriptions: query subscriptions.
pub(crate) async fn query(
    ExistingTargetedTenantState { services: state, target, .. }: SubscriptionTenantState,
    OriginalUri(uri): OriginalUri,
    accept: AcceptFormatNoGeo,
    ResponseContextRequest { context, api_root, ceiling }: ResponseContextRequest,
    pagination: RequestPagination,
    ValidatedQuery(params): ValidatedQuery<SubscriptionListParams>,
) -> Result<Response, ProblemResponse> {
    let service = &state.subscriptions;
    let listing = ListingRequest::of(pagination, &params, &uri)?;
    let SubscriptionListing {
        subscriptions,
        total,
        boundary,
        reach,
    } = service
        .list_for_response(&target, &listing.window, &context)
        .await
        .with_subscription_instance(&uri)?;
    let views: Vec<SubscriptionView<'_>> = subscriptions
        .iter()
        .map(|subscription| SubscriptionView::of(subscription, listing.options.sys_attrs))
        .collect();

    let ready = ResponseContextSource::new(&state.engine, &context, &state.context_hosting, &api_root)
        .start_rendering_normalized(accept.media_type(), PreferHeader::default().rendering_preferences())
        .await
        .with_subscription_instance(&uri)?
        .with_page(&views, ceiling);
    let rendered = RenderedResponse::resource(ready).with_subscription_instance(&uri)?;
    listing.respond(rendered, total, boundary, reach, &uri, accept.media_type())
}

/// The context sources a request passed through on its way here, as its `Via`
/// chain names them (clause 6.3.18).
fn pseudonyms_of(incoming_via: Option<&Via>) -> Vec<ContextSourcePseudonym> {
    incoming_via.into_iter().flat_map(Via::pseudonyms).cloned().collect()
}

/// PATCH /ngsi-ld/v1/subscriptions/{subscription_id}: update a subscription.
pub(crate) async fn update(
    // Clause 6.3.20: the operation defines no parameter, so any is an `InvalidRequest`.
    ValidatedQuery(EmptyParams {}): ValidatedQuery<EmptyParams>,
    ExistingTargetedTenantState { services: state, target, .. }: SubscriptionTenantState,
    OriginalUri(uri): OriginalUri,
    IncomingVia(incoming_via): IncomingVia,
    TypedPath(SubscriptionId(subscription_id)): TypedPath<SubscriptionId>,
    JsonLd { body, context }: JsonLd<SubscriptionRequest>,
) -> Result<Response, ProblemResponse> {
    let context = admit_user_context(&state.engine, context).await.with_subscription_instance(&uri)?;
    let request = body.admitted(&context).await?;
    let service = &state.subscriptions;

    service
        .update(&target, &subscription_id, request, &context, &pseudonyms_of(incoming_via.as_ref()))
        .await
        .with_subscription_instance(&uri)?;

    Ok(StatusCode::NO_CONTENT.into_response())
}

/// DELETE /ngsi-ld/v1/subscriptions/{subscription_id}: delete a subscription.
pub(crate) async fn delete(
    // Clause 6.3.20: the operation defines no parameter, so any is an `InvalidRequest`.
    ValidatedQuery(EmptyParams {}): ValidatedQuery<EmptyParams>,
    ExistingTargetedTenantState { services: state, target, .. }: SubscriptionTenantState,
    OriginalUri(uri): OriginalUri,
    TypedPath(SubscriptionId(subscription_id)): TypedPath<SubscriptionId>,
) -> Result<Response, ProblemResponse> {
    let service = &state.subscriptions;
    service.delete(&target, &subscription_id).await.with_subscription_instance(&uri)?;

    Ok(StatusCode::NO_CONTENT.into_response())
}
