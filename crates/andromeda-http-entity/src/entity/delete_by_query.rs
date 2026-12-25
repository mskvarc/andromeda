//! HTTP handling for Purge Entities (clause 5.6.21, bound to
//! `DELETE /entities` by clause 6.4.3.3).

use crate::entity::{
    BatchOperationResult,
    EntityResultExt,
    EntityTenantState,
    ForwardPurgeRequest,
    ForwardedPurgeResult,
    Identifier,
    IntoResponse,
    NgsiLdProtocolHeaders,
    NgsiLdRequestEnvelope,
    ProblemResponse,
    PurgeMode,
    Response,
    StatusCode,
    batch_operation_result,
    classify_entity_error,
    classify_forwarding_error,
    forwarded_write_error,
    multi_status,
    purge_entity_map::resolve_purge_map,
    query_admission::registration_filters,
    single_source_failure,
};
use andromeda_entity::side_effect::SideEffectPlacement;
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_failure_classification::classified_report::ClassifiedReport;
use andromeda_federation::{error::FederationError, request::TriggeringRequest};
use andromeda_http_extraction::{context::ContextUrl, context_target, query::ValidatedQuery};
use andromeda_jsonld::user_context_admission::{SubmittedContext, admit_user_context};
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_ngsi_ld_query::{entity_selection::ConsideredEntities, page_window::PageWindow, projection::purge::DatasetPurgeScope};
use andromeda_ngsi_ld_request::query::entity::{
    parameters::EntityQueryParameters,
    purge::{PurgeEntitiesParameters, PurgeSelection},
};
use axum::{Extension, http::Uri as RequestUri};
use std::{collections::HashSet, slice};

/// The dataset scope of a purge, gated by the `purge_dataset_scope` extension.
///
/// `deleteAll` removes every instance; a single `datasetId` names one
/// (`purge datasetId` targets one instance, mirroring clause 5.6.5); absence of
/// both is the standard whole-attribute Purge. When a dataset scope is asked for
/// while the extension is off, clause 6.3.12's pattern answers `InvalidRequest`.
fn purge_dataset_scope(
    query: &EntityQueryParameters,
    delete_all: Option<bool>,
    enabled: EnabledExtensions,
    uri: &RequestUri,
) -> Result<DatasetPurgeScope, ProblemResponse> {
    let scope = if delete_all == Some(true) {
        DatasetPurgeScope::All
    } else if let Some(selector) = query.dataset_id.as_deref().and_then(<[_]>::first) {
        DatasetPurgeScope::Selector(selector.clone()) // clone: the compiled scope owns its selector
    } else {
        DatasetPurgeScope::Unfiltered
    };
    if !scope.is_unfiltered() && !enabled.purge_dataset_scope_enabled() {
        let report = ClassifiedReport::public(
            NgsiLdErrorType::InvalidRequest,
            "datasetId and deleteAll on Purge Entities require the purge_dataset_scope extension".to_string(),
        );
        return Err(ProblemResponse::classified(report, uri.clone()));
    }
    Ok(scope)
}

/// Fold the forwarded purges into the clause 5.2.16 result: every failed purge
/// contributes one clause 5.2.17 error per entity it is reported against, naming its
/// registration. Several that failed at one registration name an entity once.
fn merge_forwarded_purges(result: &mut BatchOperationResult, forwarded: &[ForwardedPurgeResult]) {
    let mut reported = HashSet::new();
    for entry in forwarded.iter().filter(|entry| entry.result.is_failure()) {
        for id in &entry.reported_ids {
            if !reported.insert((&entry.result.registration_id, id)) {
                continue;
            }
            if let Some(error) = forwarded_write_error(id.as_uri().clone(), &entry.result.registration_id, &entry.result.outcome) {
                // clone: each error owns the identifier it is reported against
                result.errors.push(error);
            }
        }
    }
}

/// The error of the one source every purge in `forwarded` went to, when each of them
/// failed there (clause 6.3.17). `None` where one succeeded, or where several sources
/// were asked, which is a partial success instead.
fn lone_source_failure(forwarded: &[ForwardedPurgeResult]) -> Option<FederationError> {
    let (first, others) = forwarded.split_first()?;
    let failed_alone = |other: &ForwardedPurgeResult| other.result.registration_id == first.result.registration_id && other.result.is_failure();
    if !others.iter().all(failed_alone) {
        return None;
    }
    single_source_failure(slice::from_ref(&first.result))
}

/// Purge Entities (clause 5.6.21): 204 when every matched entity was purged,
/// 207 with the clause 5.2.16 result otherwise. A purge that matched nothing
/// here and failed at its single proxied source answers with that source's
/// error (clause 6.3.17).
pub(crate) async fn delete_by_query(
    context_target::ExistingTargetedTenantState {
        services: state,
        target,
        snapshot: _,
    }: EntityTenantState,
    NgsiLdRequestEnvelope { uri, incoming_via, headers }: NgsiLdRequestEnvelope,
    ContextUrl(context): ContextUrl,
    protocol: NgsiLdProtocolHeaders,
    Extension(enabled): Extension<EnabledExtensions>,
    ValidatedQuery(mut params): ValidatedQuery<PurgeEntitiesParameters>,
) -> Result<Response, ProblemResponse> {
    // Clause 5.5.6 refuses a request whose `@context` cannot be loaded, so the
    // context is admitted before anything is purged, though a selection by
    // full IRIs alone expands nothing under it.
    let context = admit_user_context(state.entity_query.engine(), SubmittedContext::from(context))
        .await
        .with_entity_instance(&uri)?;
    if !target.permits_federation() {
        params.local = Some(true);
    }
    let PurgeSelection {
        mut query,
        drop,
        keep,
        delete_all,
    } = params.admit(state.entity_query.filter_admission()).with_entity_instance(&uri)?;

    let is_local = !target.permits_federation() || query.is_local();

    // Table 6.4.3.3-2: "If present, the EntityMap supplied is used for
    // determining the set of Entities requested during the purge operation."
    // The narrowing runs before the query is compiled, so both the local phase
    // below and the identifiers it reports are the map's.
    let filters = registration_filters(&state, &context, &query, &uri).await?;
    let entity_map = resolve_purge_map(&state, &target, &mut query, &context, filters.csf(), protocol.entity_map.as_ref(), &uri).await?;

    // The dataset scope is the `purge_dataset_scope` extension: gated here (the
    // extractor has no config access), following clause 6.3.12's pattern of
    // answering an unsupported parameter with `InvalidRequest`. When the flag is
    // off, `datasetId`/`deleteAll` are refused and the standard whole-attribute
    // Purge (clause 5.6.21) is unchanged.
    let dataset = purge_dataset_scope(&query, delete_all, enabled, &uri)?;

    let purge_mode = match (drop, keep) {
        (Some(attributes), _) => PurgeMode::Drop { attributes, dataset },
        (None, Some(attributes)) => PurgeMode::Keep { attributes, dataset },
        (None, None) => PurgeMode::DeleteEntities,
    };

    let compiled = state
        .entity_query
        .compile_query_public(&query, &context, state.entity_query.language_targeting())
        .await
        .with_entity_instance(&uri)?;
    let entity_ids: Vec<Identifier> = state
        .entity_query
        .query_ids(&target, &compiled, &PageWindow::unbounded())
        .await
        .with_entity_instance(&uri)?;

    // Clause 5.6.21.4: the local phase deletes the matched entities, or only
    // the listed (or all but the listed) members of each.
    let mut result = match purge_mode {
        PurgeMode::Drop { .. } | PurgeMode::Keep { .. } => {
            state
                .entities
                .purge_attrs(&target, &entity_ids, &purge_mode, &context)
                .await
                .with_entity_instance(&uri)?;
            BatchOperationResult {
                success: entity_ids.clone(), // clone: the result owns the identifiers it reports
                errors: Vec::new(),
            }
        }
        PurgeMode::DeleteEntities if entity_ids.is_empty() => BatchOperationResult {
            success: Vec::new(),
            errors: Vec::new(),
        },
        PurgeMode::DeleteEntities => {
            let batch = state
                .entities
                .batch_delete(SideEffectPlacement::Inline(&target), &entity_ids)
                .await
                .with_entity_instance(&uri)?;
            batch_operation_result(batch.success, batch.errors, classify_entity_error)
        }
    };

    // Clause 5.5.14: an EntityMap "fixes the Entities to be considered for
    // subsequent requests based on it", so a purge left considering none (its
    // identifiers and the map's do not intersect) has no entity for any
    // context source to purge, and forwarding could only widen what the map
    // fixed.
    let considers_nothing = matches!(ConsideredEntities::of_request(query.id.as_deref()), ConsideredEntities::NoEntity);

    // Clause 5.6.21.4: unless the request is local, the purge is forwarded to
    // every matching registration that supports it.
    let forwarded = if is_local || considers_nothing {
        Vec::new()
    } else {
        state
            .forwarding
            .forward_purge(
                &target,
                ForwardPurgeRequest {
                    query: &query,
                    filters: &filters,
                    dataset: purge_mode.dataset_scope().and_then(DatasetPurgeScope::selector),
                    local_ids: &entity_ids,
                    query_string: uri.query().unwrap_or(""),
                    entity_map: entity_map.in_use(),
                    context: &context,
                    triggering: TriggeringRequest {
                        via: incoming_via.as_ref(),
                        headers: Some(&headers),
                    },
                },
            )
            .await
            .with_entity_instance(&uri)?
    };
    let local_failed = !result.errors.is_empty();
    let remote_failed = forwarded.iter().any(|entry| entry.result.is_failure());
    if !local_failed && !remote_failed {
        return Ok(entity_map.attach_to(StatusCode::NO_CONTENT.into_response()));
    }
    // Clause 6.3.17: a purge that did nothing here and failed at its single
    // proxied source carries that source's error; anything else is partial.
    if entity_ids.is_empty()
        && let Some(error) = lone_source_failure(&forwarded)
    {
        return Err(ProblemResponse::classified(classify_forwarding_error(&error), uri));
    }
    merge_forwarded_purges(&mut result, &forwarded);
    Ok(entity_map.attach_to(multi_status(result)))
}

#[cfg(test)]
mod tests {
    use crate::entity::{
        BatchOperationResult,
        ForwardedPurgeResult,
        delete_by_query::{lone_source_failure, merge_forwarded_purges},
    };
    use andromeda_federation::{
        answer_body::AnswerBody,
        error::FederationError,
        outcome::{ForwardedWriteOutcome, ForwardedWriteResult},
    };
    use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;

    fn purge(registration: &str, status: u16) -> ForwardedPurgeResult {
        let body = AnswerBody::Absent;
        ForwardedPurgeResult {
            result: ForwardedWriteResult {
                registration_id: registration.parse().expect("a valid identifier"),
                mode: ForwardingMode::Redirect,
                outcome: if status < 300 {
                    ForwardedWriteOutcome::Completed { status, body }
                } else {
                    ForwardedWriteOutcome::RemoteHttpFailure { status, body }
                },
                attributes: Vec::new(),
            },
            reported_ids: vec!["urn:v:1".parse().expect("a valid identifier")],
        }
    }

    #[test]
    fn an_entity_is_reported_once_for_each_registration_that_failed_it() {
        let mut result = BatchOperationResult {
            success: Vec::new(),
            errors: Vec::new(),
        };
        merge_forwarded_purges(
            &mut result,
            &[purge("urn:r:1", 503), purge("urn:r:1", 500), purge("urn:r:1", 204), purge("urn:r:2", 503)],
        );
        let registrations: Vec<_> = result
            .errors
            .iter()
            .filter_map(|error| error.registration_id.as_ref())
            .map(ToString::to_string)
            .collect();
        pretty_assertions::assert_eq!(registrations, ["urn:r:1", "urn:r:2"]);
    }

    /// Clause 5.6.21.4: a purge some part of which succeeded is a partial success, so
    /// the error of a lone source is the answer only where every purge it was sent failed.
    #[test]
    fn a_lone_source_fails_the_purge_only_with_all_it_was_sent() {
        let (one, other) = ("urn:r:1", "urn:r:2");
        for (forwarded, fails) in [
            (vec![purge(one, 503)], true),
            (vec![purge(one, 503), purge(one, 503)], true),
            (vec![purge(one, 503), purge(one, 204)], false),
            (vec![purge(one, 204), purge(one, 503)], false),
            (vec![purge(one, 204)], false),
            (vec![purge(one, 503), purge(other, 503)], false),
            (Vec::new(), false),
        ] {
            let failure = lone_source_failure(&forwarded);
            pretty_assertions::assert_eq!(matches!(failure, Some(FederationError::BadGateway { .. })), fails, "{failure:?}");
        }
    }
}
