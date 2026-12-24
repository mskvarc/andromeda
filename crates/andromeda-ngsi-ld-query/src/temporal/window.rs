//! The interval of the time axis a query reads.

use crate::temporal::time_interval_error::TimeIntervalError;
use andromeda_ngsi_ld_lexicon::{time_prop::TimeProp, time_rel::TimeRel};
use chrono::{DateTime, Utc};
use typed_builder::TypedBuilder;

/// The slice of the time axis a query is bounded to (clause 4.11).
///
/// `timerel` and `timeAt` are meaningless apart (clause 5.7.3 requires both or
/// neither), `endTimeAt` belongs to `between` alone, and a `between` interval
/// closes after it opens. Stating that in the type means SQL builders need no
/// runtime checks for it, and none has to raise a *request* error from inside a
/// statement builder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeInterval {
    /// The query bounded nothing; every instant qualifies.
    Unbounded,
    /// Everything strictly before the instant.
    Before(DateTime<Utc>),
    /// Everything at or after the instant.
    After(DateTime<Utc>),
    /// Everything from `from` inclusive to `to` exclusive, `to` later than
    /// `from`.
    Between {
        /// The opening instant, inclusive.
        from: DateTime<Utc>,
        /// The closing instant, exclusive.
        to: DateTime<Utc>,
    },
}

impl TimeInterval {
    /// Build an interval from the three parameters a request carries.
    ///
    /// Clause 4.11 uses `endTimeAt` "only for the between relation", and every
    /// table carrying it gives it cardinality 1 with `between` and 0 otherwise.
    /// A `between` whose `endTimeAt` is not after its `timeAt` selects no instant
    /// (the lower bound is inclusive, the upper exclusive), so it is a malformed
    /// window rather than an empty one.
    ///
    /// # Errors
    ///
    /// Returns [`TimeIntervalError::UnpairedTimerel`] when exactly one of
    /// `timerel` and `timeAt` is present,
    /// [`TimeIntervalError::EndTimeAtRequired`] when `timerel` is `between` and
    /// no `endTimeAt` came with it, [`TimeIntervalError::EndTimeAtWithoutBetween`]
    /// when an `endTimeAt` came with any other `timerel` or with none, and
    /// [`TimeIntervalError::EndTimeAtNotAfterTimeAt`] when a `between` closes at
    /// or before the instant it opens at.
    pub fn from_parts(timerel: Option<TimeRel>, time_at: Option<DateTime<Utc>>, end_time_at: Option<DateTime<Utc>>) -> Result<TimeInterval, TimeIntervalError> {
        match (timerel, time_at, end_time_at) {
            (None, None, None) => Ok(TimeInterval::Unbounded),
            (None, Some(_), _) | (Some(_), None, _) => Err(TimeIntervalError::UnpairedTimerel),
            (Some(TimeRel::Before), Some(instant), None) => Ok(TimeInterval::Before(instant)),
            (Some(TimeRel::After), Some(instant), None) => Ok(TimeInterval::After(instant)),
            (Some(TimeRel::Between), Some(from), Some(to)) if to > from => Ok(TimeInterval::Between { from, to }),
            (Some(TimeRel::Between), Some(_), Some(_)) => Err(TimeIntervalError::EndTimeAtNotAfterTimeAt),
            (Some(TimeRel::Between), Some(_), None) => Err(TimeIntervalError::EndTimeAtRequired),
            (Some(TimeRel::Before | TimeRel::After), Some(_), Some(_)) | (None, None, Some(_)) => Err(TimeIntervalError::EndTimeAtWithoutBetween),
        }
    }

    /// The reference instant, which every bounded interval carries.
    #[must_use]
    pub const fn reference(&self) -> Option<&DateTime<Utc>> {
        match self {
            TimeInterval::Unbounded => None,
            TimeInterval::Before(instant) | TimeInterval::After(instant) | TimeInterval::Between { from: instant, .. } => Some(instant),
        }
    }

    /// The instant the interval opens at, which `after` and `between` carry.
    /// `None` when the interval reaches back without limit.
    #[must_use]
    pub const fn opening(&self) -> Option<&DateTime<Utc>> {
        match self {
            TimeInterval::Unbounded | TimeInterval::Before(_) => None,
            TimeInterval::After(from) | TimeInterval::Between { from, .. } => Some(from),
        }
    }

    /// The instant the interval closes at, which `before` and `between` carry.
    /// `None` when the interval reaches forward without limit.
    #[must_use]
    pub const fn closing(&self) -> Option<&DateTime<Utc>> {
        match self {
            TimeInterval::Unbounded | TimeInterval::After(_) => None,
            TimeInterval::Before(to) | TimeInterval::Between { to, .. } => Some(to),
        }
    }

    /// Every instant before the interval closes, those before it opens too:
    /// what is set later is in effect at no instant of the interval.
    #[must_use]
    pub const fn until_it_closes(&self) -> TimeInterval {
        match self {
            TimeInterval::Unbounded | TimeInterval::After(_) => TimeInterval::Unbounded,
            TimeInterval::Before(to) | TimeInterval::Between { to, .. } => TimeInterval::Before(*to),
        }
    }

    /// Whether the interval narrows the time axis at all.
    #[must_use]
    pub const fn is_bounded(&self) -> bool {
        !matches!(self, TimeInterval::Unbounded)
    }

    /// Whether `instant` lies in the interval, with the bounds of clause 4.11:
    /// `before` exclusive, `after` inclusive, `between` inclusive at its
    /// opening and exclusive at its closing instant.
    #[must_use]
    pub fn holds(&self, instant: DateTime<Utc>) -> bool {
        match self {
            TimeInterval::Unbounded => true,
            TimeInterval::Before(to) => instant < *to,
            TimeInterval::After(from) => instant >= *from,
            TimeInterval::Between { from, to } => instant >= *from && instant < *to,
        }
    }

    /// Whether the period from `start` to `end` lies wholly in the interval.
    /// A period's `end` closes it the way the interval's closing instant
    /// closes the interval (clause 4.5.19), so a period ending on that
    /// instant still lies in it.
    #[must_use]
    pub fn holds_period(&self, start: DateTime<Utc>, end: DateTime<Utc>) -> bool {
        self.opening().is_none_or(|opening| start >= *opening) && self.closing().is_none_or(|closing| end <= *closing)
    }

    /// What remains of the interval from `instant` on, which is where the
    /// rest of a forward page cut at `instant` is read (clause 6.3.10).
    ///
    /// `instant` itself stays in the interval: the instances sharing it may
    /// lie on both sides of the cut, so they are read again rather than
    /// skipped. A closing instant stays where it was, so what remains of a
    /// `before` interval is the `between` interval from `instant` to it.
    #[must_use]
    pub const fn resumed_at(self, instant: DateTime<Utc>) -> TimeInterval {
        match self {
            TimeInterval::Unbounded | TimeInterval::After(_) => TimeInterval::After(instant),
            TimeInterval::Before(to) | TimeInterval::Between { to, .. } => TimeInterval::Between { from: instant, to },
        }
    }

    /// What remains of the interval before `instant`, which is where the rest
    /// of a backward page cut at `instant` is read (clause 6.3.10), or `None`
    /// when no instant of the interval lies before it.
    ///
    /// `instant` itself leaves the interval: a backward page holds every
    /// instance at the instant it is cut at, and a closing instant is
    /// exclusive (clause 4.11). An opening instant stays where it was, so what
    /// remains of an `after` interval is the `between` interval from it to
    /// `instant`.
    #[must_use]
    pub fn preceding(self, instant: DateTime<Utc>) -> Option<TimeInterval> {
        match self {
            TimeInterval::Unbounded | TimeInterval::Before(_) => Some(TimeInterval::Before(instant)),
            TimeInterval::After(from) | TimeInterval::Between { from, .. } if from < instant => Some(TimeInterval::Between { from, to: instant }),
            TimeInterval::After(_) | TimeInterval::Between { .. } => None,
        }
    }

    /// The `timerel`, `timeAt` and `endTimeAt` a request spells the interval
    /// with, the three [`from_parts`](TimeInterval::from_parts) builds it from.
    #[must_use]
    pub const fn parts(self) -> (Option<TimeRel>, Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
        match self {
            TimeInterval::Unbounded => (None, None, None),
            TimeInterval::Before(instant) => (Some(TimeRel::Before), Some(instant), None),
            TimeInterval::After(instant) => (Some(TimeRel::After), Some(instant), None),
            TimeInterval::Between { from, to } => (Some(TimeRel::Between), Some(from), Some(to)),
        }
    }
}

/// The interval of the time axis a temporal query reads, and the property it
/// reads it on (clause 4.5.19).
#[derive(Debug, Clone, Copy, PartialEq, Eq, TypedBuilder)]
pub struct TemporalWindow {
    /// The slice of the time axis the query is bounded to.
    #[builder(default = TimeInterval::Unbounded)]
    pub interval: TimeInterval,
    /// The time property the window applies to.
    pub timeproperty: TimeProp,
}

impl TemporalWindow {
    /// The instant at which a Scope event placed before the window may still
    /// be in force, if any.
    ///
    /// Clause 4.18 makes the Scope valid from the time it has been set, so the
    /// Scope in force when the window opens is part of what a `scopeQ` reads
    /// (Annex C clause C.5.16). Every event before a `before` bound lies in the
    /// window already, and an unbounded window holds every event. On
    /// `deletedAt` the event in force at the start is a removal, which leaves
    /// no Scope (clause 4.5.7), so no window on it has one. The value and geo
    /// filters never read an instance placed before the window (clause 5.7.4.4
    /// steps S2 and S3).
    #[must_use]
    pub const fn in_effect_start(&self) -> Option<DateTime<Utc>> {
        match (self.timeproperty, self.interval.opening()) {
            (TimeProp::Deleted, _) | (_, None) => None,
            (TimeProp::Observed | TimeProp::Created | TimeProp::Modified, Some(start)) => Some(*start),
        }
    }

    /// The interval the Scopes in force at some instant of the window were set in:
    /// everything before it closes (clause 4.18). `None` on `deletedAt`, where
    /// removals alone stand and no Scope is in force, and without a window, which
    /// every event lies in.
    #[must_use]
    pub const fn scope_reach(&self) -> Option<TimeInterval> {
        match (self.timeproperty, self.interval) {
            (TimeProp::Deleted, _) | (_, TimeInterval::Unbounded) => None,
            (TimeProp::Observed | TimeProp::Created | TimeProp::Modified, interval) => Some(interval.until_it_closes()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::{
        time_interval_error::TimeIntervalError,
        window::{TemporalWindow, TimeInterval},
    };
    use andromeda_ngsi_ld_lexicon::{time::date_time::NgsiLdDateTime, time_prop::TimeProp, time_rel::TimeRel};
    use chrono::{DateTime, Utc};
    use pretty_assertions::assert_eq;

    fn instant(raw: &str) -> DateTime<Utc> {
        raw.parse::<NgsiLdDateTime>().expect("valid instant").get()
    }

    /// Clause 4.18 with Annex C clause C.5.16: only a window with a start, on
    /// an axis other than `deletedAt`, opens where a Scope event placed before
    /// it may still be in force.
    #[test]
    fn only_a_window_with_a_start_off_deleted_at_has_an_in_effect_start() {
        let start = instant("2024-01-01T00:00:00Z");
        let end = instant("2024-02-01T00:00:00Z");
        let window = |timeproperty, interval| TemporalWindow::builder().timeproperty(timeproperty).interval(interval).build();
        for interval in [TimeInterval::After(start), TimeInterval::Between { from: start, to: end }] {
            assert_eq!(window(TimeProp::Observed, interval).in_effect_start(), Some(start), "{interval:?}");
            assert_eq!(window(TimeProp::Modified, interval).in_effect_start(), Some(start), "{interval:?}");
            assert_eq!(window(TimeProp::Deleted, interval).in_effect_start(), None, "{interval:?}");
        }
        for interval in [TimeInterval::Before(end), TimeInterval::Unbounded] {
            assert_eq!(window(TimeProp::Observed, interval).in_effect_start(), None, "{interval:?}");
        }
    }

    /// Clause 4.18: a Scope set in the window or before it may be in force there, and
    /// one set once it has closed is in force at none of its instants.
    #[test]
    fn a_scope_in_force_in_the_window_was_set_before_it_closes() {
        let start = instant("2024-01-01T00:00:00Z");
        let end = instant("2024-02-01T00:00:00Z");
        for (interval, reach) in [
            (TimeInterval::Unbounded, None),
            (TimeInterval::Before(end), Some(TimeInterval::Before(end))),
            (TimeInterval::After(start), Some(TimeInterval::Unbounded)),
            (TimeInterval::Between { from: start, to: end }, Some(TimeInterval::Before(end))),
        ] {
            let window = |timeproperty| TemporalWindow::builder().timeproperty(timeproperty).interval(interval).build();
            assert_eq!(window(TimeProp::Observed).scope_reach(), reach, "{interval:?}");
            assert_eq!(window(TimeProp::Deleted).scope_reach(), None, "{interval:?}");
        }
    }

    #[test]
    fn no_parameters_at_all_is_an_unbounded_interval() {
        assert_eq!(TimeInterval::from_parts(None, None, None).expect("valid"), TimeInterval::Unbounded);
    }

    /// Clause 4.11: `endTimeAt` "is only used for the between relation".
    #[test]
    fn an_end_time_at_beside_any_relation_but_between_is_rejected() {
        let reference = instant("2024-01-01T00:00:00Z");
        let end = instant("2024-06-01T00:00:00Z");
        for timerel in [TimeRel::Before, TimeRel::After] {
            assert!(
                matches!(
                    TimeInterval::from_parts(Some(timerel), Some(reference), Some(end)),
                    Err(TimeIntervalError::EndTimeAtWithoutBetween)
                ),
                "{timerel}"
            );
        }
        assert!(matches!(
            TimeInterval::from_parts(None, None, Some(end)),
            Err(TimeIntervalError::EndTimeAtWithoutBetween)
        ));
    }

    /// Clause 4.11 makes `timeAt` an inclusive and `endTimeAt` an exclusive
    /// bound, so a `between` closing at or before its opening holds no instant.
    #[test]
    fn a_between_closing_at_or_before_its_opening_is_rejected() {
        let from = instant("2024-01-01T00:00:00.000002Z");
        for to in [from, instant("2024-01-01T00:00:00.000001Z"), instant("2023-12-31T00:00:00Z")] {
            assert!(
                matches!(
                    TimeInterval::from_parts(Some(TimeRel::Between), Some(from), Some(to)),
                    Err(TimeIntervalError::EndTimeAtNotAfterTimeAt)
                ),
                "{to}"
            );
        }
        let to = instant("2024-01-01T00:00:00.000003Z");
        assert_eq!(
            TimeInterval::from_parts(Some(TimeRel::Between), Some(from), Some(to)).expect("one microsecond is a window"),
            TimeInterval::Between { from, to }
        );
    }

    /// The pair fault is reported before what the `endTimeAt` is beside.
    #[test]
    fn a_half_specified_pair_is_reported_before_a_stray_end_time_at() {
        let end = instant("2024-06-01T00:00:00Z");
        assert!(matches!(
            TimeInterval::from_parts(Some(TimeRel::Between), None, Some(end)),
            Err(TimeIntervalError::UnpairedTimerel)
        ));
        assert!(matches!(
            TimeInterval::from_parts(None, Some(end), Some(end)),
            Err(TimeIntervalError::UnpairedTimerel)
        ));
    }

    #[test]
    fn between_carries_both_instants_or_is_not_constructed() {
        // Clause 5.7.3: `endTimeAt` is required exactly when `timerel` is
        // `between`, which is why no later stage has to check for it.
        let from = instant("2024-01-01T00:00:00Z");
        let to = instant("2024-06-01T00:00:00Z");
        assert_eq!(
            TimeInterval::from_parts(Some(TimeRel::Between), Some(from), Some(to)).expect("valid"),
            TimeInterval::Between { from, to }
        );
        assert!(matches!(
            TimeInterval::from_parts(Some(TimeRel::Between), Some(from), None),
            Err(TimeIntervalError::EndTimeAtRequired)
        ));
    }

    #[test]
    fn a_half_specified_pair_is_rejected() {
        let reference = instant("2024-01-01T00:00:00Z");
        assert!(matches!(
            TimeInterval::from_parts(Some(TimeRel::Before), None, None),
            Err(TimeIntervalError::UnpairedTimerel)
        ));
        assert!(matches!(
            TimeInterval::from_parts(None, Some(reference), None),
            Err(TimeIntervalError::UnpairedTimerel)
        ));
    }

    #[test]
    fn each_relation_opens_and_closes_where_it_bounds_the_axis() {
        let reference = instant("2024-01-01T00:00:00Z");
        let end = instant("2024-01-01T03:00:00Z");
        let between = TimeInterval::Between { from: reference, to: end };
        assert_eq!((TimeInterval::Unbounded.opening(), TimeInterval::Unbounded.closing()), (None, None));
        assert_eq!(
            (TimeInterval::Before(reference).opening(), TimeInterval::Before(reference).closing()),
            (None, Some(&reference))
        );
        assert_eq!(
            (TimeInterval::After(reference).opening(), TimeInterval::After(reference).closing()),
            (Some(&reference), None)
        );
        assert_eq!((between.opening(), between.closing()), (Some(&reference), Some(&end)));
    }

    #[test]
    fn an_interval_is_open_at_its_start_until_it_closes() {
        let start = instant("2024-01-01T00:00:00Z");
        let end = instant("2024-02-01T00:00:00Z");
        for closing in [TimeInterval::Before(end), TimeInterval::Between { from: start, to: end }] {
            assert_eq!(closing.until_it_closes(), TimeInterval::Before(end));
        }
        for open in [TimeInterval::Unbounded, TimeInterval::After(start)] {
            assert_eq!(open.until_it_closes(), TimeInterval::Unbounded);
        }
    }

    #[test]
    fn a_resumed_interval_opens_at_the_cut_and_keeps_its_closing_instant() {
        let start = instant("2024-01-01T00:00:00Z");
        let cut = instant("2024-01-02T00:00:00Z");
        let end = instant("2024-02-01T00:00:00Z");
        assert_eq!(TimeInterval::After(start).resumed_at(cut), TimeInterval::After(cut));
        assert_eq!(TimeInterval::Unbounded.resumed_at(cut), TimeInterval::After(cut));
        assert_eq!(TimeInterval::Before(end).resumed_at(cut), TimeInterval::Between { from: cut, to: end });
        assert_eq!(
            TimeInterval::Between { from: start, to: end }.resumed_at(cut),
            TimeInterval::Between { from: cut, to: end }
        );
    }

    #[test]
    fn a_preceding_interval_closes_at_the_cut_and_keeps_its_opening_instant() {
        let start = instant("2024-01-01T00:00:00Z");
        let cut = instant("2024-01-02T00:00:00Z");
        let end = instant("2024-02-01T00:00:00Z");
        assert_eq!(TimeInterval::After(start).preceding(cut), Some(TimeInterval::Between { from: start, to: cut }));
        assert_eq!(TimeInterval::Unbounded.preceding(cut), Some(TimeInterval::Before(cut)));
        assert_eq!(TimeInterval::Before(end).preceding(cut), Some(TimeInterval::Before(cut)));
        assert_eq!(
            TimeInterval::Between { from: start, to: end }.preceding(cut),
            Some(TimeInterval::Between { from: start, to: cut })
        );
    }

    /// Clause 4.11 makes the opening instant inclusive and the closing one
    /// exclusive, so an interval opening at the cut holds nothing before it.
    #[test]
    fn nothing_precedes_a_cut_at_or_before_the_opening_instant() {
        let start = instant("2024-01-02T00:00:00Z");
        let end = instant("2024-02-01T00:00:00Z");
        assert_eq!(TimeInterval::After(start).preceding(start), None);
        assert_eq!(TimeInterval::Between { from: start, to: end }.preceding(start), None);
        assert_eq!(TimeInterval::After(start).preceding(instant("2024-01-01T00:00:00Z")), None);
    }

    #[test]
    fn an_interval_spells_back_the_parts_it_is_built_from() {
        let from = instant("2024-01-01T00:00:00Z");
        let to = instant("2024-02-01T00:00:00Z");
        for interval in [
            TimeInterval::Unbounded,
            TimeInterval::Before(to),
            TimeInterval::After(from),
            TimeInterval::Between { from, to },
        ] {
            let (timerel, time_at, end_time_at) = interval.parts();
            assert_eq!(TimeInterval::from_parts(timerel, time_at, end_time_at).expect("valid parts"), interval);
        }
    }

    /// Clause 4.11: `before` is an exclusive bound, `after` an inclusive one,
    /// and `between` includes its opening and excludes its closing instant.
    #[test]
    fn an_interval_holds_the_instants_of_clause_4_11() {
        let from = instant("2024-01-01T00:00:00Z");
        let to = instant("2024-01-02T00:00:00Z");
        let earlier = instant("2023-12-31T23:59:59Z");
        let inside = instant("2024-01-01T12:00:00Z");
        assert!(TimeInterval::Unbounded.holds(earlier));
        assert!(TimeInterval::Before(to).holds(inside));
        assert!(!TimeInterval::Before(to).holds(to));
        assert!(TimeInterval::After(from).holds(from));
        assert!(!TimeInterval::After(from).holds(earlier));
        let between = TimeInterval::Between { from, to };
        assert!(between.holds(from));
        assert!(between.holds(inside));
        assert!(!between.holds(to));
        assert!(!between.holds(earlier));
    }

    /// A period lies in the interval when it opens at or after its opening
    /// instant and closes at or before its closing instant.
    #[test]
    fn an_interval_holds_the_periods_lying_wholly_in_it() {
        let from = instant("2024-01-01T00:00:00Z");
        let to = instant("2024-01-02T00:00:00Z");
        let between = TimeInterval::Between { from, to };
        assert!(between.holds_period(instant("2024-01-01T00:00:00Z"), instant("2024-01-01T01:00:00Z")));
        assert!(between.holds_period(instant("2024-01-01T23:00:00Z"), instant("2024-01-02T00:00:00Z")));
        assert!(!between.holds_period(instant("2023-12-31T23:00:00Z"), instant("2024-01-01T00:00:00Z")));
        assert!(!between.holds_period(instant("2024-01-01T23:00:00Z"), instant("2024-01-02T01:00:00Z")));
        assert!(TimeInterval::After(from).holds_period(instant("2024-01-01T00:00:00Z"), instant("2030-01-01T00:00:00Z")));
        assert!(!TimeInterval::Before(to).holds_period(instant("2024-01-01T23:00:00Z"), instant("2024-01-02T01:00:00Z")));
        assert!(TimeInterval::Unbounded.holds_period(instant("1990-01-01T00:00:00Z"), instant("2090-01-01T00:00:00Z")));
    }

    #[test]
    fn every_bounded_interval_carries_its_reference_instant() {
        let reference = instant("2024-01-01T00:00:00Z");
        assert_eq!(TimeInterval::Unbounded.reference(), None);
        assert_eq!(TimeInterval::Before(reference).reference(), Some(&reference));
    }
}
