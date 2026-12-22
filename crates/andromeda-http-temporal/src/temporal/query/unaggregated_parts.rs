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

use crate::temporal::{
    ContextSpec,
    ProblemResponse,
    TemporalQueryParameters,
    aggregate_gap::AggregateGap,
    query::{
        forwarding::{ForwardedHistory, ForwardingRound, HistoryReach, QueryScope, TemporalForwarding, forward_temporal_history},
        split_contribution::ContributionShape,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{aggregation_gathering::AggregationGathering, outcome::ForwardedTemporalEntities};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use axum::http::Uri;
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

/// `answered`, what the sources answered `params` with under `shape`, joined by
/// the entities they hold and did not aggregate, each with its latest
/// instances. A source found to hold them is no longer refusing.
///
/// Nothing more is asked unless the sources were asked for their aggregates
/// and those leave a gap.
///
/// # Errors
///
/// The failures of [`forward_temporal_history`].
pub(crate) async fn with_unaggregated_parts(
    sources: TemporalForwarding<'_>,
    shape: ContributionShape,
    target: &ContextTarget,
    params: &TemporalQueryParameters,
    context: &ContextSpec,
    instance: &Uri,
    answered: Option<ForwardedHistory>,
) -> Result<Option<ForwardedHistory>, ProblemResponse> {
    let ContributionShape::HubAggregated(AggregationGathering::OverlapsAgain) = shape else {
        return Ok(answered);
    };
    let Some(mut history) = answered else {
        return Ok(None);
    };
    let asked_again = match AggregateGap::of(params, sources.split) {
        AggregateGap::Closed => false,
        AggregateGap::Refusal => !history.refusing.is_empty(),
        AggregateGap::Omission => history
            .sources
            .iter()
            .filter_map(|source| source.registration_id.as_ref())
            .any(|registration| !history.failing.contains(registration)),
    };
    if !asked_again {
        return Ok(Some(history));
    }
    let sources = TemporalForwarding {
        reach: HistoryReach::AsAnswered,
        round: ForwardingRound::FollowUp { failed: &history.failing },
        ..sources
    };
    let latest = forward_temporal_history(sources, QueryScope::Distributed, target, &params.latest_in_window(), context, instance).await?;
    if let Some(latest) = latest {
        join_latest(&mut history, latest);
    }
    Ok(Some(history))
}

/// Put what the sources answered in `latest` beside their aggregates in
/// `history`.
///
/// What a refusing registration answered is replaced, its refusal included,
/// unless it refused its latest instances too. Every other registration gains
/// the entities it did not aggregate, and the warnings it had not given.
fn join_latest(history: &mut ForwardedHistory, latest: ForwardedHistory) {
    let ForwardedHistory {
        sources: latest,
        refusing: still_refusing,
        ..
    } = latest;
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
fn by_registration(answers: Vec<ForwardedTemporalEntities>) -> IndexMap<Identifier, Vec<ForwardedTemporalEntities>> {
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
    let mut given: Vec<NgsiLdWarning> = Vec::new();
    for source in sources.iter_mut().filter(|source| of_registration(source)) {
        source.entities.retain(|entity| entity.id().is_none_or(|id| !missing.contains(id)));
        given.extend(source.warnings.iter().cloned());
    }
    let given = given;
    for mut answer in answers {
        answer.entities.retain(|entity| entity.id().is_some_and(|id| missing.contains(id)));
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
pub(crate) fn unaggregated_entities(sources: &[ForwardedTemporalEntities]) -> impl Iterator<Item = &Identifier> {
    sources.iter().flat_map(|source| source.entities.iter()).filter_map(|entity| match entity {
        TemporalHistory::Instances(document) => document.id(),
        TemporalHistory::Aggregates(_) => None,
    })
}

#[cfg(test)]
mod tests;
