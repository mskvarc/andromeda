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
//! An entity a source answers without an aggregate counts as aggregated, and
//! nothing is asked for on its account: a filter or step S8 leaves it no
//! instance to aggregate. Where the latest instances are asked for in any case,
//! one of a dataset the query names says that the source left something out.
//! Where the source cut its aggregates short, those of the entity may lie past
//! the cut (clause 6.3.10), so the source is asked for its latest instances, and
//! one past the cut stands for them on this page.
//!
//! Sources that keep the datasets a query names are asked the same of every
//! dataset, for the `attrs` list to select by: one request finds what they did
//! not aggregate and what the list reads beside their aggregates. The same
//! instances say where the aggregates that stand end.

use crate::temporal::{
    ProblemResponse,
    TemporalQueryParameters,
    aggregate_gap::AggregateGap,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        in_effect_gathering::GatheringRequest,
        page_stop::PageStop,
        source_periods::LatestAnswers,
        split_contribution::ContributionShape,
        undecided_parts::undecided_entities,
    },
};
use andromeda_federation::{
    aggregation_gathering::AggregationGathering,
    dataset_keeping::DatasetKeeping,
    outcome::ForwardedTemporalEntities,
    refused_aggregate::declined_altogether,
    source_reach::SourceReach,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_http_response::declined_representation::single_source_declined;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use andromeda_temporal::{dataset_narrowing::named_instances, service::TemporalService};
use indexmap::IndexMap;
use std::{
    collections::{HashMap, HashSet},
    mem,
};

/// `answered`, what the sources answered the query of `request` with under
/// `shape`, joined by the entities they hold and did not aggregate, each with
/// its latest instances. A source found to hold them is no longer refusing.
///
/// Nothing more is asked unless the sources were asked for their aggregates
/// and those leave a gap or an entity undecided, and then only of the sources
/// that left it, or of every one where `keeping` has the `attrs` list select by
/// the same instances.
///
/// An entity that joins from an answer cut short, which names no listed
/// attribute of it, is undecided (clause 6.3.10).
///
/// # Errors
///
/// The failures of [`forward_temporal_history`], the Table 6.4.3.2-3
/// `NotImplemented` answer when the one source holding all the data declined its
/// aggregates and gives no instances either, and the classified failure of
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
    let unsettled = unsettled_registrations(&history);
    let Some(asked) = asked_for_their_latest(AggregateGap::of(query.params, sources.split), keeping, (&history, &unsettled)) else {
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
        if let Some(status) = declined_altogether(history.declined, &latest.refusing, &latest.failing) {
            return Err(single_source_declined(status, query.instance));
        }
        // The latest instances are of every dataset, so an answer is silent of an attribute only past its cut.
        let open = undecided_entities(service, (sources.split, DatasetKeeping::Sources), request, &latest).await?;
        Box::pin(history.evidence.note_latest(service, sources.split, query, &latest.sources)).await?;
        join_latest(&mut history, latest, query.params);
        let joined = unaggregated_entities(&history.sources).filter(|entity_id| open.contains(*entity_id));
        history.undecided.extend(joined.cloned()); // clone: the set outlives the answers it is read from
    }
    Ok(Some(history))
}

/// The registrations of `history` that refused their aggregates, and those that
/// cut them short before any of an undecided entity.
fn unsettled_registrations(history: &ForwardedHistory) -> Vec<Identifier> {
    let undecided = |source: &ForwardedTemporalEntities| {
        let mut held = source.entities.iter().filter_map(TemporalHistory::id);
        held.any(|entity_id| history.undecided.contains(entity_id))
    };
    let cut_short = history.sources.iter().filter(|source| source.stops_short() && undecided(source));
    // clone: the list outlives the answers the latest instances join
    history
        .refusing
        .iter()
        .chain(cut_short.filter_map(|source| source.registration_id.as_ref()))
        .cloned()
        .collect()
}

/// The registrations of `history` whose aggregates leave `gap`, or whose
/// instances of every dataset select as `keeping` says; `None` when there is no
/// such registration.
///
/// A source told every Attribute the client asks for judged them all: it
/// refused, or cut its answer short, and is asked as one of `unsettled`, or it
/// answered, and its answer stands. A registration that lists none of the named
/// datasets was not asked for its aggregates, so where the instances select,
/// those that answered are not all there are.
fn asked_for_their_latest<'h>(
    gap: AggregateGap,
    keeping: DatasetKeeping,
    (history, unsettled): (&'h ForwardedHistory, &'h [Identifier]),
) -> Option<SourceReach<'h>> {
    match (keeping, gap) {
        (DatasetKeeping::SourcesBesideSelection, AggregateGap::Closed | AggregateGap::Refusal | AggregateGap::Omission) => {
            Some(SourceReach::Excluding(&history.failing))
        }
        (DatasetKeeping::Sources | DatasetKeeping::Merge, AggregateGap::Closed) => None,
        (DatasetKeeping::Sources | DatasetKeeping::Merge, AggregateGap::Refusal) => (!unsettled.is_empty()).then_some(SourceReach::Among(unsettled)),
        (DatasetKeeping::Sources | DatasetKeeping::Merge, AggregateGap::Omission) => history
            .sources
            .iter()
            .filter_map(|source| source.registration_id.as_ref())
            .any(|registration| !history.failing.contains(registration))
            .then_some(SourceReach::Excluding(&history.failing)),
    }
}

/// Put what the sources answered in `latest` beside their aggregates in
/// `history`, both of the query of `params`.
///
/// What a refusing registration answered is replaced, its refusal included,
/// unless it refused its latest instances too. One that failed to answer them is
/// failing, and asked for nothing further. Every other registration gains
/// the entities it did not aggregate, and the warnings it had not given. The
/// instances of the undecided entities are kept apart, whose aggregates stand,
/// and an answer cut short leaves them undecided.
///
/// The entities the sources aggregated leave their latest instances, once those
/// have said where the aggregates end.
fn join_latest(history: &mut ForwardedHistory, latest: ForwardedHistory, params: &TemporalQueryParameters) {
    history.latest_instants = Some(LatestAnswers::of(params, history, &latest));
    let ForwardedHistory {
        sources: latest,
        refusing: still_refusing,
        failing,
        ..
    } = latest;
    let undecided = mem::take(&mut history.undecided);
    // clone: an entity its source did not aggregate joins the answer with the same instances
    history.past_the_cut = latest
        .iter()
        .flat_map(|source| &source.entities)
        .filter(|entity| entity.id().is_some_and(|entity_id| undecided.contains(entity_id)))
        .cloned()
        .collect();
    let whole = !latest.iter().any(ForwardedTemporalEntities::stops_short);
    let recovered: Vec<Identifier> = history.refusing.extract_if(.., |registration| !still_refusing.contains(registration)).collect();
    // clone: the registration is among those whose refusal is replaced as well
    history
        .failing
        .extend(recovered.iter().filter(|registration| failing.contains(registration)).cloned());
    history
        .sources
        .retain(|source| source.registration_id.as_ref().is_none_or(|registration| !recovered.contains(registration)));
    // The answers leave their ranges behind, and an entity past the cut of one
    // may be missing from the aggregates as well.
    let cut_short = latest.iter().filter(|source| source.stops_short());
    history.cut_follow_ups.extend(cut_short.filter_map(|source| source.registration_id.clone())); // clone: the list outlives the answers it is read from
    let datasets = DatasetFilter::from_selectors(params.dataset_id.as_deref().unwrap_or_default());
    for (registration, answers) in by_registration(latest) {
        if recovered.contains(&registration) {
            history.sources.extend(answers);
        } else {
            let stop = PageStop::of(answers_of(&history.sources, &registration), params);
            join_missing(&mut history.sources, &registration, answers, |entity| {
                let past_the_cut = stop.filter(|_| entity.id().is_some_and(|entity_id| undecided.contains(entity_id)));
                shows_something_left_out(entity, &datasets, past_the_cut)
            });
        }
    }
    if !whole {
        history.undecided = undecided;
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

/// The answers of `registration` among `sources`.
fn answers_of<'h>(sources: &'h [ForwardedTemporalEntities], registration: &Identifier) -> impl Iterator<Item = &'h ForwardedTemporalEntities> {
    sources.iter().filter(move |source| source.registration_id.as_ref() == Some(registration))
}

/// Whether `latest` holds an instance in `datasets` that its source had to
/// aggregate: any of them, or, of an entity whose aggregates may lie past the
/// cut of its answer, one that `cut` does not leave to the next page.
fn shows_something_left_out(latest: &TemporalHistory, datasets: &DatasetFilter, cut: Option<PageStop>) -> bool {
    latest
        .instances()
        .into_iter()
        .flat_map(|document| named_instances(document, datasets))
        .any(|(_, instance)| cut.is_none_or(|cut| !cut.leaves_out(instance.instant_on(cut.timeproperty))))
}

/// Add to the answers of `registration` in `sources` the entities its latest
/// `answers` hold more often than its aggregates do, in place of the
/// aggregates, and the warnings it had not given.
///
/// A registration is sent a read for each information block that covers the
/// query, or several where the block narrows its types to different identifiers, the
/// same reads in both requests. An entity fewer of them aggregated
/// than hold it is aggregated without the Attributes of one of its blocks, and
/// so is one that fewer of them give an aggregate of than hold an instance
/// `left_out` says there was to aggregate.
fn join_missing(
    sources: &mut Vec<ForwardedTemporalEntities>,
    registration: &Identifier,
    answers: Vec<ForwardedTemporalEntities>,
    left_out: impl Fn(&TemporalHistory) -> bool,
) {
    let answered = times_held(answers_of(sources, registration), |_| true);
    let aggregated = times_held(answers_of(sources, registration), TemporalHistory::holds_data);
    let held = times_held(&answers, |_| true);
    let instances = times_held(&answers, left_out);
    // clone: the set outlives the answers it is read from
    let missing: HashSet<Identifier> = held
        .iter()
        .filter(|(entity, reads)| answered.get(*entity) < Some(*reads) || aggregated.get(*entity) < instances.get(*entity))
        .map(|(entity, _)| Identifier::clone(entity))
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
            // A source that was not asked for its aggregates has no entry.
            None => sources.push(answer),
        }
    }
}

/// How many of `answers` hold each entity as `counts` asks.
fn times_held<'a>(answers: impl IntoIterator<Item = &'a ForwardedTemporalEntities>, counts: impl Fn(&TemporalHistory) -> bool) -> HashMap<Identifier, usize> {
    let mut times: HashMap<Identifier, usize> = HashMap::new();
    for entity in answers.into_iter().flat_map(|answer| answer.entities.iter()).filter(|entity| counts(entity)) {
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
