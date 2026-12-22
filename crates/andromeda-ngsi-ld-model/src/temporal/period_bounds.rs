//! The bounds of one aggregation period (ETSI GS CIM 009 clause 4.5.19).

use chrono::{DateTime, Utc};

/// The start and the end of one aggregation period.
///
/// Clause 4.5.19 writes both beside every aggregate, each a `DateTime`, so a
/// period always has the two. Periods order by their start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PeriodBounds {
    /// The start of the period.
    pub start: DateTime<Utc>,
    /// The end of the period.
    pub end: DateTime<Utc>,
}

impl PeriodBounds {
    /// The least recent start and the most recent end of any of `periods`, or
    /// `None` when there is none.
    #[must_use]
    pub fn widest(periods: impl IntoIterator<Item = PeriodBounds>) -> Option<PeriodBounds> {
        periods.into_iter().reduce(|widest, period| PeriodBounds {
            start: widest.start.min(period.start),
            end: widest.end.max(period.end),
        })
    }
}
