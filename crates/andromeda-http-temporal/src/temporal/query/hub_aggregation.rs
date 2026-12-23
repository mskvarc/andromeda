//! Aggregating at this broker the entities a distributed query meets in more
//! than one part, when the query asks for an aggregated representation and
//! carries no filter decided after the merge (clauses 4.5.19 and 5.7.4.4).
//!
//! Clause 5.7.4.4 merges every holder's part of an entity into the result set
//! and renders "aggregated values of Attribute instances" of the merged
//! entity, so a holder's aggregate of its own part is the entity's aggregate
//! only while no other part exists. An entity held in more than one part is
//! aggregated here over the instances of every part, this broker's own
//! included, and replaces the merge of its holders' aggregates. The
//! deployment's [`AggregationGathering`] decides how those entities are found:
//! every entity a source answered, its instances asked in the one forwarded
//! round, or only the entities more than one part answered, their instances
//! asked in a second round. The second round also asks for the entities a
//! source holds and did not aggregate, and for those whose aggregates say too
//! little of a requested Attribute to judge it. An entity whose aggregates stop
//! short of every Attribute the query asks for is aggregated over the latest
//! instance that showed each, which lies past the page: the response names the
//! Attribute as the store names one of an entity held here, and the next page
//! holds its values. The second round asks for the entities of the page the client
//! asked for alone, so what it gathers grows with that page and not with the
//! entities a source holds. Where a projection may leave an entity out once it is
//! aggregated, it asks for all of them, up to the instances one request gathers. One the list selects by an instance of a dataset the query
//! does not name has nothing to aggregate.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    collect_temporal_warnings,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::{GatheringRequest, instance_documents},
        key_instances::GatheredKeys,
        local_parts::LocalParts,
        merged_history::MergedTemporalHistory,
        split_contribution::ContributionShape,
        unaggregated_parts::unaggregated_entities,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{
    aggregation_gathering::AggregationGathering,
    outcome::ForwardedTemporalEntities,
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{
    dataset_narrowing::named_instances,
    instance_narrowing::InstanceNarrowing,
    merged_parts::EntityParts,
    query_reading::QueryReading,
    service::TemporalService,
};
use axum::http::Uri;
use std::collections::HashSet;

/// The entities aggregated at this broker, which replace whatever the merge
/// made of their holders' parts.
#[derive(Default)]
pub(crate) struct HubAggregates {
    /// The identifiers of the entities aggregated here.
    ids: HashSet<Identifier>,
    /// The identifiers of the entities a source holds and did not aggregate.
    unaggregated: HashSet<Identifier>,
    /// Their aggregated representations.
    entities: Vec<TemporalHistory>,
    /// The clause 6.3.17 warnings of the second round, and the entities that
    /// could not be aggregated.
    warnings: Vec<NgsiLdWarning>,
}

impl HubAggregates {
    /// Whether the entity `entity_id` is aggregated here.
    pub(super) fn holds(&self, entity_id: &Identifier) -> bool {
        self.ids.contains(entity_id)
    }

    /// Put the entities aggregated here in place of what the merge made of
    /// them. The instances that only told of an unaggregated entity are no
    /// aggregate, so one that could not be aggregated here either leaves,
    /// unless a source gave an aggregate of it.
    pub(crate) fn replace_in(self, merged: &mut MergedTemporalHistory) {
        let HubAggregates {
            ids,
            unaggregated,
            entities,
            warnings,
        } = self;
        merged.entities.retain(|entity| {
            entity.id().is_none_or(|id| {
                let aggregated = match entity {
                    TemporalHistory::Instances(_) => false,
                    TemporalHistory::Aggregates(aggregates) => !aggregates.is_empty(),
                };
                !ids.contains(id) && (aggregated || !unaggregated.contains(id))
            })
        });
        // The default order of clause 4.23, which no other is asked for in a
        // query not limited to the local scope: a page the store cut keeps it.
        if !entities.is_empty() {
            merged.entities.extend(entities);
            merged
                .entities
                .sort_by(|left, right| left.id().map(Identifier::as_str).cmp(&right.id().map(Identifier::as_str)));
        }
        merged.warnings.extend(warnings);
    }
}

/// Aggregate here the entities the gathering of `shape` selects (every entity
/// a source answered, or only those held in more than one part), taking them
/// out of `local`. Of the entities asked for again only those `page` names are,
/// where the page is known; the others stand for themselves in the merge the page
/// is cut from.
///
/// Nothing is aggregated here when the shape renders as answered or over the
/// split filters, or when no source answered. A local part `local` refuses is
/// aggregated here once a source holds another part of its entity, and refuses
/// the query otherwise.
///
/// # Errors
///
/// The failures of the second round's forwarding, the classified failure of an
/// aggregation that exceeds its bound, and the refusal of one over instances
/// that disagree in unit, family or value shape or that hold a requested
/// Attribute a method is not defined for.
pub(crate) async fn aggregate_at_hub(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    (shape, page): (ContributionShape, Option<&HashSet<Identifier>>),
    local: &mut LocalParts,
    forwarded: Option<&ForwardedHistory>,
    keys: &mut GatheredKeys,
) -> Result<HubAggregates, ProblemResponse> {
    let (ContributionShape::HubAggregated(gathering), Some(history)) = (shape, forwarded) else {
        local.settle_refused(|_| false).with_instance(request.query.instance)?;
        return Ok(HubAggregates::default());
    };
    // clone: the set outlives the refused parts it is read from
    let held: HashSet<Identifier> = local.held().cloned().collect();
    let off_the_page = |entity_id: &Identifier| page.is_some_and(|page| !page.contains(entity_id));
    let (mut parts, mut warnings) = match gathering {
        AggregationGathering::EveryInstance => (
            // clone: the sources' answers stay with the history their warnings and contributions are read from
            parts_by_entity(instance_documents(&history.sources).cloned()),
            Vec::new(),
        ),
        AggregationGathering::OverlapsAgain => {
            let mut asked = entities_asked_again(&held, history, request.query.params);
            local.leave_refused_to_their_page(asked.extract_if(.., |entity_id| off_the_page(entity_id)));
            regather(sources, &history.failing, request, asked).await?
        }
    };
    // clone: the set outlives the parts, which the ones past the cut join
    let mut merged: HashSet<Identifier> = parts.iter().map(|(entity_id, _)| entity_id.clone()).collect();
    let past_the_cut = parts_past_the_cut(history, request.query.params, |entity_id| {
        held.contains(entity_id) || merged.contains(entity_id)
    });
    merged.extend(past_the_cut.iter().map(|(entity_id, _)| entity_id.clone()));
    parts.extend(past_the_cut);
    let (parts, merged) = (parts, merged);
    // clone: the set outlives the answers it is read from
    let unaggregated: HashSet<Identifier> = match gathering {
        AggregationGathering::EveryInstance => HashSet::new(),
        AggregationGathering::OverlapsAgain => unaggregated_entities(&history.sources)
            .filter(|entity_id| !off_the_page(entity_id))
            .cloned()
            .collect(),
    };
    local
        .settle_refused(|entity_id| merged.contains(entity_id))
        .with_instance(request.query.instance)?;
    if parts.is_empty() {
        return Ok(HubAggregates {
            unaggregated,
            warnings,
            ..HubAggregates::default()
        });
    }
    let parts = with_local_parts(&held, parts, keys);
    let GatheringRequest { target, query } = request;
    let reading = QueryReading {
        context: query.context,
        language_targeting: query.language_targeting,
    };
    let (entities, rendering_warnings) =
        render_merged_instances(service, target, query.params, reading, parts, InstanceNarrowing::ByEachHolder, query.instance).await?;
    warnings.extend(rendering_warnings);
    local.entities.retain(|entity| entity.id().is_none_or(|id| !merged.contains(id)));
    Ok(HubAggregates {
        ids: merged,
        unaggregated,
        entities,
        warnings,
    })
}

/// Render each entity of `parts`, against `target` under `params`, with the aggregates of the instances the sources
/// answered for it, together with its local instances when its local part is included; `narrowing` says whether each
/// part was narrowed before they are put together.
///
/// # Errors
///
/// The classified failure of compiling the query, of an aggregation that
/// exceeds its bound, or of one over instances that disagree in unit, family
/// or value shape or that hold a requested Attribute a method is not defined
/// for.
pub(crate) async fn render_merged_instances(
    service: &TemporalService,
    target: &ContextTarget,
    params: &AdmittedTemporalRequest,
    reading: QueryReading<'_>,
    parts: Vec<EntityParts>,
    narrowing: InstanceNarrowing<'_>,
    instance: &Uri,
) -> Result<(Vec<TemporalHistory>, Vec<NgsiLdWarning>), ProblemResponse> {
    let rendering = service
        .render_merged_aggregations(target, params, reading, parts, narrowing)
        .await
        .with_instance(instance)?;
    let warnings = rendering
        .warnings
        .into_iter()
        .map(|warning| NgsiLdWarning::new(WarnCode::RevalidationFailed, warning))
        .collect();
    Ok((rendering.entities, warnings))
}

/// Each entity of `parts` with the documents the sources answered for it, its local part included only when the
/// local read held the entity, as `read` says.
///
/// The local read holds exactly the local parts that belong to the merged entities. Without split entities it applied
/// the value, geo and scope filters before the merge, the sets S2 to S4 of clause 5.7.4.4, so an entity it left out
/// failed them locally and its local instances are no part of the entity merged into S4. With split entities this
/// broker aggregates only a query carrying none of those filters, so the read left out no local part holding an
/// instance of the window. The read held to an element page by the client's `limit` is one no source answered an entity
/// to, which merges none; any other reads every entity, up to a result budget that refuses the query past it.
fn with_local_parts(read: &HashSet<Identifier>, parts: Vec<(Identifier, Vec<TemporalDocument>)>, keys: &mut GatheredKeys) -> Vec<EntityParts> {
    parts
        .into_iter()
        .map(|(entity_id, answered)| keys.parts_of(entity_id, answered, read))
        .collect()
}

/// The latest instances of each entity of `history` that holds an attribute
/// the query asks for, of a dataset `params` names, past the cut of its
/// aggregates alone, but of those `merged` says are aggregated over more, or
/// selected by what is held here. An entity whose source did not stop short has none.
fn parts_past_the_cut(
    history: &ForwardedHistory,
    params: &TemporalQueryParameters,
    merged: impl Fn(&Identifier) -> bool,
) -> Vec<(Identifier, Vec<TemporalDocument>)> {
    let cut = entities_cut_short(&history.sources);
    let latest = of_named_datasets(&history.past_the_cut, params)
        .filter(|document| document.id().is_some_and(|entity_id| cut.contains(entity_id) && !merged(entity_id)));
    // clone: the sources' answers stay with the history the entities are selected from
    parts_by_entity(latest.cloned())
}

/// The entities of `sources` an answer that stopped short of the window holds.
fn entities_cut_short(sources: &[ForwardedTemporalEntities]) -> HashSet<&Identifier> {
    sources
        .iter()
        .filter(|source| source.stops_short())
        .flat_map(|source| source.entities.iter().filter_map(TemporalHistory::id))
        .collect()
}

/// The documents of `latest` that hold an instance of a dataset `params` names,
/// or of any when it names none.
fn of_named_datasets<'h>(latest: &'h [TemporalHistory], params: &TemporalQueryParameters) -> impl Iterator<Item = &'h TemporalDocument> {
    let datasets = DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default());
    latest
        .iter()
        .filter_map(TemporalHistory::instances)
        .filter(move |document| named_instances(document, &datasets).next().is_some())
}

/// The entities whose instances the sources are asked for in a second round:
/// those more than one part answered, those a source did not aggregate, and
/// those its aggregates leave a requested Attribute of unjudged, or say nothing
/// of although the source did not stop short of the instance of a dataset
/// `params` names that shows it.
fn entities_asked_again(local: &HashSet<Identifier>, answered: &ForwardedHistory, params: &TemporalQueryParameters) -> Vec<Identifier> {
    let mut asked = overlapping_entities(local, &answered.sources);
    let cut = entities_cut_short(&answered.sources);
    let shown_apart = of_named_datasets(&answered.past_the_cut, params)
        .filter_map(TemporalDocument::id)
        .filter(|entity_id| !cut.contains(*entity_id));
    // clone: the second round's query owns the identifiers it names
    asked.extend(unaggregated_entities(&answered.sources).chain(&answered.unjudged).chain(shown_apart).cloned());
    asked.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
    asked.dedup();
    asked
}

/// The entities more than one part answered: this broker's local read and
/// each source's answer count as one part each, however many pages they took.
pub(super) fn overlapping_entities(local: &HashSet<Identifier>, sources: &[ForwardedTemporalEntities]) -> Vec<Identifier> {
    let local_parts = local.iter().map(|entity_id| (entity_id, 0));
    let source_parts = sources.iter().enumerate().flat_map(|(position, source)| {
        source
            .entities
            .iter()
            .filter_map(TemporalHistory::id)
            .map(move |entity_id| (entity_id, position + 1))
    });
    let mut parts: Vec<(&Identifier, usize)> = local_parts.chain(source_parts).collect();
    parts.sort_unstable_by(|(left, left_part), (right, right_part)| left.as_str().cmp(right.as_str()).then(left_part.cmp(right_part)));
    parts.dedup();
    let parts = parts;
    parts
        .chunk_by(|(left, _), (right, _)| left == right)
        .filter(|holders| holders.len() > 1)
        .filter_map(|holders| holders.first().map(|(entity_id, _)| (*entity_id).clone()))
        .collect()
}

/// Ask the sources again for every instance of the window of `asked_again`, and
/// the clause 6.3.17 warnings of that round. The registrations of `failed`,
/// whose source already gave no answer, are not asked.
///
/// The entities are selected by now, so a split query, which is forwarded
/// without its `attrs` in any case, is asked without them for the instances of
/// the datasets it names alone. Any other keeps the list, which its sources
/// apply.
///
/// # Errors
///
/// The failures of [`forward_temporal_history`].
async fn regather(
    sources: TemporalForwarding<'_>,
    failed: &[Identifier],
    request: GatheringRequest<'_>,
    asked_again: Vec<Identifier>,
) -> Result<(Vec<(Identifier, Vec<TemporalDocument>)>, Vec<NgsiLdWarning>), ProblemResponse> {
    if asked_again.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let GatheringRequest { target, query } = request;
    // clone: the second round asks the client's query of the overlapping entities alone
    let mut params = match sources.split {
        SplitEntities::Split if query.params.names_datasets() => query.params.without_attribute_list(),
        SplitEntities::Split | SplitEntities::Complete => TemporalQueryParameters::clone(query.params),
    };
    params.select_only(asked_again);
    let params = params;
    let sources = TemporalForwarding {
        reach: HistoryReach::Complete,
        round: ForwardingRound::FollowUp {
            asked: SourceReach::Excluding(failed),
        },
        ..sources
    };
    let answered = forward_temporal_history(sources, QueryScope::Distributed, target, &params, query.context, query.instance).await?;
    let Some(answered) = answered else {
        return Ok((Vec::new(), Vec::new()));
    };
    let warnings = collect_temporal_warnings(&answered.sources);
    let documents = asked_documents(answered.sources, params.id.iter().flatten().collect());
    Ok((parts_by_entity(documents), warnings))
}

/// The instance documents `sources` answered of the entities of `asked_for`. A source may answer entities it was not
/// asked for; only the entities asked again are aggregated here, so nothing joins the response the
/// client's own query did not select.
fn asked_documents(sources: Vec<ForwardedTemporalEntities>, asked_for: HashSet<&Identifier>) -> impl Iterator<Item = TemporalDocument> {
    sources
        .into_iter()
        .flat_map(|source| source.entities)
        .filter_map(|entity| match entity {
            TemporalHistory::Instances(document) => Some(document),
            TemporalHistory::Aggregates(_) => None,
        })
        .filter(move |document| document.id().is_some_and(|entity_id| asked_for.contains(entity_id)))
}

/// The instance documents of `documents` gathered by the entity they belong
/// to, ordered by identifier, each entity's documents in the order they came.
fn parts_by_entity(documents: impl Iterator<Item = TemporalDocument>) -> Vec<(Identifier, Vec<TemporalDocument>)> {
    // clone: the id cannot stay borrowed from the document once the document moves into the tuple
    let mut named: Vec<(Identifier, TemporalDocument)> = documents
        .filter_map(|document| document.id().cloned().map(|entity_id| (entity_id, document)))
        .collect();
    named.sort_by(|(left, _), (right, _)| left.as_str().cmp(right.as_str()));
    let named = named;
    let mut parts: Vec<(Identifier, Vec<TemporalDocument>)> = Vec::new();
    for (entity_id, document) in named {
        match parts.last_mut() {
            Some((held, documents)) if *held == entity_id => documents.push(document),
            Some(_) | None => parts.push((entity_id, vec![document])),
        }
    }
    parts
}

#[cfg(test)]
mod tests;
