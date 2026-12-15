//! HTTP handling for the batch update entity operation (clause 5.6.9).

use crate::{
    batch_payload_admission::{AdmittedBatchRequest, admitted_batch_entities},
    entity_operations::{
        AcceptFormatNoGeo,
        BatchBody,
        BatchOperationResult,
        BatchProvisionOperation,
        EntityResultExt,
        EntityTenantState,
        ForwardedBatch,
        IntoResponse,
        NgsiLdRequestEnvelope,
        OverwritePolicy,
        PreferHeader,
        ProblemResponse,
        RequestOverwritePolicy,
        Response,
        StatusCode,
        TriggeringRequest,
        UpdateParams,
        ValidatedQuery,
        apply_preference_applied,
        async_preference,
        batch_operation_result,
        classify_entity_error,
        forward_entities,
        local_remainder,
        merge_forwarded,
        multi_status_response,
    },
};
use andromeda_entity::write_kind::BatchUpdate;
use andromeda_federation::provision_batch::BatchForwarding;
use andromeda_http_extraction::context_target;
use andromeda_ngsi_ld_request::query_narrowing::ExecutionScope;

/// Batch Entity Update (clause 5.6.9): 204 when every entity was updated, 207
/// with the clause 5.2.16 result otherwise.
pub(crate) async fn batch_update(
    context_target::ExistingTargetedTenantState {
        services: state,
        target,
        snapshot: _,
    }: EntityTenantState,
    _accept: AcceptFormatNoGeo,
    NgsiLdRequestEnvelope { uri, incoming_via, .. }: NgsiLdRequestEnvelope,
    prefer: PreferHeader,
    ValidatedQuery(params): ValidatedQuery<UpdateParams>,
    batch_body: BatchBody,
) -> Result<Response, ProblemResponse> {
    let service = &state.entities;

    // Clause 5.6.9.4 runs clause 5.6.3 "for each of the NGSI-LD Entities
    // included in the input Array", and "if the Entity update failed, then a
    // new BatchEntityError shall be added to E containing the failed Entity ID
    // and the ProblemDetails associated": the clause 5.5.4 validation an entity
    // fails is that entity's failure, not the request's.
    let AdmittedBatchRequest {
        mut admitted,
        context: _,
        refused: mut entity_errors,
    } = admitted_batch_entities(service.write_admission(), BatchUpdate, &batch_body, &uri).await?;

    let requested = params.overwrite_policy().with_entity_instance(&uri)?;
    let overwrite = match requested {
        RequestOverwritePolicy::NoOverwrite => OverwritePolicy::Preserve,
        RequestOverwritePolicy::Overwrite => OverwritePolicy::Overwrite,
    };

    // Clause 6.3.9: only the non-default policy is a token to forward.
    let query_string = match requested {
        RequestOverwritePolicy::NoOverwrite => Some(format!("options={requested}")),
        RequestOverwritePolicy::Overwrite => None,
    };
    let triggering = TriggeringRequest {
        via: incoming_via.as_ref(),
        headers: Some(batch_body.headers()),
    };
    let BatchForwarding { results: forwarded, fence } = forward_entities(
        &state,
        &target,
        ForwardedBatch {
            scope: ExecutionScope::of_flag(params.local),
            operation: BatchProvisionOperation::Update(overwrite),
            query_string: query_string.as_deref(),
            triggering,
        },
        &admitted,
        &uri,
    )
    .await?;

    // Clause 5.6.9.4: the local phase updates what proxied registrations left.
    local_remainder(&mut admitted, &forwarded);
    let placement = service.side_effect_placement(&target, async_preference(prefer), admitted.len());
    let batch = service.batch_update(placement, admitted, overwrite, fence).await.with_entity_instance(&uri)?;
    let mut result: BatchOperationResult = batch_operation_result(batch.success, batch.errors, classify_entity_error);
    result.errors.append(&mut entity_errors);
    merge_forwarded(&mut result, &forwarded);

    if result.errors.is_empty() {
        Ok(apply_preference_applied(StatusCode::NO_CONTENT.into_response(), placement))
    } else {
        multi_status_response(&result, &uri, placement)
    }
}
