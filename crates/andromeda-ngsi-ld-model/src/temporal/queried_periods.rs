//! Which of the periods an answer names a query asks for.

use crate::temporal::period_bounds::PeriodBounds;
use andromeda_ngsi_ld_query::temporal::{aggregation_period::AggregationPeriod, window::TimeInterval};
use chrono::{DateTime, Utc};

/// The periods of a query over an interval (clause 4.11), told among those an
/// entity's aggregates name.
pub(crate) struct QueriedPeriods {
    /// The interval of the query.
    pub(crate) interval: TimeInterval,
    /// The duration the query cuts its periods by, and the start of the entity's
    /// first period, whichever that is, which opens the grid they lie on.
    pub(crate) grid: Option<(AggregationPeriod, DateTime<Utc>)>,
}

impl QueriedPeriods {
    /// Whether `period` is one of them: it lies wholly in the interval, or it holds
    /// an instant of it and lies on the grid. One between two boundaries of the grid
    /// overlaps the periods beside it, and the instances they share would count twice.
    pub(crate) fn hold(&self, period: &PeriodBounds) -> bool {
        self.interval.holds_period(period.start, period.end)
            || self
                .grid
                .is_some_and(|(duration, opening)| duration.reaches_into(self.interval, period.start, period.end) && !duration.misses(opening, period.start))
    }
}
