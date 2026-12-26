//! HTTP handling for Purge Entities (clause 5.6.21, bound to
//! `DELETE /entities` by clause 6.4.3.3).

use crate::{
    entity::{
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
    },
    state::EntityRouteServices,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{error::EntityError, side_effect::SideEffectPlacement};
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_failure_classification::classified_report::ClassifiedReport;
use andromeda_federation::{error::FederationError, request::TriggeringRequest};
use andromeda_http_extraction::{context::ContextUrl, context_target, query::ValidatedQuery};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    user_context_admission::{SubmittedContext, admit_user_context},
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_problem_details::{batch_operation::BatchEntityError, error_type::NgsiLdErrorType};
use andromeda_ngsi_ld_query::{entity_selection::ConsideredEntities, page_window::PageWindow, projection::purge::DatasetPurgeScope};
use andromeda_ngsi_ld_request::{
    error::ParameterError,
    query::entity::{
        parameters::EntityQueryParameters,
        purge::{PurgeEntitiesParameters, PurgeSelection},
    },
};
use axum::{Extension, http::Uri as RequestUri};
use std::{collections::HashSet, slice};

/// The dataset scope of a purge, gated by the `purge_dataset_scope` extension.
///
/// `deleteAll` removes every instance, and `datasetId` the instance of each dataset it
/// lists; absence of both is the standard whole-attribute Purge. When a dataset scope is asked for
/// while the extension is off, clause 6.3.12's pattern answers `InvalidRequest`.
fn purge_dataset_scope(
    query: &EntityQueryParameters,
    delete_all: Option<bool>,
    enabled: EnabledExtensions,
    uri: &RequestUri,
) -> Result<DatasetPurgeScope, ProblemResponse> {
    let scope = if delete_all == Some(true) {
        DatasetPurgeScope::All
    } else if let Some(named) = query.dataset_id.as_ref().filter(|named| !named.is_empty()) {
        DatasetPurgeScope::Named(named.clone()) // clone: the scope outlives the query it is read from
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

/// What a purge removes of each entity it selects: the attributes `drop` names, all but
/// those `keep` names, or the entity itself (clause 5.6.21.4).
///
/// # Errors
///
/// Returns [`ParameterError::DatasetScopeWithoutAttributes`] for a `dataset` scope with
/// neither list. It narrows the purge of attributes, so deleting whole entities instead
/// would remove more than the request names.
fn purge_mode(drop: Option<Vec<AttributeName>>, keep: Option<Vec<AttributeName>>, dataset: DatasetPurgeScope) -> Result<PurgeMode, ParameterError> {
    match (drop, keep) {
        (Some(attributes), _) => Ok(PurgeMode::Drop { attributes, dataset }),
        (None, Some(attributes)) => Ok(PurgeMode::Keep { attributes, dataset }),
        (None, None) if dataset.is_unfiltered() => Ok(PurgeMode::DeleteEntities),
        (None, None) => Err(ParameterError::DatasetScopeWithoutAttributes),
    }
}

/// Fold the forwarded purges into the clause 5.2.16 result: every failed purge
/// contributes one clause 5.2.17 error per entity it is reported against, naming its
/// registration. Several that failed at one registration name an entity once.
///
/// A purge its source completed in part contributes the entities the source purged and
/// the errors it reported.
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
    let answered: Vec<_> = forwarded
        .iter()
        .filter_map(|entry| Some((&entry.result.registration_id, entry.batch_result()?)))
        .collect();
    let mut purged: HashSet<Identifier> = result.success.iter().cloned().collect();
    let mut relayed = HashSet::new();
    for (registration, answer) in answered {
        result
            .success
            .extend(answer.success.iter().filter(|id| purged.insert(Identifier::clone(id))).cloned());
        let errors = answer
            .errors
            .iter()
            .filter(|error| relayed.insert((registration, &error.entity_id, &error.registration_id)));
        result.errors.extend(errors.map(|error| relayed_error(registration, error)));
    }
}

/// The error a source reported for one entity of a purge, as this broker's own (Table
/// 5.2.17-1): it names `registration`, the one the purge was forwarded under. The client
/// knows none of the registrations the source keeps, so the error of one the source
/// reported in place of an entity is about `registration` as well.
fn relayed_error(registration: &Identifier, error: &BatchEntityError) -> BatchEntityError {
    let is_of_a_registration = error.registration_id.as_ref().is_some_and(|inner| inner.as_str() == error.entity_id.as_str());
    let entity_id = if is_of_a_registration { registration.as_uri() } else { &error.entity_id };
    // clone: the answer owns what it reports
    BatchEntityError {
        entity_id: entity_id.clone(),
        registration_id: Some(registration.clone()),
        error: error.error.clone(),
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

/// The local phase of clause 5.6.21.4: the deletion of the entities `ids` names on this
/// broker, or of only the members of each that `mode` says. An entity another request
/// deleted since it was selected is purged all the same, so it is no error.
async fn purge_here(
    state: &EntityRouteServices,
    target: &ContextTarget,
    mode: &PurgeMode,
    ids: &[Identifier],
    context: &ContextSpec,
) -> Result<BatchOperationResult, EntityError> {
    let complete = |success| BatchOperationResult { success, errors: Vec::new() };
    match mode {
        PurgeMode::Drop { .. } | PurgeMode::Keep { .. } => {
            state.entities.purge_attrs(target, ids, mode, context).await?;
            Ok(complete(ids.to_vec())) // clone: the result owns the identifiers it reports
        }
        PurgeMode::DeleteEntities if ids.is_empty() => Ok(complete(Vec::new())),
        PurgeMode::DeleteEntities => {
            let mut batch = state.entities.batch_delete(SideEffectPlacement::Inline(target), ids).await?;
            batch.errors.retain(|(_, error)| !matches!(error, EntityError::NotFound { .. }));
            Ok(batch_operation_result(batch.success, batch.errors, classify_entity_error))
        }
    }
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
    let purge_mode = purge_mode(drop, keep, dataset).with_entity_instance(&uri)?;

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

    // Clause 5.5.14: an EntityMap "fixes the Entities to be considered for
    // subsequent requests based on it", so a purge left considering none (its
    // identifiers and the map's do not intersect) has no entity for any
    // context source to purge, and forwarding could only widen what the map
    // fixed.
    let considers_nothing = matches!(ConsideredEntities::of_request(query.id.as_deref()), ConsideredEntities::NoEntity);
    let is_forwarded = !is_local && !considers_nothing;
    let selected = if is_forwarded {
        state.forwarding.selected_entities(&target, &entity_ids).await
    } else {
        Vec::new()
    };

    let mut result = purge_here(&state, &target, &purge_mode, &entity_ids, &context)
        .await
        .with_entity_instance(&uri)?;

    // Clause 5.6.21.4: unless the request is local, the purge is forwarded to
    // every matching registration that supports it.
    let forwarded = if is_forwarded {
        state
            .forwarding
            .forward_purge(
                &target,
                ForwardPurgeRequest {
                    query: &query,
                    filters: &filters,
                    mode: &purge_mode,
                    selected: &selected,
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
    } else {
        Vec::new()
    };
    let local_failed = !result.errors.is_empty();
    let remote_failed = forwarded.iter().any(ForwardedPurgeResult::is_incomplete);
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
        PurgeMode,
        delete_by_query::{lone_source_failure, merge_forwarded_purges, purge_mode},
    };
    use andromeda_federation::{
        answer_body::AnswerBody,
        error::FederationError,
        outcome::{ForwardedWriteOutcome, ForwardedWriteResult},
    };
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
    use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;
    use andromeda_ngsi_ld_problem_details::{batch_operation::BatchEntityError, error_type::NgsiLdErrorType};
    use andromeda_ngsi_ld_query::{dataset_selector::DatasetSelector, projection::purge::DatasetPurgeScope};
    use andromeda_ngsi_ld_request::error::ParameterError;

    /// A scope that names instances never deletes whole entities, which only a purge with
    /// neither a list of attributes nor a scope does.
    #[test]
    fn a_dataset_scope_needs_the_attributes_it_narrows() {
        let speed = || Some(vec!["speed".parse::<AttributeName>().expect("a valid attribute name")]);
        let named = |selector: &str| DatasetPurgeScope::Named(vec![selector.parse::<DatasetSelector>().expect("a valid datasetId")]);
        for dataset in [named("urn:ngsi-ld:Dataset:1"), named("@none"), DatasetPurgeScope::All] {
            let refused = purge_mode(None, None, dataset.clone());
            assert!(
                matches!(refused, Err(ParameterError::DatasetScopeWithoutAttributes)),
                "{dataset:?}: {refused:?}"
            );
            let dropped = purge_mode(speed(), None, dataset.clone()).expect("the attributes to drop are named");
            assert!(matches!(&dropped, PurgeMode::Drop { dataset: scope, .. } if *scope == dataset), "{dropped:?}");
            let kept = purge_mode(None, speed(), dataset.clone()).expect("the attributes to keep are named");
            assert!(matches!(&kept, PurgeMode::Keep { dataset: scope, .. } if *scope == dataset), "{kept:?}");
        }
        let whole = purge_mode(None, None, DatasetPurgeScope::Unfiltered).expect("the standard purge");
        assert!(matches!(whole, PurgeMode::DeleteEntities), "{whole:?}");
    }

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

    /// What a source answered a purge under `registration` with in part.
    fn answered(registration: &str, success: &[&str], errors: &[(&str, Option<&str>)]) -> ForwardedPurgeResult {
        let body = AnswerBody::BatchResult(BatchOperationResult {
            success: success.iter().map(|id| id.parse().expect("a valid identifier")).collect(),
            errors: errors
                .iter()
                .map(|(entity, registration)| BatchEntityError {
                    registration_id: registration.map(|id| id.parse().expect("a valid identifier")),
                    ..BatchEntityError::new(entity.parse().expect("a valid URI"), NgsiLdErrorType::InternalError, "failed")
                })
                .collect(),
        });
        let mut purge = purge(registration, 207);
        purge.result.outcome = ForwardedWriteOutcome::Completed { status: 207, body };
        purge
    }

    /// Clause 5.6.21.4: what a source purged and what it reports as left are both part of
    /// the answer, each once, the errors under the registration of this broker.
    #[test]
    fn the_result_of_a_source_is_part_of_the_answer() {
        let mut result = BatchOperationResult {
            success: vec!["urn:v:1".parse().expect("a valid identifier")],
            errors: Vec::new(),
        };
        merge_forwarded_purges(
            &mut result,
            &[
                answered(
                    "urn:r:1",
                    &["urn:v:1", "urn:v:2"],
                    &[("urn:v:3", Some("urn:inner:1")), ("urn:v:3", Some("urn:inner:2"))],
                ),
                answered("urn:r:1", &["urn:v:2"], &[("urn:v:3", Some("urn:inner:1")), ("urn:v:4", None)]),
                answered("urn:r:2", &[], &[("urn:inner:7", Some("urn:inner:7"))]),
            ],
        );
        pretty_assertions::assert_eq!(result.success.iter().map(Identifier::as_str).collect::<Vec<_>>(), ["urn:v:1", "urn:v:2"]);
        let errors: Vec<_> = result
            .errors
            .iter()
            .map(|error| (error.entity_id.as_str(), error.registration_id.as_ref().map(Identifier::as_str)))
            .collect();
        pretty_assertions::assert_eq!(
            errors,
            [
                ("urn:v:3", Some("urn:r:1")),
                ("urn:v:3", Some("urn:r:1")),
                ("urn:v:4", Some("urn:r:1")),
                ("urn:r:2", Some("urn:r:2")),
            ]
        );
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
            (vec![answered(one, &[], &[("urn:v:1", None)])], false),
            (vec![purge(one, 503), answered(one, &[], &[("urn:v:1", None)])], false),
            (vec![purge(one, 503), purge(other, 503)], false),
            (Vec::new(), false),
        ] {
            let failure = lone_source_failure(&forwarded);
            pretty_assertions::assert_eq!(matches!(failure, Some(FederationError::BadGateway { .. })), fails, "{failure:?}");
        }
        let first = lone_source_failure(&[purge(one, 508), purge(one, 503)]);
        assert!(matches!(first, Some(FederationError::LoopDetected { .. })), "{first:?}");
    }
}
