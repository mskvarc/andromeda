//! Where the merged history of a federated temporal read stops being complete
//! (clause 6.3.10).

use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::{aggregation_period::AggregationPeriod, instance_page::PageDirection, window::TimeInterval};
use chrono::{DateTime, TimeDelta, Utc};
use std::num::NonZeroU32;

/// Whether the instances at a stop's instant are on the complete side of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StopSide {
    /// Every instance at the instant was served.
    Inclusive,
    /// Some instance at the instant may not have been served.
    Exclusive,
}

/// Where one contributor stopped short, in the direction the response is
/// paged in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stop {
    /// The instant the contributor stopped at.
    pub(super) at: DateTime<Utc>,
    /// Whether the instances at that instant were all served.
    pub(super) side: StopSide,
}

impl Stop {
    /// The last instant, in `direction`, a page complete up to this stop
    /// serves: instants are of microsecond precision (clause 4.6.3).
    pub(super) fn last_served(self, direction: PageDirection) -> DateTime<Utc> {
        match (self.side, direction) {
            (StopSide::Inclusive, _) => self.at,
            (StopSide::Exclusive, PageDirection::Forward) => self.at - TimeDelta::microseconds(1),
            (StopSide::Exclusive, PageDirection::Backward { .. }) => self.at + TimeDelta::microseconds(1),
        }
    }

    /// The tighter of two stops: forwards the earlier, backwards the later,
    /// and of two at one instant the exclusive one, which admits less.
    pub(super) fn tighter(self, other: Stop, direction: PageDirection) -> Stop {
        let other_first = match direction {
            PageDirection::Forward => other.at < self.at,
            PageDirection::Backward { .. } => other.at > self.at,
        };
        if other_first || (other.at == self.at && other.side == StopSide::Exclusive) {
            other
        } else {
            self
        }
    }
}

/// The instant the merged history is complete up to, in the direction the
/// response is paged in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HistoryBound {
    /// The interval the request asked for, which fixes the range-start and
    /// the window the continuation reads.
    pub(super) interval: TimeInterval,
    /// The direction the rest of the history is paged in.
    pub(super) direction: PageDirection,
    /// The tightest stop of every contributor.
    pub(super) stop: Stop,
    /// The registrations of the sources whose exclusive stop is the bound,
    /// which are reported when the stop has to be taken inclusively.
    pub(super) cut_short: Vec<Identifier>,
    /// The duration of the periods the history is aggregated over, when it is.
    pub(super) period: Option<AggregationPeriod>,
    /// The most instances any attribute is still owed past a page read backwards,
    /// once that is settled.
    pub(super) owed: Option<NonZeroU32>,
}

impl HistoryBound {
    /// Whether an instance at `instant` lies on the complete side of the bound.
    pub(super) fn admits(&self, instant: DateTime<Utc>) -> bool {
        match (self.direction, self.stop.side) {
            (PageDirection::Forward, StopSide::Inclusive) => instant <= self.stop.at,
            (PageDirection::Forward, StopSide::Exclusive) => instant < self.stop.at,
            (PageDirection::Backward { .. }, StopSide::Inclusive) => instant >= self.stop.at,
            (PageDirection::Backward { .. }, StopSide::Exclusive) => instant > self.stop.at,
        }
    }

    /// The least and most recent instants of `page`, the history the bound admits.
    /// A page that holds nothing serves the history up to its stop all the same.
    pub(super) fn served_span(&self, page: &[TemporalHistory], timeproperty: TimeProp) -> (DateTime<Utc>, DateTime<Utc>) {
        instant_span(page, timeproperty).unwrap_or_else(|| {
            let served = self.stop.last_served(self.direction);
            (served, served)
        })
    }

    /// Move the bound back to the boundary of a period it reaches, on the grid
    /// `entities` are aggregated on, which a window lays from where it opens.
    ///
    /// A source may stop inside a period (clause 6.3.10 has it name an instant, and no
    /// boundary). What a holder has of that period is left out with the rest of it, so
    /// the next page has to open where it starts.
    pub(super) fn end_on_the_grid(&mut self, entities: &[TemporalHistory], timeproperty: TimeProp) {
        let first_period = || instant_span(entities, timeproperty).map(|(earliest, _)| earliest);
        let anchor = self.interval.opening().copied().or_else(first_period);
        let end = self
            .period
            .zip(anchor)
            .and_then(|(period, anchor)| period.page_end(anchor, self.stop.at, self.direction));
        self.stop.at = end.unwrap_or(self.stop.at);
    }

    /// Whether the bound lies where the window is first read, so that no period of
    /// it is complete.
    pub(super) fn is_where_the_window_opens(&self) -> bool {
        match self.direction {
            PageDirection::Forward => self.interval.opening().is_some_and(|opening| self.stop.at <= *opening),
            PageDirection::Backward { .. } => self.interval.closing().is_some_and(|closing| self.stop.at >= *closing),
        }
    }

    /// Whether the bound admits any instance of `entities`.
    pub(super) fn admits_any(&self, entities: &[TemporalHistory], timeproperty: TimeProp) -> bool {
        instant_span(entities, timeproperty).is_some_and(|(least, most)| match self.direction {
            PageDirection::Forward => self.admits(least),
            PageDirection::Backward { .. } => self.admits(most),
        })
    }
}

/// The least and most recent instants any instance of any of `histories`
/// carries on `timeproperty`.
fn instant_span(histories: &[TemporalHistory], timeproperty: TimeProp) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    histories
        .iter()
        .filter_map(|history| history.instant_span(timeproperty))
        .fold(None, |span, (least, most)| {
            Some(span.map_or((least, most), |(held_least, held_most): (DateTime<Utc>, DateTime<Utc>)| {
                (held_least.min(least), held_most.max(most))
            }))
        })
}
