//! The bounds of one aggregation period (ETSI GS CIM 009 clause 4.5.19).

use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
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

    /// The period with each side `interval` bounds at that bound, and a side
    /// it leaves open where it is.
    #[must_use]
    pub fn bounded_by(self, interval: TimeInterval) -> PeriodBounds {
        PeriodBounds {
            start: interval.opening().copied().unwrap_or(self.start),
            end: interval.closing().copied().unwrap_or(self.end),
        }
    }

    /// Whether `other` starts and ends within the period.
    #[must_use]
    pub fn covers(&self, other: &PeriodBounds) -> bool {
        self.start <= other.start && other.end <= self.end
    }

    /// The part of the period `other` shares, or `None` when they are apart.
    #[must_use]
    pub fn shared_with(self, other: PeriodBounds) -> Option<PeriodBounds> {
        let start = self.start.max(other.start);
        let end = self.end.min(other.end);
        (start <= end).then_some(PeriodBounds { start, end })
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::period_bounds::PeriodBounds;
    use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
    use chrono::{DateTime, Utc};

    fn at(hour: u32) -> DateTime<Utc> {
        format!("2024-01-01T{hour:02}:00:00Z").parse().expect("a valid instant")
    }

    fn period(start: u32, end: u32) -> PeriodBounds {
        PeriodBounds {
            start: at(start),
            end: at(end),
        }
    }

    /// Clause 4.11: `after` bounds the start alone, `before` the end alone and
    /// `between` both.
    #[test]
    fn a_side_the_interval_bounds_is_its_bound() {
        for (interval, bounded) in [
            (TimeInterval::Unbounded, period(8, 12)),
            (TimeInterval::After(at(6)), period(6, 12)),
            (TimeInterval::Before(at(18)), period(8, 18)),
            (TimeInterval::Between { from: at(6), to: at(18) }, period(6, 18)),
        ] {
            pretty_assertions::assert_eq!(period(8, 12).bounded_by(interval), bounded, "{interval:?}");
        }
    }

    #[test]
    fn a_period_shares_with_another_what_lies_in_both() {
        for (other, shared, covered) in [
            (period(9, 10), Some(period(9, 10)), true),
            (period(6, 10), Some(period(8, 10)), false),
            (period(12, 14), Some(period(12, 12)), false),
            (period(13, 14), None, false),
        ] {
            pretty_assertions::assert_eq!(period(8, 12).shared_with(other), shared, "{other:?}");
            pretty_assertions::assert_eq!(period(8, 12).covers(&other), covered, "{other:?}");
        }
    }
}
