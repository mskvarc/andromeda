//! HTTP handling for temporal update attribute instance (clause 5.6.14).

use crate::{
    request_context_admission::admit_request_context,
    temporal::{
        ForwardProvisionRequest,
        ForwardingOperation,
        InstanceIdentity,
        IntoResponse,
        JsonLd,
        LocalOnlyParams,
        LocalOutcome,
        Method,
        NgsiLdRequestEnvelope,
        ProblemResponse,
        ProvisionResource,
        Response,
        ResultInstanceExt,
        StatusCode,
        TenantState,
        TriggeringRequest,
        TypedPath,
        ValidatedQuery,
        collect_proxied_attrs,
        local_temporal_outcome,
        provision_response,
    },
    written_evolution_admission::admit_written_instance,
};
use andromeda_federation::{forwarded_content::ForwardedContent, written_part::WrittenPart};
use andromeda_http_extraction::{
    context_target,
    path_segment::{AttrId, EntityId, InstanceId},
};
use andromeda_ngsi_ld_model::temporal::written_temporal_entity::WrittenTemporalEntity;

/// Modify Attribute instance in Temporal Evolution (clause 5.6.14): 204 when
/// every part succeeded, 207 with the clause 5.2.16 result when only some did.
pub(crate) async fn update_attr_instance(
    // Clause 6.3.20: the parameters are read first, before the tenant is
    // resolved, so an undefined one is an `InvalidRequest` on any tenant.
    ValidatedQuery(params): ValidatedQuery<LocalOnlyParams>,
    context_target::ExistingTargetedTenantState {
        services: state,
        target,
        snapshot: _,
    }: TenantState,
    NgsiLdRequestEnvelope { uri, incoming_via, headers }: NgsiLdRequestEnvelope,
    TypedPath((EntityId(id), AttrId(attr_id), InstanceId(instance_id))): TypedPath<(EntityId, AttrId, InstanceId)>,
    JsonLd { body, context }: JsonLd<WrittenTemporalEntity>,
) -> Result<Response, ProblemResponse> {
    // Clause 5.5.4 judges the payload "according to the @context", so the
    // context is admitted before anything is read under it (clause 5.5.7).
    let context = admit_request_context(state.temporal.engine(), context, &uri).await?;
    let payload = body.admitted(&context).await?;
    let service = &state.temporal;
    // Clause 4.5.7 carries an `instanceId` as a URI; which of the two stored
    // shapes it names is decided here, at the edge, so the store addresses one
    // identity column rather than searching both.
    let instance = InstanceIdentity::from_identifier(instance_id.clone()); // clone: a forwarded write names the instance as the client did
    // Clause 5.6.14.3: the body is an EntityTemporal Fragment naming one
    // Attribute with an Array of exactly one instance, screened before it is
    // forwarded, so a Context Source receives that shape and nothing else. The
    // seals clauses 4.5.3.2 and 4.5.3.3 prohibit, and a user `@context` clause
    // 5.5.7 refuses below the top level, are held to it as to any written
    // Temporal Evolution.
    admit_written_instance(&id, &payload, context.terms().key_terms(), &uri)?;

    if params.local.unwrap_or(false) {
        service
            .modify_attr_instance(&target, &id, &attr_id, &instance, payload, &context)
            .await
            .with_instance(&uri)?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let request = ForwardProvisionRequest {
        resource: ProvisionResource::TemporalEntities,
        entity_id: &id,
        entity_type_selector: None,
        part: WrittenPart::Instance {
            attribute: &attr_id,
            instance: &instance_id,
        },
        dataset: None,
        method: Method::PATCH,
        context: &context,
        operation: ForwardingOperation::UpdateTemporalAttributeInstance,
        query_string: None,
        triggering: TriggeringRequest {
            via: incoming_via.as_ref(),
            headers: Some(&headers),
        },
    };
    let plan = state.forwarding.plan_provision(&target, &request).await.with_instance(&uri)?;
    // The registrations the plan sends the fragment to read the document it
    // expands to; a write no registration covers expands nothing. The
    // admitted fragment includes only the new instance, so it holds no Scope
    // history.
    let document = if plan.reads_payload() {
        Some(service.forwardable_document(&payload, &context).await.with_instance(&uri)?)
    } else {
        None
    };
    let forwarded = state
        .forwarding
        .execute_provision(
            plan,
            &request,
            document.as_ref().map(|evolution| ForwardedContent::Entity(evolution.document())),
        )
        .await
        .with_instance(&uri)?;

    // Clause 5.6.14.4: an instance of an attribute a proxied registration
    // covers is modified at the source and needs no further processing.
    let local = if collect_proxied_attrs(&forwarded).is_empty() {
        local_temporal_outcome(
            service.modify_attr_instance(&target, &id, &attr_id, &instance, payload, &context).await,
            &forwarded,
        )
    } else {
        LocalOutcome::NothingRemained
    };
    provision_response(&id, &forwarded, &local, StatusCode::NO_CONTENT.into_response(), &uri)
}
