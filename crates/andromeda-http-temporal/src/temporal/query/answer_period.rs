//! The one whole-range period of an answer that holds the aggregates of
//! sources asked for more than it holds (clauses 4.5.19.1 and 5.7.4.4).
//!
//! A query that leaves its end open is answered up to the most recent instant
//! the answer holds. A source of a split query isn't told the `attrs` list, and
//! none is told `pick` or `omit`, so the period it reports ends on whatever it
//! holds, of Attributes and entities the answer leaves out too. The latest
//! instance of each Attribute, asked for beside the aggregates, says where the
//! ones the answer holds end. Every aggregate of the answer then ends on the
//! latest of them, whoever aggregated it, before the page is cut from it.
//!
//! The end is known only when the latest instances tell it of every Attribute a
//! source aggregated. Otherwise each source's period stands. So does the start
//! of a query that leaves that open: no request asks for a first instance.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    query::{
        forwarding::ForwardedHistory,
        hub_aggregation::overlapping_entities,
        in_effect_probes::InEffectRequest,
        whole_range_join::{aggregates, aggregates_mut},
    },
};
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{period_bounds::PeriodBounds, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_ngsi_ld_render::temporal::whole_range::WholeRange;
use andromeda_temporal::{latest_instants::LatestInstants, service::TemporalService};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

/// What `latest`, the latest instances the sources of `history` hold, says of
/// the end of its aggregates under `params`; `None` for a query that names its
/// end or a period, and where an answer stops short of the window, whose
/// aggregates end where it stops.
pub(super) fn ends_of_sources(params: &TemporalQueryParameters, history: &ForwardedHistory, latest: &ForwardedHistory) -> Option<LatestInstants> {
    let ends_open = match params.window().ok()?.interval {
        TimeInterval::After(_) => true,
        TimeInterval::Unbounded | TimeInterval::Before(_) | TimeInterval::Between { .. } => false,
    };
    let whole = !history.sources.iter().chain(&latest.sources).any(ForwardedTemporalEntities::stops_short);
    (ends_open && whole && params.aggr_period_duration.is_none()).then(|| LatestInstants::of(latest.sources.iter().flat_map(|source| &source.entities), params))
}

/// Which aggregates of an answer sources computed, and where they end.
#[derive(Debug)]
pub(super) struct SourcePeriods {
    /// What the latest instances say of the sources' aggregates.
    latest: LatestInstants,
    /// The entities a source aggregated and no other part is held of.
    held_once: HashSet<Identifier>,
    /// The entities held in several parts that could not be aggregated over
    /// them all: what their aggregates are of isn't known.
    unsettled: HashSet<Identifier>,
}

impl SourcePeriods {
    /// The periods the sources of `history` report, but of the entities
    /// `aggregated_here` says are aggregated over the instances of every part;
    /// `held_here` are the ones this broker holds a part of. `None` where
    /// nothing says where they end.
    pub(super) fn of(history: &mut ForwardedHistory, held_here: &HashSet<Identifier>, aggregated_here: impl Fn(&Identifier) -> bool) -> Option<SourcePeriods> {
        let latest = history.latest_instants.take()?;
        let unsettled: HashSet<Identifier> = overlapping_entities(held_here, &history.sources)
            .into_iter()
            .filter(|entity_id| !aggregated_here(entity_id))
            .collect();
        let answered = history.sources.iter().flat_map(|source| &source.entities).filter_map(TemporalHistory::id);
        // clone: the set outlives the answers, which the merge takes
        let held_once = answered
            .filter(|entity_id| !aggregated_here(entity_id) && !unsettled.contains(*entity_id))
            .cloned()
            .collect();
        Some(SourcePeriods { latest, held_once, unsettled })
    }

    /// The aggregates of `answer` that sources computed; `None` when it holds
    /// some of an entity that could not be aggregated over all its parts.
    fn source_aggregates<'h>(&self, answer: &'h [TemporalHistory]) -> Option<Vec<&'h TemporalHistory>> {
        let is_among = |entities: &HashSet<Identifier>, history: &TemporalHistory| history.id().is_some_and(|entity_id| entities.contains(entity_id));
        let settled = !answer.iter().any(|history| is_among(&self.unsettled, history));
        settled.then(|| answer.iter().filter(|history| is_among(&self.held_once, history)).collect())
    }

    /// Close the aggregates of `answer`, every entity `query` answers with
    /// before the page is cut, to the one range they hold.
    ///
    /// # Errors
    ///
    /// The classified failure of expanding the name of an aggregated Attribute.
    pub(super) async fn close(self, service: &TemporalService, query: InEffectRequest<'_>, answer: &mut [TemporalHistory]) -> Result<(), ProblemResponse> {
        let Some(source_aggregates) = self.source_aggregates(answer) else {
            return Ok(());
        };
        let ends = service
            .ends_of_aggregates(&source_aggregates, &self.latest, query.context)
            .await
            .with_instance(query.instance)?;
        if let Some(ends) = ends {
            close_to_ends(answer, &ends);
        }
        Ok(())
    }
}

/// Close the aggregates of `answer` to one range, each ending at its instant of
/// `ends`, or, when that names none, where its period does.
///
/// An instance that came in after an aggregate was computed is none it holds,
/// so an aggregate never ends past the period reported with it.
fn close_to_ends(answer: &mut [TemporalHistory], ends: &HashMap<Identifier, DateTime<Utc>>) {
    let periods = aggregates(answer).filter_map(|entity| match (entity.period_span(), ends.get(&entity.id)) {
        (Some(span), Some(end)) => Some(PeriodBounds {
            start: span.start,
            end: span.end.min(*end),
        }),
        // An Attribute no method obtains a value for may name no period, and is held all the same.
        (None, Some(end)) => Some(PeriodBounds { start: *end, end: *end }),
        (span, None) => span,
    });
    let range = WholeRange::of_periods(periods);
    for entity in aggregates_mut(answer) {
        range.close_entity(entity);
    }
}

#[cfg(test)]
mod tests;
