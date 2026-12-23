//! How far the merged history of a federated temporal read is complete
//! (clause 6.3.10).
//!
//! The local read and every context source each answer with as much of the
//! history as they can at once, and one that stops short says where: the
//! local read by the cut it made, a source by the `Content-Range` of its 206.
//! Clause 6.3.10 gives the response a single `Content-Range` whose range-end
//! is "the most recent timestamp in the range of the response" when paging
//! forwards and "the least recent timestamp" when paging backwards with
//! `lastN`, and the client resumes from it. So the merged page is complete
//! only up to the earliest of those stops forwards, and down to the latest of
//! them backwards; instances past that bound are left out rather than
//! answered under a range that claims the ones before it are all there, and
//! the continuation fetches them again from wherever they are held.
//!
//! The local page carries every instance at its edge instant, so its stop is
//! inclusive. A source's range-end is the last instant it served, but nothing
//! says it served every instance at that instant, so a source's stop is
//! exclusive: its instances at that instant are left to the continuation,
//! which opens just past the last instant kept. When leaving them out would
//! leave the page no instance at all, the page could not advance, so the stop
//! is taken inclusively and the source is reported (clause 6.3.17): what it
//! held at that instant beyond its page is not reached. An aggregated period
//! is whole, so every stop of an aggregated merge is inclusive.
//!
//! A Scope is valid over a span rather than at an instant (clause 4.18), so
//! every page carries the Scope history of its entities whole, and no Scope
//! event is one the page or its range could end at.
//!
//! A page may hold nothing before the stop: the methods obtained no value, or
//! the source answered only attributes the query leaves out once the parts are
//! merged. It serves the history up to the stop all the same, so it ends there,
//! just short of an exclusive one, and the client reads on from it.

use crate::temporal::{
    TemporalQueryParameters,
    history_bound::{HistoryBound, Stop, StopSide},
};
use andromeda_federation::{incomplete_answer::history_cut_short, outcome::ForwardedTemporalEntities, partial_page::PartialPage};
use andromeda_http_headers::{ngsild_content_range::NgsiLdContentRange, ngsild_warning::NgsiLdWarning};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::{
    continuation::{PageEdge, TemporalContinuation},
    contributed_entities::ContributedEntities,
    instance_page::{InstancePage, PageDirection},
    window::{TemporalWindow, TimeInterval},
};
use andromeda_ngsi_ld_render::temporal::page_cut::PageCut;
use andromeda_temporal::{error::TemporalError, service::TemporalRange};
use chrono::{DateTime, Utc};
use std::collections::HashSet;

/// How complete the history a federated temporal read answers with is.
#[derive(Debug)]
pub(crate) enum HistoryCompleteness {
    /// No context source contributed or stopped short, so the local read's own
    /// range, if it cut the history short, is the response's.
    Local(Option<TemporalRange>),
    /// Context sources contributed, and every contributor answered in full.
    Complete,
    /// Context sources contributed, and at least one contributor stopped short.
    UpTo(HistoryBound),
}

/// What the merged histories are made of, which decides what a page of them
/// ends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MergedForm {
    /// Attribute instances, each at an instant.
    Instances,
    /// Aggregated periods, each whole (clause 4.5.19).
    Periods,
}

impl MergedForm {
    /// The form of `histories`: a request answers in one representation, so
    /// one aggregate makes every history of it periods.
    fn of(histories: &[TemporalHistory]) -> MergedForm {
        if histories.iter().any(|history| matches!(history, TemporalHistory::Aggregates(_))) {
            MergedForm::Periods
        } else {
            MergedForm::Instances
        }
    }

    /// What a page of this form ends on at `instant`.
    const fn edge(self, instant: DateTime<Utc>) -> PageEdge {
        match self {
            MergedForm::Instances => PageEdge::Instant(instant),
            MergedForm::Periods => PageEdge::PeriodBoundary { boundary: instant },
        }
    }
}

impl HistoryCompleteness {
    /// How complete the merge of the local read and what `sources` answered
    /// is.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when the request's temporal window
    /// cannot be read back, which validation has already ruled out.
    pub(crate) fn of(
        params: &TemporalQueryParameters,
        local: Option<TemporalRange>,
        sources: &[ForwardedTemporalEntities],
    ) -> Result<HistoryCompleteness, TemporalError> {
        if sources.iter().all(|source| source.entities.is_empty() && !source.says_where_it_stops()) {
            return Ok(HistoryCompleteness::Local(local));
        }
        // Clause 6.3.10: "backwards" with `lastN`, "forwards" without it.
        let direction = params.last_n.map_or(PageDirection::Forward, |requested| PageDirection::Backward { requested });
        let local_stop = local.as_ref().and_then(|range| local_stop(range, direction));
        let source_stops = sources.iter().flat_map(|source| {
            source.partial_pages.iter().filter_map(PartialPage::range).map(|range| Stop {
                at: range.end(),
                side: StopSide::Exclusive,
            })
        });
        let Some(stop) = local_stop.into_iter().chain(source_stops).reduce(|held, stop| held.tighter(stop, direction)) else {
            return Ok(HistoryCompleteness::Complete);
        };
        let cut_short = match stop.side {
            StopSide::Exclusive => sources
                .iter()
                .filter(|source| {
                    source
                        .partial_pages
                        .iter()
                        .filter_map(PartialPage::range)
                        .map(NgsiLdContentRange::end)
                        .any(|end| end == stop.at)
                })
                .filter_map(|source| source.registration_id.clone()) // clone: the bound outlives the answers it was read from
                .collect(),
            StopSide::Inclusive => Vec::new(),
        };
        let interval = match local {
            Some(range) => range.interval,
            None => params.window()?.interval,
        };
        Ok(HistoryCompleteness::UpTo(HistoryBound {
            interval,
            direction,
            stop,
            cut_short,
            fewest_served: None,
        }))
    }

    /// The completeness of a merge some entities of which, the ones
    /// `contributed` reads over their whole window, were gathered whole and
    /// narrowed before the page bounds them (clause 5.7.4.4).
    ///
    /// Each such entity is cut as the local read cuts one over `window` under
    /// `page` (clause 6.3.10), and the cut is a stop beside the others. It is
    /// inclusive, like the local read's, since every instance at its instant
    /// is held. A merge holding a gathered entity is bounded like one a source
    /// answered the window for, even when only a Scope probe answered, so the
    /// local read's own stop bounds the gathered entities too.
    pub(crate) fn hold_gathered(
        self,
        entities: &[TemporalHistory],
        contributed: &ContributedEntities,
        page: InstancePage,
        window: TemporalWindow,
    ) -> HistoryCompleteness {
        if contributed.is_empty() {
            return self;
        }
        let gathered = PageCut::common(entities.iter().filter_map(|entity| match entity {
            TemporalHistory::Instances(document) if document.id().is_some_and(|entity_id| contributed.reads_whole_window(entity_id)) => {
                PageCut::of_whole_streams(document, window.timeproperty, page, window.interval)
            }
            TemporalHistory::Instances(_) | TemporalHistory::Aggregates(_) => None,
        }));
        let gathered_stop = gathered.map(|cut| {
            (
                cut.direction,
                Stop {
                    at: cut.boundary,
                    side: StopSide::Inclusive,
                },
            )
        });
        match self {
            HistoryCompleteness::Local(local) => {
                let local_stop = local.as_ref().and_then(|range| Some((range.direction, local_stop(range, range.direction)?)));
                let interval = local.map_or(window.interval, |range| range.interval);
                let stop = local_stop
                    .into_iter()
                    .chain(gathered_stop)
                    .reduce(|(direction, held), (_, stop)| (direction, held.tighter(stop, direction)));
                bounded_at(interval, stop)
            }
            HistoryCompleteness::Complete => bounded_at(window.interval, gathered_stop),
            HistoryCompleteness::UpTo(mut bound) => {
                if let Some((_, stop)) = gathered_stop {
                    bound.stop = bound.stop.tighter(stop, bound.direction);
                }
                HistoryCompleteness::UpTo(bound)
            }
        }
    }

    /// Leave out of every merged entity the instances past the bound the
    /// history is complete up to, and return the clause 6.3.17 warnings of
    /// the sources whose stop had to be taken inclusively.
    ///
    /// The bound is settled here, against the histories it trims: an
    /// aggregated merge takes every stop inclusively, unless it is where the
    /// window opens, which ends no period and leaves the merge whole. An exclusive
    /// stop that
    /// would leave no instance is taken inclusively unless there is none at it
    /// and the page advances without one, and the fewest instances it admits of
    /// any stream are counted before anything is left out.
    pub(crate) fn trim(&mut self, entities: &mut [TemporalHistory], timeproperty: TimeProp) -> Vec<NgsiLdWarning> {
        let HistoryCompleteness::UpTo(bound) = self else {
            return Vec::new();
        };
        let form = MergedForm::of(entities);
        if form == MergedForm::Periods && bound.is_where_the_window_opens() {
            let warnings = bound.cut_short.iter().map(history_cut_short).collect();
            *self = HistoryCompleteness::Complete;
            return warnings;
        }
        let mut warnings = Vec::new();
        match (form, bound.stop.side) {
            (MergedForm::Periods, StopSide::Exclusive) => bound.stop.side = StopSide::Inclusive,
            (MergedForm::Instances, StopSide::Exclusive) if !bound.admits_any(entities, timeproperty) => {
                let exclusive = bound.stop;
                bound.stop.side = StopSide::Inclusive;
                if !bound.admits_any(entities, timeproperty) && bound.interval.holds(exclusive.last_served(bound.direction)) {
                    bound.stop = exclusive;
                } else {
                    warnings.extend(bound.cut_short.iter().map(history_cut_short));
                }
            }
            (MergedForm::Instances, StopSide::Exclusive) | (MergedForm::Instances | MergedForm::Periods, StopSide::Inclusive) => {}
        }
        bound.fewest_served = entities
            .iter()
            .filter_map(|entity| entity.fewest_stream_instances(timeproperty, |instant| bound.admits(instant)))
            .min()
            .map(|fewest| u64::try_from(fewest).unwrap_or(u64::MAX));
        for entity in entities {
            entity.retain_instants(timeproperty, |instant| bound.admits(instant));
        }
        warnings
    }

    /// The part of the window a `page` read backwards leaves to the next one, and
    /// `None` where it leaves none, is read forwards, or gives each attribute it
    /// names nothing already.
    pub(crate) fn rest_of_last_n(&self, page: &[TemporalHistory], timeproperty: TimeProp) -> Option<TimeInterval> {
        match self {
            HistoryCompleteness::UpTo(bound) if bound.fewest_served != Some(0) => match bound.direction {
                PageDirection::Forward => None,
                PageDirection::Backward { .. } => bound.interval.preceding(bound.served_span(page, timeproperty).0),
            },
            HistoryCompleteness::Local(_) | HistoryCompleteness::Complete | HistoryCompleteness::UpTo(_) => None,
        }
    }

    /// Count in the attributes `past` that hold an instance in the rest of the
    /// window, `None` where that isn't known. One the `page` doesn't name received
    /// nothing, and a page that names none has all there is when nothing is past it.
    ///
    /// Clause 6.3.10 has a page say how far into the history it reaches, and
    /// nothing of an attribute it gives no instance of.
    pub(crate) fn count_in(&mut self, past: Option<&HashSet<AttributeName>>, page: &[TemporalHistory]) {
        let HistoryCompleteness::UpTo(bound) = self else {
            return;
        };
        let named: HashSet<&AttributeName> = page
            .iter()
            .filter_map(TemporalHistory::instances)
            .flat_map(TemporalDocument::named_attributes)
            .collect();
        match past {
            Some(past) if past.is_empty() && named.is_empty() => *self = HistoryCompleteness::Complete,
            Some(past) if past.iter().all(|name| named.contains(name)) => {}
            Some(_) | None => bound.fewest_served = Some(0),
        }
    }

    /// The range the response reports for the `page` it answers with, and
    /// the request that continues it, or `None` when it answers with the
    /// whole history.
    pub(crate) fn range(self, page: &[TemporalHistory], timeproperty: TimeProp) -> Option<TemporalRange> {
        match self {
            HistoryCompleteness::Local(range) => range,
            HistoryCompleteness::Complete => None,
            HistoryCompleteness::UpTo(bound) => {
                let form = MergedForm::of(page);
                let (least, most) = bound.served_span(page, timeproperty);
                let edge = match bound.direction {
                    PageDirection::Forward => most,
                    PageDirection::Backward { .. } => least,
                };
                let next = TemporalContinuation::following(bound.interval, bound.direction, form.edge(edge), bound.fewest_served);
                Some(TemporalRange {
                    interval: bound.interval,
                    observed: Some((least, most)),
                    direction: bound.direction,
                    next,
                })
            }
        }
    }
}

/// Where the local read stopped short, paging in `direction`, as its range
/// `range` reports, which is the most recent instant it served forwards and
/// the least recent backwards. The local page carries every instance at its
/// edge instant, so the stop is inclusive.
fn local_stop(range: &TemporalRange, direction: PageDirection) -> Option<Stop> {
    let (least, most) = range.observed?;
    Some(Stop {
        at: match direction {
            PageDirection::Forward => most,
            PageDirection::Backward { .. } => least,
        },
        side: StopSide::Inclusive,
    })
}

/// The completeness of a merge over `interval` bounded at `stop` in the
/// direction it pages in, or complete without one.
fn bounded_at(interval: TimeInterval, stop: Option<(PageDirection, Stop)>) -> HistoryCompleteness {
    stop.map_or(HistoryCompleteness::Complete, |(direction, stop)| {
        HistoryCompleteness::UpTo(HistoryBound {
            interval,
            direction,
            stop,
            cut_short: Vec::new(),
            fewest_served: None,
        })
    })
}

#[cfg(test)]
mod tests;
