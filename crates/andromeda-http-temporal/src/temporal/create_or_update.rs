//! HTTP handling for temporal create or update (clause 5.6.11).

use crate::{
    forwarded_evolution_content::forwarded_content,
    request_context_admission::admit_request_context,
    temporal::{
        CreateOrUpdateResult,
        ForwardProvisionRequest,
        ForwardingOperation,
        HeaderMap,
        IncomingVia,
        IntoResponse,
        JsonLd,
        LocalOnlyParams,
        LocalOutcome,
        Method,
        OriginalUri,
        ProblemResponse,
        ProvisionResource,
        Response,
        ResultInstanceExt,
        StatusCode,
        TemporalError,
        TenantStateOrCreate,
        TriggeringRequest,
        ValidatedQuery,
        classify_temporal_error,
        collect_proxied_attrs,
        provision_response,
    },
    written_evolution_admission::admit_written_evolution,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_federation::written_part::WrittenPart;
use andromeda_http_extraction::{
    context_target::ExistingTargetedTenantState,
    resource_location::{ResourceCollection, ResourceLocator},
    submitted_body::SubmittedBody,
};
use andromeda_jsonld::user_context_admission::{AdmittedContext, SubmittedContext};
use andromeda_ngsi_ld_model::temporal::written_temporal_entity::WrittenTemporalEntity;
use andromeda_ngsi_ld_query::{name_stage::Written, type_selection::TypeSelection};
use andromeda_ngsi_ld_request::query_narrowing::ExecutionScope;
use andromeda_temporal::{admitted_evolution::AdmittedEvolution, temporal_write_admission::TemporalWriteAdmission};
use axum::http::Uri as HttpUri;

/// A Create or Update Temporal Evolution the clause 5.5.4 screening admitted.
struct AdmittedTemporalWrite {
    /// The user `@context` the request was admitted under.
    context: AdmittedContext,
    /// The first type the evolution names, as written, by which the
    /// registrations of a request whose scope may reach context sources are
    /// matched (clause 5.6.11.4); `None` for a request kept local.
    entity_type: Option<TypeSelection<Written>>,
    /// The evolution as the write records it and the registrations read it.
    evolution: AdmittedEvolution,
}

/// Run every validation Create or Update Temporal Evolution runs before it
/// reads or writes the store, with `admission`: the user `@context`, the body
/// read under it, its keys, and the clause 5.5.4 screening of the evolution.
/// The written type is kept for a request whose `scope` may reach context
/// sources.
///
/// # Errors
///
/// Returns the refusal of the context, of the body, or of the evolution.
async fn admitted_write(
    admission: &TemporalWriteAdmission,
    body: SubmittedBody<WrittenTemporalEntity>,
    context: SubmittedContext,
    scope: ExecutionScope,
    uri: &HttpUri,
) -> Result<AdmittedTemporalWrite, ProblemResponse> {
    // Clause 5.5.4 judges the payload "according to the @context", so the
    // context is admitted before anything is read under it (clause 5.5.7).
    let context = admit_request_context(admission.engine(), context, uri).await?;
    let payload = body.admitted(&context).await?;
    admit_written_evolution(&payload, context.terms().key_terms(), uri)?;
    let entity_type = match scope {
        ExecutionScope::Local => None,
        // clone: the one-type selector owns the type it names, and the screening consumes the payload
        ExecutionScope::Distributed => payload
            .type_
            .as_ref()
            .and_then(|types| types.iter().next())
            .map(|name| TypeSelection::single(name.clone())),
    };
    let evolution = admission.admit(payload, &context).await.with_instance(uri)?;
    Ok(AdmittedTemporalWrite {
        context,
        entity_type,
        evolution,
    })
}

/// The response a local create-or-update answers with: 201 with the new
/// evolution's location, or 204 (clause 5.6.11.5).
fn success_response(locator: &ResourceLocator, result: &Result<CreateOrUpdateResult, TemporalError>) -> Response {
    match result {
        Ok(CreateOrUpdateResult::Created(id)) => locator.locate(StatusCode::CREATED.into_response(), ResourceCollection::TemporalEntities, id),
        Ok(CreateOrUpdateResult::Updated) | Err(_) => StatusCode::NO_CONTENT.into_response(),
    }
}

/// Create or Update Temporal Evolution of an Entity (clause 5.6.11): 201 with
/// the `Location` when the entity was created, 204 when it was updated, 207 with
/// the clause 5.2.16 result when only some part succeeded. A tenant that does
/// not exist is created, once the request is admitted.
///
/// Clause 5.6.11.4 opens with the clause 5.5.4 validation of the whole
/// evolution and forwards only afterwards, so an evolution this broker refuses
/// reaches no context source, whichever attributes a registration claims.
pub(crate) async fn create_or_update(
    // Clause 6.3.20: the parameters are read first, before the tenant is
    // resolved, so an undefined one is an `InvalidRequest` on any tenant.
    ValidatedQuery(params): ValidatedQuery<LocalOnlyParams>,
    tenant: TenantStateOrCreate,
    OriginalUri(uri): OriginalUri,
    IncomingVia(incoming_via): IncomingVia,
    headers: HeaderMap,
    locator: ResourceLocator,
    JsonLd { body, context }: JsonLd<WrittenTemporalEntity>,
) -> Result<Response, ProblemResponse> {
    let scope = ExecutionScope::of_flag(params.local);
    let ExistingTargetedTenantState {
        services: state,
        target,
        snapshot: _,
    } = tenant
        .admitted(async |admission| {
            admitted_write(admission, body.clone(), context.clone(), ExecutionScope::Local, &uri)
                .await
                .map(drop)
        })
        .await?;
    let service = &state.temporal;
    let AdmittedTemporalWrite {
        context,
        entity_type,
        evolution,
    } = admitted_write(service.write_admission(), body, context, scope, &uri).await?;

    let ExecutionScope::Distributed = scope else {
        let result = service.create_or_update(&target, evolution, RegistrationFence::Unfenced).await;
        let success = success_response(&locator, &result);
        result.with_instance(&uri)?;
        return Ok(success);
    };

    // Clause 5.6.11.4 matches registrations by the evolution's id and type.
    let entity_id = evolution.entity_id().clone(); // clone: the answer names the entity after its evolution is recorded
    let request = ForwardProvisionRequest {
        resource: ProvisionResource::TemporalEntities,
        entity_id: &entity_id,
        entity_type_selector: entity_type.as_ref(),
        part: WrittenPart::Whole,
        dataset: None,
        method: Method::POST,
        context: &context,
        operation: ForwardingOperation::UpsertTemporalEntity,
        query_string: None,
        triggering: TriggeringRequest {
            via: incoming_via.as_ref(),
            headers: Some(&headers),
        },
    };
    let plan = state.forwarding.plan_provision(&target, &request).await.with_instance(&uri)?;
    let fence = plan.fence();
    // The registrations the plan sends the evolution to read the expansion the
    // screening made; a write no registration covers hands them nothing.
    let document = plan.reads_payload().then(|| evolution.forwardable());
    let forwarded = state
        .forwarding
        .execute_provision(plan, &request, document.as_ref().map(forwarded_content))
        .await
        .with_instance(&uri)?;
    // The local phase takes the evolution's documents back once no
    // registration reads them, so narrowing it copies nothing.
    drop(document);

    // Clause 5.6.11.4: the attributes proxied registrations cover leave the
    // evolution; whatever remains creates or updates it here.
    let remainder = evolution.without_claimed(&collect_proxied_attrs(&forwarded));
    let (local, success) = if forwarded.is_empty() || remainder.has_attributes() {
        let result = service.create_or_update(&target, remainder, fence).await;
        let success = success_response(&locator, &result);
        (LocalOutcome::processed(result, classify_temporal_error), success)
    } else {
        (LocalOutcome::NothingRemained, StatusCode::NO_CONTENT.into_response())
    };
    provision_response(&entity_id, &forwarded, &local, success, &uri)
}
