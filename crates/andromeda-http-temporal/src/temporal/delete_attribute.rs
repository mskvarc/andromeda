//! HTTP handling for temporal delete attribute (clause 5.6.13).

use crate::temporal::{
    ContextUrl,
    DeleteAttrParams,
    DeleteScope,
    ForwardProvisionRequest,
    ForwardingOperation,
    HeaderMap,
    IncomingVia,
    IntoResponse,
    LocalOutcome,
    Method,
    OriginalUri,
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
};
use andromeda_federation::{forwarded_write_query::forwarded_write_query, written_part::WrittenPart};
use andromeda_http_extraction::{
    context_target,
    path_segment::{AttrId, EntityId},
};

/// Delete Attribute from Temporal Evolution (clause 5.6.13): 204 when every
/// part succeeded, 207 with the clause 5.2.16 result when only some did.
pub(crate) async fn delete_attr(
    context_target::ExistingTargetedTenantState {
        services: state,
        target,
        snapshot: _,
    }: TenantState,
    OriginalUri(uri): OriginalUri,
    context: ContextUrl,
    TypedPath((EntityId(id), AttrId(attr_id))): TypedPath<(EntityId, AttrId)>,
    ValidatedQuery(params): ValidatedQuery<DeleteAttrParams>,
    IncomingVia(incoming_via): IncomingVia,
    headers: HeaderMap,
) -> Result<Response, ProblemResponse> {
    let service = &state.temporal;
    let context = context.into_inner();
    let delete_all = params.delete_all.unwrap_or(false);
    let scope = if delete_all { DeleteScope::All } else { DeleteScope::Single };

    if params.local.unwrap_or(false) {
        service
            .delete_attr(&target, &id, &attr_id, params.dataset_id.as_ref(), scope, &context)
            .await
            .with_instance(&uri)?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let query_string = forwarded_selection(&params);
    let forwarded = state
        .forwarding
        .forward_removal(
            &target,
            ForwardProvisionRequest {
                resource: ProvisionResource::TemporalEntities,
                entity_id: &id,
                entity_type_selector: None,
                part: WrittenPart::Attribute(&attr_id),
                // Clause 5.6.13.4: `deleteAll` removes every instance,
                // whatever `datasetId` names.
                dataset: params.dataset_id.as_ref().filter(|_| !delete_all),
                method: Method::DELETE,
                context: &context,
                operation: ForwardingOperation::DeleteTemporalAttribute,
                query_string: query_string.as_deref(),
                triggering: TriggeringRequest {
                    via: incoming_via.as_ref(),
                    headers: Some(&headers),
                },
            },
            None,
        )
        .await
        .with_instance(&uri)?;

    // Clause 5.6.13.4: an attribute a proxied registration covers is deleted
    // at the source and needs no further processing; an inclusive one is
    // deleted in both places.
    let local = if collect_proxied_attrs(&forwarded).is_empty() {
        local_temporal_outcome(
            service.delete_attr(&target, &id, &attr_id, params.dataset_id.as_ref(), scope, &context).await,
            &forwarded,
        )
    } else {
        LocalOutcome::NothingRemained
    };
    provision_response(&id, &forwarded, &local, StatusCode::NO_CONTENT.into_response(), &uri)
}

/// The query string that names the instances to delete at a context source
/// (Table 6.21.3.1-1), `None` for the default instance.
fn forwarded_selection(params: &DeleteAttrParams) -> Option<String> {
    forwarded_write_query([
        params.delete_all.unwrap_or(false).then(|| ("deleteAll", "true".to_owned())),
        params.dataset_id.as_ref().map(|dataset_id| ("datasetId", dataset_id.to_string())),
    ])
}

#[cfg(test)]
mod tests {
    use crate::temporal::{DeleteAttrParams, delete_attribute::forwarded_selection};
    use pct::form;

    /// The query string a context source is asked with, for the one the client sent.
    fn forwarded(sent: &str) -> Option<String> {
        let params: DeleteAttrParams = form::from_str(sent).expect("the client's parameters parse");
        forwarded_selection(&params)
    }

    /// A `datasetId` is a URI (clause 4.5.5), which may hold every delimiter of a query
    /// string, and it stays the value of its one parameter.
    #[test]
    fn a_dataset_id_with_query_delimiters_is_forwarded_as_one_value() {
        for selection in [
            "datasetId=urn%3Angsi-ld%3ADataset%3Aa%2Bb",
            "datasetId=urn%3Angsi-ld%3ADataset%3Aa%2520b",
            "datasetId=https%3A%2F%2Fexample.org%2Fd%3Fx%3D1%26deleteAll%3Dtrue",
        ] {
            pretty_assertions::assert_eq!(forwarded(selection).as_deref(), Some(selection));
        }
    }

    #[test]
    fn delete_all_is_forwarded_beside_a_dataset_id() {
        pretty_assertions::assert_eq!(forwarded("deleteAll=true").as_deref(), Some("deleteAll=true"));
        pretty_assertions::assert_eq!(
            forwarded("datasetId=urn:ngsi-ld:Dataset:a&deleteAll=true").as_deref(),
            Some("deleteAll=true&datasetId=urn%3Angsi-ld%3ADataset%3Aa")
        );
    }

    #[test]
    fn a_deletion_of_the_default_instance_is_forwarded_without_a_query_string() {
        pretty_assertions::assert_eq!(forwarded(""), None);
        pretty_assertions::assert_eq!(forwarded("deleteAll=false"), None);
    }
}
