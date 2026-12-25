//! A page of an entity query that needs every Entity of the page before any
//! is written: one context sources contributed to, one whose `splitEntities`
//! filters are decided over the merged entities, and one whose clause 4.5.23
//! join walks from the whole page.
//!
//! The page is read, merged, cut, compacted and joined whole, then written
//! through the page writer, which stops at the member that passes the page's
//! byte ceiling.

use crate::{
    entity::{
        ProblemResponse,
        ResolvedJoin,
        Response,
        query_answering::{AnsweredPage, PageAnswering},
        query_forwarding::{ForwardedQueryResults, MergedEntities},
        query_local_page::local_versions,
        request_entity_map::LocalEntitySource,
        split_reading::SplitReading,
        with_linked_resolution_warnings,
    },
    error::EntityResultExt,
    join::JoinRequest,
    read_rendering::{EntityRepresentation, matched_entities, settle_representation},
    request_projection::RequestProjection,
};
use andromeda_entity::query::{
    EntityQueryService,
    answer_list::AnswerList,
    deferred_filters::GatheredAnswer,
    entity_versions::VersionRead,
    local_read::LocalRead,
    reached_entities::ReachedEntities,
    source_held_hops::SourceHeldHops,
};
use andromeda_entity_map::{recording::PageMatches, reuse::EntityMapUse};
use andromeda_failure_classification::result_limit_failure::classify_result_budget_refusal;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_http_response::unreadable_entity_warning::{UnreadableEntity, with_unreadable_entity_warnings};
use andromeda_jsonld::user_context_admission::AdmittedContext;
use andromeda_linked_retrieval::{plan::JoinPlan, typed::TypedEntities};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_query::{candidate_filters::CandidateFilters, dataset_selector::DatasetSelector};
use andromeda_ngsi_ld_representation::{linked_resolution_failure::LinkedResolutionFailure, sys_attrs::SysAttrsInclusion};
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;
use axum::http::Uri as HttpUri;

/// What the local read of an assembled page reads and merges.
pub(crate) struct AssembledRead<'a> {
    /// The local query the page reads.
    pub(crate) local: LocalRead<'a>,
    /// Whether the `splitEntities` filters are decided over the merge.
    pub(crate) reading: SplitReading,
    /// The request's clause 4.21 projection and Attribute list.
    pub(crate) projection: &'a RequestProjection,
    /// What the context sources answered, if any were asked.
    pub(crate) forwarded: Option<ForwardedQueryResults>,
    /// The split Entities the store was told of for the hops of its `q`, where it
    /// decides that one.
    pub(crate) followed: Option<ReachedEntities>,
}

/// Answer a page that needs every Entity of the page before any is written,
/// recording the Entity Map as `map_use` asks once the page fits, beside
/// `language_warning`.
///
/// # Errors
///
/// The classified failure of reading the local entities, of merging what the
/// context sources contributed, of walking the clause 4.5.23 join, of
/// rendering the negotiated representation, of the page passing its byte
/// ceiling, or of recording the map.
pub(crate) async fn answer_assembled_page(
    answering: &PageAnswering<'_>,
    read: AssembledRead<'_>,
    map_use: EntityMapUse,
    language_warning: Option<NgsiLdWarning>,
) -> Result<Response, ProblemResponse> {
    let AssembledRead {
        local: local_query,
        reading,
        projection: request_projection,
        forwarded,
        followed,
    } = read;
    let service = &answering.state.entity_query;
    let uri = answering.uri;
    let local = local_versions(service, answering.target, local_query, answering.page, uri).await?;
    let list = request_projection.answer_list();
    let MergedEntities {
        entities,
        warnings,
        contributions,
    } = merge_contributions(local.versions, forwarded, reading.merge_list(list, named_datasets(answering.query)), uri)?;
    let map_reads = reading.map_reads(local_query);
    let holding = reading.linked_holding();
    let GatheredAnswer { entities: versions, reached } = reading.answered(service, answering.target, entities, list, local_query, uri).await?;
    // Clause 6.3.17: a query evaluated by tag equality because a reached
    // source lacks extended filtering says so.
    let warnings = warnings.into_iter().chain(language_warning).collect::<Vec<_>>();
    let warnings = with_unreadable_entity_warnings(warnings, local.unreadable.into_iter().map(UnreadableEntity::LeftOut));
    let merged_matches = merged_match_set(local_query.filters, &versions);
    let (mut versions, reach, total_count) = answering.page.cut(versions, |version| version.state.id().as_str(), local.total, local.reach);
    let carried = ResolvedJoin::carried_by(&mut versions);
    let mut entities = compacted_page(service, &versions, answering.opts.sys_attrs, answering.query, answering.context, uri).await?;

    // Either the store decided the hops of `q` or they were decided on the merged
    // entities. The join goes on from what they reached, and reports only what it
    // was left without itself.
    let mut reached = reached.or(followed);
    let unanswered = reached.as_mut().map_or_default(ReachedEntities::take_failures);
    // The join resolves before the EntityMap is recorded so a minted map can
    // include the linked ids (clauses 5.5.14 and 5.7.2.4).
    let join = JoinRequest::of_query(answering.query, answering.opts.sys_attrs, request_projection.list(), holding, &carried);
    let mut resolved = ResolvedJoin::prepare(service, answering.target, &entities, answering.context, &join, reached)
        .await
        .with_entity_instance(uri)?;
    // Clause 6.3.17: a Linked Entity the join could not reach leaves the body
    // incomplete, and the warning header is what says so.
    // So does an entity a hop of `q` could not be followed to, which may keep
    // an entity from the answer.
    let hop_failures = [local_query.reached.map_or(&[][..], SourceHeldHops::failures), &unanswered];
    let warnings = hop_failures
        .into_iter()
        .chain([ResolvedJoin::failures_of(resolved.as_ref())])
        .fold(warnings, with_linked_resolution_warnings);

    let representation = EntityRepresentation::new(answering.opts.render_mode, request_projection.projection());
    settle_representation(service, &representation, answering.context, &mut entities, resolved.as_mut(), uri).await?;
    let entities = entities;
    let resolved = resolved;
    let plan = resolved.as_ref().map(ResolvedJoin::plan);

    let answer = matched_entities(&entities, plan.as_ref(), &representation);
    let rendered = answer.render(answering.renderer().await?, answering.language_filter(), answering.ceiling, uri)?;
    answering
        .respond(
            map_use,
            AnsweredPage {
                rendered,
                warnings,
                total_count,
                reach,
                boundary: cursor_boundary(&entities),
                contributions,
                map_entities: LocalEntitySource::queried(service, answering.target, map_reads, plan.as_ref(), uri),
                page_matches: page_matches(merged_matches, plan.as_ref(), hop_failures),
            },
        )
        .await
}

/// The match set of a query whose filters were decided over the merged
/// entities, `None` where each holder decided its own; `local` is what the
/// local read held its entities to.
///
/// Clause 5.5.9.3: a reused map is pruned against every match, so `versions` is
/// the full result, before the page window narrows it. Where the store decided
/// the filters it cut the page too, and `versions` is that page alone: the
/// store then lists the matches itself.
fn merged_match_set(local: CandidateFilters, versions: &[ReceivedState]) -> Option<Vec<Identifier>> {
    match local {
        CandidateFilters::Deferred => Some(versions.iter().map(|version| version.state.id().clone()).collect()), // clone: the map pruning owns the identifiers it keeps
        CandidateFilters::Applied => None,
    }
}

/// The page of merged entities, compacted once under the request context:
/// what every holder contributed is written the same way.
///
/// # Errors
///
/// The classified failure of a compaction.
async fn compacted_page(
    service: &EntityQueryService,
    versions: &[ReceivedState],
    sys_attrs: SysAttrsInclusion,
    query: &EntityQueryParameters,
    context: &AdmittedContext,
    instance: &HttpUri,
) -> Result<Vec<Entity>, ProblemResponse> {
    let read = VersionRead {
        id_override: None,
        sys_attrs,
        dataset_ids: named_datasets(query),
    };
    service.compact_versions(versions, &read, context).await.with_entity_instance(instance)
}

/// The `datasetId`s `query` names, none when it answers the instances of every
/// dataset (clause 4.5.5).
fn named_datasets(query: &EntityQueryParameters) -> &[DatasetSelector] {
    query.dataset_id.as_deref().unwrap_or_default()
}

/// Fold what the context sources contributed onto the entities this broker
/// holds itself.
///
/// # Errors
///
/// `TooManyResults` when the merged collection exceeds the budget the sources
/// were walked under (clause 4.12).
fn merge_contributions(
    local_entities: Vec<ReceivedState>,
    forwarded: Option<ForwardedQueryResults>,
    list: AnswerList<'_>,
    instance: &HttpUri,
) -> Result<MergedEntities, ProblemResponse> {
    match forwarded {
        Some(results) => results
            .merge_onto(local_entities, list)
            .map_err(|exceeded| ProblemResponse::classified(classify_result_budget_refusal(&exceeded), instance.clone())),
        None => Ok(MergedEntities::local(local_entities)),
    }
}

/// The first and last identifiers of the page as displayed, from which a
/// clause 5.5.9.1 cursor pointer is computed; absent when the page is empty.
fn cursor_boundary(entities: &[Entity]) -> Option<(Identifier, Identifier)> {
    // clone: the pagination links own the identifiers, while the entities are
    // consumed by the rendering that follows.
    entities
        .first()
        .map(|entity| entity.id.clone())
        .zip(entities.last().map(|entity| entity.id.clone()))
}

/// How the map the query ran under is pruned (clause 5.5.9.3).
///
/// `merged_matches` is `Some` only where the filters were decided over the
/// merged entities, and carries those that survived them; the Linked Entities
/// the join reached join them, since clause 5.5.14 fixes them as part of the
/// same unitary request rather than as candidates a filter could shed. Any
/// other query prunes per source.
///
/// `hop_failures` is what the sources reported of the hops of `q`, followed by
/// the store or on the merged entities. Once one leaves a Linked Entity
/// unanswered, an entity that fails a hop may match when its source answers, and
/// a failure names one of the Linked Entities it stands for, not those naming
/// them, so the page decides on none.
fn page_matches(
    merged_matches: Option<Vec<Identifier>>,
    plan: Option<&JoinPlan<'_, TypedEntities>>,
    hop_failures: [&[LinkedResolutionFailure]; 2],
) -> PageMatches {
    if hop_failures.into_iter().flatten().any(LinkedResolutionFailure::leaves_unanswered) {
        return PageMatches::Undecided;
    }
    match merged_matches {
        Some(mut survivors) => {
            if let Some(plan) = plan {
                survivors.extend(plan.linked_ids().into_iter().cloned()); // clone: the match set owns its identifiers
            }
            PageMatches::Merged(survivors)
        }
        None => PageMatches::PerSource,
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::query_assembled_page::{merged_match_set, page_matches};
    use andromeda_entity_map::recording::PageMatches;
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
    use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
    use andromeda_ngsi_ld_query::candidate_filters::CandidateFilters;
    use andromeda_ngsi_ld_representation::linked_resolution_failure::{LinkedResolutionFailure, LinkedResolutionFailureKind};
    use sonic_rs::json;

    fn vehicle(id: &str) -> ReceivedState {
        let document = json!([{"@id": id, "@type": ["https://example.com/Vehicle"]}]);
        ReceivedState {
            state: EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored state"),
            system_times: EntitySystemTimes::default(),
            linked: Vec::new(),
        }
    }

    /// Clause 5.5.9.3: the merge decides over the full result, which is the
    /// match set. The store hands over the page it cut, which says nothing of
    /// the matches on the others.
    #[test]
    fn the_entities_of_a_page_the_store_cut_are_not_taken_for_everything_that_matched() {
        let versions = [vehicle("urn:ngsi-ld:Vehicle:1"), vehicle("urn:ngsi-ld:Vehicle:2")];
        let matches = |local| page_matches(merged_match_set(local, &versions), None, [&[], &[]]);
        assert!(matches!(matches(CandidateFilters::Applied), PageMatches::PerSource));
        assert!(matches!(matches(CandidateFilters::Deferred), PageMatches::Merged(survivors) if survivors.len() == 2));
    }

    /// Clause 6.3.17: a hop that landed on an answer reused from a cache was
    /// answered, and the warning that says so takes nothing from the decision.
    #[test]
    fn a_page_whose_hops_were_answered_from_a_cache_decides_as_any_other() {
        let cached = [LinkedResolutionFailure {
            kind: LinkedResolutionFailureKind::StaleData,
            ..LinkedResolutionFailure::unreachable(&"urn:ngsi-ld:Room:1".parse().expect("an identifier"), &"response is stale")
        }];
        let versions = [vehicle("urn:ngsi-ld:Vehicle:1")];
        let matches = |local, reported| page_matches(merged_match_set(local, &versions), None, reported);
        assert!(matches!(matches(CandidateFilters::Applied, [&cached, &[]]), PageMatches::PerSource));
        assert!(matches!(matches(CandidateFilters::Deferred, [&[], &cached]), PageMatches::Merged(_)));
    }

    /// Clause 4.3.6.7: an entity whose hop met a source that did not answer was
    /// not checked, whether the store followed the hop or it was followed from
    /// the merged entities.
    #[test]
    fn a_page_whose_hops_met_a_failure_decides_on_no_entity() {
        let failures = [LinkedResolutionFailure::unreachable(
            &"urn:ngsi-ld:Room:1".parse().expect("an identifier"),
            &"no answer",
        )];
        for local in [CandidateFilters::Applied, CandidateFilters::Deferred] {
            let versions = [vehicle("urn:ngsi-ld:Vehicle:1")];
            for unanswered in [[&failures[..], &[]], [&[], &failures]] {
                let matches = page_matches(merged_match_set(local, &versions), None, unanswered);
                assert!(matches!(matches, PageMatches::Undecided), "{local:?}");
            }
        }
    }
}
