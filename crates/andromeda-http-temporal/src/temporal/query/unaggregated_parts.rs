//! Finding the entities a source holds without having aggregated them (clause
//! 5.7.4.4).
//!
//! A source that refuses an aggregated query, or answers it without an entity
//! over an Attribute the client leaves out, still holds a part of the merged
//! entities. The sources are asked once more for the latest instance of every
//! Attribute, which each of them answers whatever it can aggregate, and the
//! entities missing from its aggregates join its answer with those instances.
//! They count as held by the source from there on, and this broker asks for
//! their whole history and aggregates it itself.
//!
//! Sources that keep the datasets a query names are asked the same of every
//! dataset, for the `attrs` list to select by: one request finds what they did
//! not aggregate and what the list reads beside their aggregates.

use crate::temporal::{
    ProblemResponse,
    aggregate_gap::AggregateGap,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
        split_contribution::ContributionShape,
        undecided_parts::undecided_entities,
    },
};
use andromeda_federation::{
    aggregation_gathering::AggregationGathering,
    dataset_keeping::DatasetKeeping,
    outcome::ForwardedTemporalEntities,
    source_reach::SourceReach,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_temporal::service::TemporalService;
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

/// `answered`, what the sources answered the query of `request` with under
/// `shape`, joined by the entities they hold and did not aggregate, each with
/// its latest instances. A source found to hold them is no longer refusing.
///
/// Nothing more is asked unless the sources were asked for their aggregates
/// and those leave a gap, and then only of the sources that left it, or of
/// every one where `keeping` has the `attrs` list select by the same instances.
///
/// An entity that joins from an answer cut short, which names no listed
/// attribute of it, is undecided (clause 6.3.10).
///
/// # Errors
///
/// The failures of [`forward_temporal_history`], and the classified failure of
/// expanding a name of the `attrs` list.
pub(super) async fn with_unaggregated_parts(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    (shape, keeping): (ContributionShape, DatasetKeeping),
    answered: Option<ForwardedHistory>,
) -> Result<Option<ForwardedHistory>, ProblemResponse> {
    let ContributionShape::HubAggregated(AggregationGathering::OverlapsAgain) = shape else {
        return Ok(answered);
    };
    let Some(mut history) = answered else {
        return Ok(None);
    };
    let GatheringRequest { target, query } = request;
    let Some(asked) = asked_for_their_latest(AggregateGap::of(query.params, sources.split), keeping, &history) else {
        return Ok(Some(history));
    };
    let sources = TemporalForwarding {
        reach: HistoryReach::AsAnswered,
        round: ForwardingRound::FollowUp { asked },
        ..sources
    };
    let latest = query.params.latest_in_window();
    let latest = forward_temporal_history(sources, QueryScope::Distributed, target, &latest, query.context, query.instance).await?;
    if let Some(latest) = latest {
        // The latest instances are of every dataset, so an answer is silent of an attribute only past its cut.
        let open = undecided_entities(service, (sources.split, DatasetKeeping::Sources), request, &latest).await?;
        join_latest(&mut history, latest);
        let joined = unaggregated_entities(&history.sources).filter(|entity_id| open.contains(*entity_id));
        history.undecided.extend(joined.cloned()); // clone: the set outlives the answers it is read from
    }
    Ok(Some(history))
}

/// The registrations of `history` whose aggregates leave `gap`, or whose
/// instances of every dataset select as `keeping` says; `None` when there is no
/// such registration.
///
/// A source told every Attribute the client asks for judged them all: it
/// refused, and is asked, or it answered, and its answer stands. A registration
/// that lists none of the named datasets was not asked for its aggregates, so
/// where the instances select, those that answered are not all there are.
fn asked_for_their_latest(gap: AggregateGap, keeping: DatasetKeeping, history: &ForwardedHistory) -> Option<SourceReach<'_>> {
    match (keeping, gap) {
        (DatasetKeeping::SourcesBesideSelection, AggregateGap::Closed | AggregateGap::Refusal | AggregateGap::Omission) => {
            Some(SourceReach::Excluding(&history.failing))
        }
        (DatasetKeeping::Sources | DatasetKeeping::Merge, AggregateGap::Closed) => None,
        (DatasetKeeping::Sources | DatasetKeeping::Merge, AggregateGap::Refusal) => {
            (!history.refusing.is_empty()).then_some(SourceReach::Among(&history.refusing))
        }
        (DatasetKeeping::Sources | DatasetKeeping::Merge, AggregateGap::Omission) => history
            .sources
            .iter()
            .filter_map(|source| source.registration_id.as_ref())
            .any(|registration| !history.failing.contains(registration))
            .then_some(SourceReach::Excluding(&history.failing)),
    }
}

/// Put what the sources answered in `latest` beside their aggregates in
/// `history`.
///
/// What a refusing registration answered is replaced, its refusal included,
/// unless it refused its latest instances too. Every other registration gains
/// the entities it did not aggregate, and the warnings it had not given. The
/// instances of the undecided entities are kept apart, whose aggregates stand,
/// and an answer cut short leaves them undecided.
fn join_latest(history: &mut ForwardedHistory, latest: ForwardedHistory) {
    let ForwardedHistory {
        sources: latest,
        refusing: still_refusing,
        ..
    } = latest;
    if !history.undecided.is_empty() {
        let undecided = &history.undecided;
        // clone: an entity its source did not aggregate joins the answer with the same instances
        history.past_the_cut = latest
            .iter()
            .flat_map(|source| &source.entities)
            .filter(|entity| entity.id().is_some_and(|entity_id| undecided.contains(entity_id)))
            .cloned()
            .collect();
        if latest.iter().all(|source| source.partial_pages.is_empty()) {
            history.undecided.clear();
        }
    }
    let recovered: Vec<Identifier> = history.refusing.extract_if(.., |registration| !still_refusing.contains(registration)).collect();
    history
        .sources
        .retain(|source| source.registration_id.as_ref().is_none_or(|registration| !recovered.contains(registration)));
    for (registration, answers) in by_registration(latest) {
        if recovered.contains(&registration) {
            history.sources.extend(answers);
        } else {
            join_missing(&mut history.sources, &registration, answers);
        }
    }
}

/// `answers` gathered by the registration each came from, without the map and
/// the ranges of the request they answered, which is not the client's (clauses
/// 5.5.14 and 6.3.10).
pub(crate) fn by_registration(answers: Vec<ForwardedTemporalEntities>) -> IndexMap<Identifier, Vec<ForwardedTemporalEntities>> {
    let mut gathered: IndexMap<Identifier, Vec<ForwardedTemporalEntities>> = IndexMap::new();
    for answer in answers {
        // clone: the answer keeps naming the registration it is gathered under
        if let Some(registration) = answer.registration_id.clone() {
            gathered.entry(registration).or_default().push(ForwardedTemporalEntities {
                linked_map: None,
                partial_pages: Vec::new(),
                ..answer
            });
        }
    }
    gathered
}

/// Add to the answers of `registration` in `sources` the entities its latest
/// `answers` hold more often than its aggregates do, in place of the
/// aggregates, and the warnings it had not given.
///
/// A registration is sent one read per information block that covers the
/// query, the same reads in both requests. An entity fewer of them aggregated
/// than hold it is aggregated without the Attributes of one of its blocks.
fn join_missing(sources: &mut Vec<ForwardedTemporalEntities>, registration: &Identifier, answers: Vec<ForwardedTemporalEntities>) {
    let of_registration = |source: &ForwardedTemporalEntities| source.registration_id.as_ref() == Some(registration);
    let aggregated = times_held(sources.iter().filter(|source| of_registration(source)));
    let held = times_held(&answers);
    let missing: HashSet<Identifier> = held
        .into_iter()
        .filter(|(entity, reads)| aggregated.get(entity).is_none_or(|aggregated| aggregated < reads))
        .map(|(entity, _)| entity)
        .collect();
    put_in_place(sources, registration, answers, &missing);
}

/// Put the entities `replaced` of `answers` in the place of what
/// `registration` answered of them in `sources`, and add the warnings it had
/// not given.
fn put_in_place(
    sources: &mut Vec<ForwardedTemporalEntities>,
    registration: &Identifier,
    answers: Vec<ForwardedTemporalEntities>,
    replaced: &HashSet<Identifier>,
) {
    let of_registration = |source: &ForwardedTemporalEntities| source.registration_id.as_ref() == Some(registration);
    let mut given: Vec<NgsiLdWarning> = Vec::new();
    for source in sources.iter_mut().filter(|source| of_registration(source)) {
        source.entities.retain(|entity| entity.id().is_none_or(|id| !replaced.contains(id)));
        given.extend(source.warnings.iter().cloned());
    }
    let given = given;
    for mut answer in answers {
        answer.entities.retain(|entity| entity.id().is_some_and(|id| replaced.contains(id)));
        answer.warnings.retain(|warning| !given.contains(warning));
        match sources.iter_mut().find(|source| of_registration(source)) {
            Some(source) => {
                source.entities.extend(answer.entities);
                source.warnings.extend(answer.warnings);
            }
            // Clause 6.3.17: a source that answered 404 left no entry.
            None => sources.push(answer),
        }
    }
}

/// How many of `answers` hold each entity.
fn times_held<'a>(answers: impl IntoIterator<Item = &'a ForwardedTemporalEntities>) -> HashMap<Identifier, usize> {
    let mut times: HashMap<Identifier, usize> = HashMap::new();
    for entity in answers.into_iter().flat_map(|answer| answer.entities.iter()) {
        // clone: the counts outlive the answers they are taken of
        if let Some(id) = entity.id().cloned() {
            *times.entry(id).or_default() += 1;
        }
    }
    times
}

/// The entities of `sources` held as instances where aggregates were asked for:
/// the ones their source did not aggregate.
pub(super) fn unaggregated_entities(sources: &[ForwardedTemporalEntities]) -> impl Iterator<Item = &Identifier> {
    sources.iter().flat_map(|source| source.entities.iter()).filter_map(|entity| match entity {
        TemporalHistory::Instances(document) => document.id(),
        TemporalHistory::Aggregates(_) => None,
    })
}

#[cfg(test)]
mod tests;
