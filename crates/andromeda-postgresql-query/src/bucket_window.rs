//! The windows a temporal geo-query reads a stream's geometries for through
//! the stream buckets of `observedAt`.
//!
//! The buckets summarise each stream by `observedAt` alone. A window on
//! `createdAt`, `modifiedAt` or `deletedAt` is on an axis that carries the
//! write instant, which no bucket keys, and an unbounded window is met by
//! every bucket, so neither reads them.

use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
use andromeda_postgresql_stored_form::stream_bucket::ends_after;
use sea_query::{Condition, Expr, ExprTrait, SimpleExpr};

/// A window on `observedAt` that opens or closes at an instant, which the
/// stream buckets summarise.
#[derive(Debug, Clone, Copy)]
pub struct BucketWindow(TimeInterval);

impl BucketWindow {
    /// The bucket window of a temporal query's window `interval` on
    /// `timeproperty`: `None` on an axis other than `observedAt` and for an
    /// unbounded window.
    #[must_use]
    pub const fn of(timeproperty: TimeProp, interval: TimeInterval) -> Option<BucketWindow> {
        match (timeproperty, interval) {
            (TimeProp::Observed, TimeInterval::Before(_) | TimeInterval::After(_) | TimeInterval::Between { .. }) => Some(BucketWindow(interval)),
            (TimeProp::Observed, TimeInterval::Unbounded) | (TimeProp::Created | TimeProp::Modified | TimeProp::Deleted, _) => None,
        }
    }

    /// The buckets starting at `bucket_start` that meet the window: those that
    /// end after it opens and start before it closes, each bound stated on
    /// the bucket's start, so an index keyed on it answers them.
    #[must_use]
    pub fn buckets(&self, bucket_start: &SimpleExpr) -> Condition {
        // clone: the bucket start is compared with each bound of the window.
        let start = || bucket_start.clone();
        match self.0 {
            TimeInterval::Unbounded => Condition::all(),
            TimeInterval::Before(closing) => Condition::all().add(start().lt(closing)),
            TimeInterval::After(opening) => Condition::all().add(ends_after(start(), Expr::val(opening))),
            TimeInterval::Between { from, to } => Condition::all().add(ends_after(start(), Expr::val(from))).add(start().lt(to)),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::bucket_window::BucketWindow;
    use andromeda_ngsi_ld_lexicon::{time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use chrono::{DateTime, Utc};
    use sea_query::{Alias, Expr, Query, SimpleExpr};

    fn instant(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
    }

    fn bucket_start() -> SimpleExpr {
        Expr::col((Alias::new("b"), Alias::new("bucket_start")))
    }

    #[test]
    fn only_a_bounded_window_on_observed_at_reads_the_buckets() {
        let between = TimeInterval::Between {
            from: instant("2026-11-30T10:00:00Z"),
            to: instant("2026-11-30T11:00:00Z"),
        };
        assert!(BucketWindow::of(TimeProp::Observed, between).is_some());
        assert!(BucketWindow::of(TimeProp::Observed, TimeInterval::Before(instant("2026-11-30T10:00:00Z"))).is_some());
        assert!(BucketWindow::of(TimeProp::Observed, TimeInterval::After(instant("2026-11-30T10:00:00Z"))).is_some());
        assert!(BucketWindow::of(TimeProp::Observed, TimeInterval::Unbounded).is_none());
        for axis in [TimeProp::Created, TimeProp::Modified, TimeProp::Deleted] {
            assert!(BucketWindow::of(axis, between).is_none(), "{axis}");
        }
    }

    /// Clause 4.11 bounds `before` exclusively and `after` inclusively, and a
    /// bucket `[start, start + 15 minutes)` holds an instant of `[opening,
    /// closing)` exactly when it starts before the closing and ends after the
    /// opening.
    #[test]
    fn each_relation_bounds_the_buckets_on_the_sides_it_bounds_the_window() {
        let opening = instant("2026-11-30T10:00:00Z");
        let closing = instant("2026-11-30T11:00:00Z");
        let windows = [
            TimeInterval::Before(closing),
            TimeInterval::After(opening),
            TimeInterval::Between { from: opening, to: closing },
        ];
        for (index, interval) in windows.into_iter().enumerate() {
            let window = BucketWindow::of(TimeProp::Observed, interval).expect("a bounded window on observedAt");
            let statement = Query::select().expr(Expr::val(1)).cond_where(window.buckets(&bucket_start())).to_owned();
            assert_statement_snapshot!(
                format!("bucket-window-each-relation-bounds-the-buckets-on-the-sides-it-bounds-the-window-{}", index + 1),
                statement
            );
        }
    }
}
