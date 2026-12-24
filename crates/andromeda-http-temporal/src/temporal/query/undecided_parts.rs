//! Deciding whether an entity a partial answer says too little of holds an
//! attribute the query lists (clauses 5.7.4.4 and 6.3.10).
//!
//! A split query is forwarded without its `attrs` list, so the list selects the
//! entities here, by the attributes their parts hold. A source that answers
//! part of the window with a 206 may hold an attribute past its cut and not say
//! so: clause 6.3.10 asks no partial answer to name an attribute it gives no
//! instance of. An entity no part of which names a listed attribute in such an
//! answer is therefore not judged by it, and neither is one of a source that
//! keeps the datasets the query names and says nothing of the others. The
//! sources that stopped short are asked for the latest instance of each listed
//! attribute, which says whether the window holds one and moves no history. An
//! entity that has one is then on this page as an entity held here is, which
//! the store selects over the whole window whatever its page holds.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
        split_contribution::ContributionShape,
        unaggregated_parts::by_registration,
    },
};
use andromeda_federation::{dataset_keeping::DatasetKeeping, outcome::ForwardedTemporalEntities, source_reach::SourceReach, split_entities::SplitEntities};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_temporal::service::TemporalService;
use std::{collections::HashSet, mem};

/// The entities of `history` that no answer names an attribute of the request's
/// `attrs` of, and that one leaves something out of: it is partial, or its
/// source keeps the named datasets as `keeping` says. None unless the query is
/// split and has the list.
///
/// # Errors
///
/// The classified failure of expanding a name the query or an answer carries.
pub(super) async fn undecided_entities(
    service: &TemporalService,
    (split, keeping): (SplitEntities, DatasetKeeping),
    request: GatheringRequest<'_>,
    history: &ForwardedHistory,
) -> Result<HashSet<Identifier>, ProblemResponse> {
    let query = request.query;
    let listed = query.params.attrs.as_deref().is_some_and(|names| !names.is_empty());
    let leaves_out = |source: &ForwardedTemporalEntities| keeping == DatasetKeeping::SourcesBesideSelection || source.stops_short();
    match split {
        SplitEntities::Split if listed && history.sources.iter().any(leaves_out) => {}
        SplitEntities::Split | SplitEntities::Complete => return Ok(HashSet::new()),
    }
    let every_part = history.sources.iter().flat_map(|source| &source.entities);
    let selected = service
        .selected_by_a_part(every_part, query.params, query.context)
        .await
        .with_instance(query.instance)?;
    Ok(history
        .sources
        .iter()
        .filter(|source| leaves_out(source))
        .flat_map(|source| &source.entities)
        .filter_map(TemporalHistory::id)
        .filter(|entity_id| !selected.contains(*entity_id))
        .cloned() // clone: the set outlives the answers it is read from
        .collect())
}

/// The entities of `history` a partial answer names no aggregate of. The
/// `datasetId`s of the query leave it none, or its aggregates lie past the cut,
/// where clause 6.3.10 gives the answer no place to say so.
pub(super) fn entities_without_an_aggregate_before_the_cut(history: &ForwardedHistory) -> impl Iterator<Item = &Identifier> {
    history
        .sources
        .iter()
        .filter(|source| {
            source.stops_short()
                && source
                    .registration_id
                    .as_ref()
                    .is_none_or(|registration| !history.failing.contains(registration))
        })
        .flat_map(|source| &source.entities)
        .filter_map(|entity| match entity {
            TemporalHistory::Aggregates(aggregates) if aggregates.is_empty() => Some(&aggregates.id),
            TemporalHistory::Aggregates(_) | TemporalHistory::Instances(_) => None,
        })
}

/// Put beside the answers of `history` the latest instance of each attribute
/// the request lists of its undecided entities, where their sources hold one.
/// It lies past the cut that hid it, so it selects its entity and the bound of
/// the page leaves it to the next one.
///
/// An entity of `held_here` is not asked for: the store selected it by an
/// attribute the list names. Nor is any where `shape` has the sources answer the
/// whole window, or aggregates, whose latest instances are asked for beside
/// them, or where the latest listed instance of every entity was asked for
/// already, since the sources keep the named datasets.
///
/// # Errors
///
/// As for [`undecided_entities`], and the failures of
/// [`forward_temporal_history`].
pub(super) async fn join_listed_past_the_cut(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    shape: ContributionShape,
    held_here: &HashSet<Identifier>,
    history: &mut ForwardedHistory,
) -> Result<(), ProblemResponse> {
    match shape {
        ContributionShape::AsAnswered => {}
        ContributionShape::GatheredWhole(_) | ContributionShape::HubAggregated(_) => return Ok(()),
    }
    let keeping = DatasetKeeping::of(request.query.params, sources.split);
    match keeping {
        DatasetKeeping::Sources | DatasetKeeping::Merge => {}
        DatasetKeeping::SourcesBesideSelection => return Ok(()),
    }
    let mut undecided = undecided_entities(service, (sources.split, keeping), request, history).await?;
    undecided.retain(|entity_id| !held_here.contains(entity_id));
    if undecided.is_empty() {
        return Ok(());
    }
    let partial = cut_short(&history.sources, &history.failing);
    let answers = Box::pin(latest_listed(service, sources, request, SourceReach::Among(&partial), Some(&undecided))).await?;
    history.sources.extend(answers);
    Ok(())
}

/// The registrations of `answers` whose source stopped short of the end of the
/// window, but those of `failing`.
fn cut_short(answers: &[ForwardedTemporalEntities], failing: &[Identifier]) -> Vec<Identifier> {
    // clone: the sources are asked again while what they answered is joined
    answers
        .iter()
        .filter(|source| source.stops_short())
        .filter_map(|source| source.registration_id.clone())
        .filter(|registration| !failing.contains(registration))
        .collect()
}

/// The latest instance of each attribute the request lists that the
/// registrations `asked` hold of `entities`, or of every entity the request
/// selects.
///
/// A source may cut this answer short as well (clause 6.3.10). The entities it
/// then names no listed attribute of are asked for once more, with what it
/// holds of the listed attributes to the end of the window.
///
/// # Errors
///
/// As for [`undecided_entities`], and the failures of
/// [`forward_temporal_history`].
pub(super) async fn latest_listed(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    asked: SourceReach<'_>,
    entities: Option<&HashSet<Identifier>>,
) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
    let first = listed_instances(sources, request, HistoryReach::AsAnswered, asked, entities).await?;
    let partial = cut_short(&first, &[]);
    let mut answers = first;
    if !partial.is_empty() {
        let listed = service
            .selected_by_a_part(answers.iter().flat_map(|answer| &answer.entities), request.query.params, request.query.context)
            .await
            .with_instance(request.query.instance)?;
        // clone: the set outlives the answers it is read from
        let open: Option<HashSet<Identifier>> = entities.map(|entities| entities.iter().filter(|id| !listed.contains(*id)).cloned().collect());
        if open.as_ref().is_none_or(|open| !open.is_empty()) {
            let whole = listed_instances(
                sources,
                request,
                HistoryReach::Complete(ScopeStanding::LeftOut),
                SourceReach::Among(&partial),
                open.as_ref(),
            );
            answers.extend(whole.await?);
        }
    }
    Ok(by_registration(answers).into_values().flatten().collect())
}

/// What the registrations `asked` answer of the attributes the request lists of
/// `entities`, or of every entity it selects: the latest instance of each as
/// they answer it, or every one in the window, as `reach` says.
///
/// # Errors
///
/// The failures of [`forward_temporal_history`].
async fn listed_instances(
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    reach: HistoryReach,
    asked: SourceReach<'_>,
    entities: Option<&HashSet<Identifier>>,
) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
    let GatheringRequest { target, query } = request;
    let mut latest = query.params.latest_listed_in_window();
    if let Some(entities) = entities {
        latest.select_only(entities.iter().cloned().collect()); // clone: the query owns the identifiers it names
    }
    let latest = latest;
    let sources = TemporalForwarding {
        split: SplitEntities::Complete,
        reach,
        round: ForwardingRound::FollowUp { asked },
        ..sources
    };
    let answered = forward_temporal_history(sources, QueryScope::Distributed, target, &latest, query.context, query.instance).await?;
    let mut answers = answered.map_or_default(|answered| answered.sources);
    if let Some(entities) = entities {
        for answer in &mut answers {
            answer
                .entities
                .retain(|entity| entity.id().is_some_and(|entity_id| entities.contains(entity_id)));
        }
    }
    Ok(answers)
}

/// Keep of the instances asked for beside the aggregates of `history` only the
/// attributes the request's `attrs` lists, and the entities with one. The ones
/// still undecided, whose latest instances a source cut short as well, are asked
/// for their listed attributes alone.
///
/// # Errors
///
/// As for [`undecided_entities`], and the failures of
/// [`forward_temporal_history`].
pub(super) async fn settle_past_the_cut(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    history: &mut ForwardedHistory,
) -> Result<(), ProblemResponse> {
    keep_listed(service, request, &mut history.past_the_cut).await?;
    let decided: HashSet<&Identifier> = history.past_the_cut.iter().filter_map(TemporalHistory::id).collect();
    history.undecided.retain(|entity_id| !decided.contains(entity_id));
    if history.undecided.is_empty() {
        return Ok(());
    }
    let undecided = mem::take(&mut history.undecided);
    let answers = Box::pin(latest_listed(
        service,
        sources,
        request,
        SourceReach::Excluding(&history.failing),
        Some(&undecided),
    ))
    .await?;
    let mut parts: Vec<TemporalHistory> = answers.into_iter().flat_map(|answer| answer.entities).collect();
    keep_listed(service, request, &mut parts).await?;
    history.past_the_cut.extend(parts);
    Ok(())
}

/// Reduce `parts` to the attributes the request lists, and leave out one that
/// holds none of them.
///
/// # Errors
///
/// As for [`undecided_entities`].
async fn keep_listed(service: &TemporalService, request: GatheringRequest<'_>, parts: &mut Vec<TemporalHistory>) -> Result<(), ProblemResponse> {
    if parts.is_empty() {
        return Ok(());
    }
    let query = request.query;
    service
        .select_by_attributes(parts, query.params, query.context, &HashSet::new())
        .await
        .with_instance(query.instance)
}
