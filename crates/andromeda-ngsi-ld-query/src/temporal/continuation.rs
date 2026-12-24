//! The request that continues a partial temporal response without serving any
//! instance twice (clause 6.3.10).
//!
//! Clause 6.3.10 says where a page stops but defines no request that resumes
//! after it. A page carries the instances at its edge instant whole, and
//! clause 4.11 makes `after` and the `between` opening inclusive, so a forward
//! continuation opening at the edge would serve that instant again. It opens
//! one microsecond past it instead: stored instants are microsecond precision,
//! and clause 4.6.3 instants with a finer fraction are refused, so no instance
//! lies between the edge and that opening. `before` and the `between` closing
//! are exclusive, so a backward continuation closes at the edge itself.
//!
//! An aggregated page ends on a period boundary, which the next period opens
//! at (clause 4.5.19), so a forward continuation opens on the boundary itself
//! and lays its grid from there. A calendar grid laid from a boundary is the
//! grid of the page only when the boundary lays it (see
//! [`crate::temporal::period_grid::lays_the_grid`]), so the page server ends a
//! calendar page on such a boundary only. An exact grid laid from any of its
//! boundaries is the same grid.
//!
//! A backward page answers a `lastN` it stops short of, and the continuation asks
//! for the most instances any attribute is still owed of it. What each of them is
//! owed goes with the request ([`crate::temporal::owed_instances`]), so the pages
//! together serve no attribute more than its `lastN`.

use crate::temporal::{instance_page::PageDirection, window::TimeInterval};
use chrono::{DateTime, TimeDelta, Utc};
use std::num::NonZeroU32;

/// What a partial temporal page ends on, in the direction it is paged in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageEdge {
    /// An instance page: the most recent instant it serves forwards, or the
    /// least recent backwards, with every instance at that instant served.
    Instant(DateTime<Utc>),
    /// An aggregated page: the end of its last period forwards, or the start
    /// of its oldest period backwards.
    PeriodBoundary {
        /// The boundary the page ends on.
        boundary: DateTime<Utc>,
    },
}

impl PageEdge {
    /// The instant the edge lies at.
    #[must_use]
    pub const fn instant(self) -> DateTime<Utc> {
        match self {
            PageEdge::Instant(instant) | PageEdge::PeriodBoundary { boundary: instant } => instant,
        }
    }

    /// The instant a forward continuation opens at, or `None` when the time
    /// axis ends before it.
    fn forward_opening(self) -> Option<DateTime<Utc>> {
        match self {
            PageEdge::Instant(instant) => instant.checked_add_signed(TimeDelta::microseconds(1)),
            PageEdge::PeriodBoundary { boundary } => Some(boundary),
        }
    }
}

/// The window and `lastN` of the request that continues a partial temporal
/// response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemporalContinuation {
    /// The window of the time axis the continuation reads.
    pub interval: TimeInterval,
    /// The `lastN` the continuation asks for; `None` on a forward walk, which
    /// carries none.
    pub last_n: Option<NonZeroU32>,
}

impl TemporalContinuation {
    /// The continuation of a page of `interval` paged in `direction` and
    /// ending on `edge`, or `None` when nothing of the request remains.
    ///
    /// `owed` is the most instances any attribute is still owed past a backward
    /// page, `None` when that is none or isn't known; a forward page owes no count.
    #[must_use]
    pub fn following(interval: TimeInterval, direction: PageDirection, edge: PageEdge, owed: Option<NonZeroU32>) -> Option<TemporalContinuation> {
        match direction {
            PageDirection::Forward => {
                let opening = edge.forward_opening()?;
                let interval = match interval {
                    TimeInterval::Unbounded | TimeInterval::After(_) => TimeInterval::After(opening),
                    TimeInterval::Before(to) | TimeInterval::Between { to, .. } if opening < to => TimeInterval::Between { from: opening, to },
                    TimeInterval::Before(_) | TimeInterval::Between { .. } => return None,
                };
                Some(TemporalContinuation { interval, last_n: None })
            }
            PageDirection::Backward { .. } => Some(TemporalContinuation {
                last_n: Some(owed?),
                interval: interval.preceding(edge.instant())?,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::{
        continuation::{PageEdge, TemporalContinuation},
        instance_page::PageDirection,
        window::TimeInterval,
    };
    use andromeda_ngsi_ld_lexicon::time::date_time::NgsiLdDateTime;
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    fn at(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
    }

    fn forward(interval: TimeInterval, edge: PageEdge) -> Option<TemporalContinuation> {
        TemporalContinuation::following(interval, PageDirection::Forward, edge, None)
    }

    /// A backward page of a `lastN` of 5000 that still owes `owed` instances.
    fn backward(interval: TimeInterval, edge: PageEdge, owed: u32) -> Option<TemporalContinuation> {
        let direction = PageDirection::Backward {
            requested: NonZeroU32::new(5000).expect("a positive lastN"),
        };
        TemporalContinuation::following(interval, direction, edge, NonZeroU32::new(owed))
    }

    fn edge_0119() -> PageEdge {
        PageEdge::Instant(at("2020-01-01T01:19:00Z"))
    }

    fn edge_0101() -> PageEdge {
        PageEdge::Instant(at("2020-01-01T01:01:00Z"))
    }

    fn last_n(n: u32) -> Option<NonZeroU32> {
        NonZeroU32::new(n)
    }

    #[test]
    fn a_forward_after_page_continues_one_microsecond_past_its_edge() {
        assert_eq!(
            forward(TimeInterval::After(at("2020-01-01T00:00:00Z")), edge_0119()),
            Some(TemporalContinuation {
                interval: TimeInterval::After(at("2020-01-01T01:19:00.000001Z")),
                last_n: None,
            })
        );
    }

    #[test]
    fn a_forward_between_page_continues_past_its_edge_to_the_same_closing_instant() {
        let interval = TimeInterval::Between {
            from: at("2020-01-01T00:00:00Z"),
            to: at("2020-01-01T02:00:00Z"),
        };
        assert_eq!(
            forward(interval, edge_0119()).map(|next| next.interval),
            Some(TimeInterval::Between {
                from: at("2020-01-01T01:19:00.000001Z"),
                to: at("2020-01-01T02:00:00Z"),
            })
        );
    }

    /// What remains of a `before` window past the edge is the `between`
    /// window from just past the edge to its closing instant.
    #[test]
    fn a_forward_before_page_continues_as_a_between_window() {
        assert_eq!(
            forward(TimeInterval::Before(at("2020-01-01T02:00:00Z")), edge_0119()).map(|next| next.interval),
            Some(TimeInterval::Between {
                from: at("2020-01-01T01:19:00.000001Z"),
                to: at("2020-01-01T02:00:00Z"),
            })
        );
    }

    #[test]
    fn a_forward_unbounded_page_continues_as_an_after_window() {
        assert_eq!(
            forward(TimeInterval::Unbounded, edge_0119()).map(|next| next.interval),
            Some(TimeInterval::After(at("2020-01-01T01:19:00.000001Z")))
        );
    }

    /// The window closes exactly where the continuation would open, so no
    /// instant of it remains.
    #[test]
    fn a_forward_page_ending_one_microsecond_before_the_closing_instant_has_no_continuation() {
        let interval = TimeInterval::Between {
            from: at("2020-01-01T00:00:00Z"),
            to: at("2020-01-01T01:19:00.000001Z"),
        };
        assert_eq!(forward(interval, edge_0119()), None);
    }

    /// Clause 4.5.19: the next period opens on the boundary the page ends on.
    #[test]
    fn a_forward_aggregated_page_continues_on_its_period_boundary() {
        assert_eq!(
            forward(
                TimeInterval::After(at("2020-01-01T00:00:00Z")),
                PageEdge::PeriodBoundary {
                    boundary: at("2020-01-01T19:00:00Z"),
                }
            )
            .map(|next| next.interval),
            Some(TimeInterval::After(at("2020-01-01T19:00:00Z")))
        );
    }

    /// The 31st of January is a month end, so the grid it lays is one of month
    /// ends, and 29 February is a boundary that lays it again.
    #[test]
    fn a_forward_calendar_page_continues_on_a_boundary_that_lays_its_grid() {
        assert_eq!(
            forward(
                TimeInterval::After(at("2020-01-31T00:00:00Z")),
                PageEdge::PeriodBoundary {
                    boundary: at("2020-02-29T00:00:00Z"),
                }
            ),
            Some(TemporalContinuation {
                interval: TimeInterval::After(at("2020-02-29T00:00:00Z")),
                last_n: None,
            })
        );
    }

    #[test]
    fn a_backward_before_page_continues_before_its_edge_with_the_rest_of_its_last_n() {
        assert_eq!(
            backward(TimeInterval::Before(at("2020-01-01T02:00:00Z")), edge_0101(), 4000),
            Some(TemporalContinuation {
                interval: TimeInterval::Before(at("2020-01-01T01:01:00Z")),
                last_n: last_n(4000),
            })
        );
    }

    #[test]
    fn a_backward_between_page_continues_from_the_same_opening_to_its_edge() {
        let interval = TimeInterval::Between {
            from: at("2020-01-01T00:00:00Z"),
            to: at("2020-01-01T02:00:00Z"),
        };
        assert_eq!(
            backward(interval, edge_0101(), 4000),
            Some(TemporalContinuation {
                interval: TimeInterval::Between {
                    from: at("2020-01-01T00:00:00Z"),
                    to: at("2020-01-01T01:01:00Z"),
                },
                last_n: last_n(4000),
            })
        );
    }

    #[test]
    fn a_backward_after_page_continues_as_a_between_window() {
        assert_eq!(
            backward(TimeInterval::After(at("2020-01-01T00:00:00Z")), edge_0101(), 4000),
            Some(TemporalContinuation {
                interval: TimeInterval::Between {
                    from: at("2020-01-01T00:00:00Z"),
                    to: at("2020-01-01T01:01:00Z"),
                },
                last_n: last_n(4000),
            })
        );
    }

    #[test]
    fn a_backward_unbounded_page_continues_as_a_before_window() {
        assert_eq!(
            backward(TimeInterval::Unbounded, edge_0101(), 4000),
            Some(TemporalContinuation {
                interval: TimeInterval::Before(at("2020-01-01T01:01:00Z")),
                last_n: last_n(4000),
            })
        );
    }

    #[test]
    fn a_backward_page_that_owes_nothing_has_no_continuation() {
        assert_eq!(backward(TimeInterval::Unbounded, edge_0101(), 0), None);
    }

    /// The oldest kept period starts on the boundary, which an exclusive
    /// `before` leaves to the page already served. A backward continuation
    /// is laid from its own boundary, whatever grid the page lies on.
    #[test]
    fn a_backward_aggregated_page_continues_before_its_period_boundary() {
        assert_eq!(
            backward(
                TimeInterval::Before(at("2020-01-02T00:00:00Z")),
                PageEdge::PeriodBoundary {
                    boundary: at("2020-01-01T10:00:00Z"),
                },
                4000
            ),
            Some(TemporalContinuation {
                interval: TimeInterval::Before(at("2020-01-01T10:00:00Z")),
                last_n: last_n(4000),
            })
        );
    }

    #[test]
    fn a_forward_page_ending_at_the_last_representable_instant_has_no_continuation() {
        assert_eq!(forward(TimeInterval::Unbounded, PageEdge::Instant(DateTime::<Utc>::MAX_UTC)), None);
    }

    /// The window opens at the edge, so nothing of it lies before the edge.
    #[test]
    fn a_backward_page_ending_on_the_opening_instant_has_no_continuation() {
        assert_eq!(backward(TimeInterval::After(at("2020-01-01T01:01:00Z")), edge_0101(), 4000), None);
    }
}
