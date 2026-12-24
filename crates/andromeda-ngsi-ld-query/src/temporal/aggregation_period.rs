//! The `aggrPeriodDuration` bucket width of an aggregated temporal query
//! (clause 4.5.19).

use crate::temporal::{
    instance_page::PageDirection,
    period_grid::{PeriodGrid, lays_the_grid},
    window::TimeInterval,
};
use andromeda_ngsi_ld_lexicon::duration::{Iso8601Duration, error::Iso8601DurationError};
use chrono::{DateTime, Datelike, Months, TimeDelta, Utc};
use std::num::NonZeroU128;
use thiserror::Error;

/// The length of a day.
const MICROSECONDS_A_DAY: u64 = 86_400_000_000;

/// How many calendar boundaries are looked at for one that lays the grid. Every month
/// but February has the days any anchor keeps.
const BOUNDARIES_TO_TRY: i64 = 13;

/// Why an `aggrPeriodDuration` value is refused.
#[derive(Debug, Error)]
pub enum AggregationPeriodError {
    /// The value is neither empty nor a valid ISO 8601 duration.
    #[error("invalid aggrPeriodDuration value: {0}")]
    InvalidDuration(#[source] Iso8601DurationError),
}

/// A non-zero aggregation bucket width.
///
/// Clause 4.5.19: when `aggrPeriodDuration` is absent, empty, or zero, the
/// whole time range is aggregated into a single bucket. Those three inputs mean
/// one thing, so they all compile to no period at all and this type can only
/// ever hold a width that actually buckets. A SQL builder needs no
/// `"" | "PT0S" | "P0D"` test: a zero period cannot reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AggregationPeriod(Iso8601Duration);

impl AggregationPeriod {
    /// Parse an `aggrPeriodDuration` value.
    ///
    /// Returns `Ok(None)` for the inputs clause 4.5.19 treats as "no
    /// bucketing", and an error for a value that is neither those nor a valid
    /// ISO 8601 duration.
    ///
    /// # Errors
    ///
    /// Returns [`AggregationPeriodError::InvalidDuration`] when the value is
    /// neither one of those inputs nor a valid ISO 8601 duration.
    pub fn of_parameter(raw: &str) -> Result<Option<AggregationPeriod>, AggregationPeriodError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let duration = trimmed.parse::<Iso8601Duration>().map_err(AggregationPeriodError::InvalidDuration)?;
        if duration.is_zero() {
            return Ok(None);
        }
        Ok(Some(AggregationPeriod(duration)))
    }

    /// The ISO 8601 rendering of the bucket width, in the clause 4.5.19.1
    /// form normalized from its months, days and microseconds.
    #[must_use]
    pub fn as_iso8601(&self) -> String {
        self.0.to_string()
    }

    /// How the periods of this duration lie on the timeline: calendar for a
    /// duration with months, exact otherwise. A fraction of a month is held
    /// as 30 days, so `P0.5M` lays an exact grid.
    #[must_use]
    pub const fn grid(&self) -> PeriodGrid {
        if self.0.has_months() { PeriodGrid::Calendar } else { PeriodGrid::Exact }
    }

    /// Whether no grid of this duration, wherever its origin lies, lays more
    /// than `periods` periods over `interval`: never for an interval open at
    /// either end or a calendar grid, whose periods have no fixed length.
    ///
    /// An interval of span s overlaps at most ⌈s / w⌉ + 1 periods of width w,
    /// both counted in whole microseconds.
    #[must_use]
    pub fn spans_at_most(&self, interval: TimeInterval, periods: u32) -> bool {
        let (Some(from), Some(to)) = (interval.opening(), interval.closing()) else {
            return false;
        };
        let (Some(width), Ok(span)) = (self.0.to_std(), (*to - *from).to_std()) else {
            return false;
        };
        NonZeroU128::new(width.as_micros()).is_some_and(|width| span.as_micros().div_ceil(width.get()) < u128::from(periods))
    }

    /// Whether the period from `start` to `end` may be of this duration and holds
    /// an instant of `interval`.
    ///
    /// Clause 4.5.19.0 has an element for each period "in the time range of the
    /// query", and the range is no multiple of the duration as a rule: the last
    /// period of a grid laid from its start ends after it. A period longer than the
    /// duration is none of the query's. A month is at most 31 days long.
    #[must_use]
    pub fn reaches_into(&self, interval: TimeInterval, start: DateTime<Utc>, end: DateTime<Utc>) -> bool {
        let starts_in_time = interval.closing().is_none_or(|closing| start < *closing);
        let ends_in_time = interval.opening().is_none_or(|opening| end > *opening);
        let days = u64::from(self.0.months()) * 31 + u64::from(self.0.days());
        let longest = u128::from(days) * u128::from(MICROSECONDS_A_DAY) + u128::from(self.0.microseconds());
        starts_in_time && ends_in_time && (end - start).to_std().is_ok_and(|length| length.as_micros() <= longest)
    }

    /// Whether the grid laid from `anchor` is known to have a boundary at
    /// `boundary`: whole durations away on an exact grid, and the anchor itself on a
    /// calendar one.
    #[must_use]
    pub fn lays(&self, anchor: DateTime<Utc>, boundary: DateTime<Utc>) -> bool {
        let width = match self.grid() {
            PeriodGrid::Exact => self.0.to_std().and_then(|width| NonZeroU128::new(width.as_micros())),
            PeriodGrid::Calendar => None,
        };
        let apart = (boundary.max(anchor) - boundary.min(anchor)).to_std();
        boundary == anchor || width.zip(apart.ok()).is_some_and(|(width, apart)| apart.as_micros() % width == 0)
    }

    /// Whether the grid laid from `anchor` is known to have no boundary at
    /// `boundary`, which a calendar grid leaves open.
    #[must_use]
    pub fn misses(&self, anchor: DateTime<Utc>, boundary: DateTime<Utc>) -> bool {
        match self.grid() {
            PeriodGrid::Exact => !self.lays(anchor, boundary),
            PeriodGrid::Calendar => false,
        }
    }

    /// The boundary a page that reaches `reach` ends on, on the grid laid from
    /// `anchor`: the last one up to there in `direction`. The next page lays the same
    /// grid from it. `None` for a duration mixing months with days or time, whose
    /// pages are never cut.
    #[must_use]
    pub fn page_end(&self, anchor: DateTime<Utc>, reach: DateTime<Utc>, direction: PageDirection) -> Option<DateTime<Utc>> {
        match self.grid() {
            PeriodGrid::Exact => {
                let width = i64::try_from(self.0.to_std()?.as_micros()).ok()?;
                let past = (reach - anchor).num_microseconds()?.rem_euclid(width);
                let moved = match direction {
                    PageDirection::Forward => -past,
                    PageDirection::Backward { .. } if past == 0 => 0,
                    PageDirection::Backward { .. } => width - past,
                };
                reach.checked_add_signed(TimeDelta::microseconds(moved))
            }
            PeriodGrid::Calendar if self.is_whole_months() => {
                let width = i64::from(self.0.months());
                let apart = i64::from(reach.year() - anchor.year()) * 12 + i64::from(reach.month()) - i64::from(anchor.month());
                let nearest = apart.div_euclid(width);
                (0..BOUNDARIES_TO_TRY)
                    .map(|step| match direction {
                        PageDirection::Forward => nearest - step,
                        PageDirection::Backward { .. } => nearest + step,
                    })
                    .filter_map(|periods| {
                        let months = Months::new(u32::try_from((periods * width).unsigned_abs()).ok()?);
                        if periods < 0 {
                            anchor.checked_sub_months(months)
                        } else {
                            anchor.checked_add_months(months)
                        }
                    })
                    .find(|boundary| direction.holds(reach, *boundary) && lays_the_grid(anchor, *boundary))
            }
            PeriodGrid::Calendar => None,
        }
    }

    /// Whether the duration is months and nothing else, so every boundary of
    /// its grid is the origin moved by whole months.
    #[must_use]
    pub const fn is_whole_months(&self) -> bool {
        self.0.days() == 0 && self.0.microseconds() == 0
    }
}

/// Serialize and deserialize an optional [`AggregationPeriod`] as an ISO 8601
/// duration.
///
/// A dedicated adapter rather than a `#[serde(try_from)]` on the type itself,
/// because clause 4.5.19 folds three distinct inputs (absent, empty and zero)
/// into one meaning, and only the `Option` can express that a present value
/// deserialized to no period at all.
pub mod optional {
    use crate::temporal::aggregation_period::AggregationPeriod;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    /// Render the period when present, and JSON `null` when absent.
    ///
    /// # Errors
    ///
    /// Propagates whatever the underlying serializer reports.
    pub fn serialize<S>(period: &Option<AggregationPeriod>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match period {
            Some(period) => serializer.serialize_some(&period.as_iso8601()),
            None => serializer.serialize_none(),
        }
    }

    /// Parse an optional ISO 8601 duration into a bucket width.
    ///
    /// # Errors
    ///
    /// Returns a deserializer error when a value is present and is not an
    /// ISO 8601 duration. A zero duration is not an error: clause 4.5.19 reads
    /// it as no bucketing, which is `None`.
    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<AggregationPeriod>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw: Option<String> = Option::deserialize(deserializer)?;
        match raw {
            Some(raw) => AggregationPeriod::of_parameter(&raw).map_err(Error::custom),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::{
        aggregation_period::{AggregationPeriod, AggregationPeriodError},
        instance_page::PageDirection,
        period_grid::PeriodGrid,
        window::TimeInterval,
    };
    use andromeda_ngsi_ld_lexicon::{duration::error::Iso8601DurationError, time::date_time::NgsiLdDateTime};
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    #[test]
    fn a_period_of_one_hour_renders_as_an_iso_8601_interval() {
        let period = AggregationPeriod::of_parameter("PT1H").expect("parses").expect("non-zero");
        assert_eq!(period.as_iso8601(), "PT1H");
    }

    #[test]
    fn a_period_renders_normalized_from_its_parts() {
        for (raw, rendered) in [("PT0,5H", "PT30M"), ("P1.5M", "P1M15D")] {
            let period = AggregationPeriod::of_parameter(raw).expect("parses").expect("non-zero");
            assert_eq!(period.as_iso8601(), rendered, "{raw}");
        }
    }

    #[test]
    fn an_aggregation_period_of_zero_covers_the_whole_range() {
        // Clause 4.5.19: absent, empty and zero all mean one bucket over the
        // whole range, so none of them is representable as a period.
        for raw in ["", "   ", "PT0S", "P0D"] {
            assert_eq!(AggregationPeriod::of_parameter(raw).expect("parses"), None, "{raw}");
        }
    }

    #[test]
    fn a_value_that_is_not_an_iso_8601_duration_is_rejected() {
        let error = AggregationPeriod::of_parameter("one hour").expect_err("must reject");
        assert!(
            matches!(error, AggregationPeriodError::InvalidDuration(Iso8601DurationError::Malformed { position: 0 })),
            "got {error:?}"
        );
    }

    #[test]
    fn a_period_the_temporal_store_cannot_hold_is_rejected() {
        for (raw, refusal) in [
            ("P2147483648D", Iso8601DurationError::DaysOutOfRange),
            ("PT0.0000001S", Iso8601DurationError::FinerThanMicrosecond),
        ] {
            let error = AggregationPeriod::of_parameter(raw).expect_err("must reject");
            assert!(
                matches!(error, AggregationPeriodError::InvalidDuration(held) if held == refusal),
                "{raw}: got {error:?}"
            );
        }
    }

    /// A page read forwards ends on the last boundary before the instant it reaches, one
    /// read backwards on the first after it, and a clamped month end lays no grid.
    #[test]
    fn a_page_ends_on_the_last_boundary_it_reaches() {
        let at = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let backward = PageDirection::Backward { requested: NonZeroU32::MIN };
        for (period, anchor, reach, forward_end, backward_end) in [
            (
                "PT1H",
                "2026-11-06T00:20:00Z",
                "2026-11-06T03:00:00Z",
                Some("2026-11-06T02:20:00Z"),
                Some("2026-11-06T03:20:00Z"),
            ),
            (
                "PT1H",
                "2026-11-06T00:20:00Z",
                "2026-11-06T03:20:00Z",
                Some("2026-11-06T03:20:00Z"),
                Some("2026-11-06T03:20:00Z"),
            ),
            (
                "PT1H",
                "2026-11-06T00:20:00Z",
                "2026-11-05T23:00:00Z",
                Some("2026-11-05T22:20:00Z"),
                Some("2026-11-05T23:20:00Z"),
            ),
            (
                "P1M",
                "2026-01-15T00:00:00Z",
                "2026-03-10T00:00:00Z",
                Some("2026-02-15T00:00:00Z"),
                Some("2026-03-15T00:00:00Z"),
            ),
            (
                "P1M",
                "2026-01-30T00:00:00Z",
                "2026-03-10T00:00:00Z",
                Some("2026-01-30T00:00:00Z"),
                Some("2026-03-30T00:00:00Z"),
            ),
            ("P1M1D", "2026-01-15T00:00:00Z", "2026-03-10T00:00:00Z", None, None),
        ] {
            let laid = AggregationPeriod::of_parameter(period).expect("parses").expect("non-zero");
            let end = |direction| laid.page_end(at(anchor), at(reach), direction);
            assert_eq!(
                (end(PageDirection::Forward), end(backward)),
                (forward_end.map(at), backward_end.map(at)),
                "{period} from {anchor} to {reach}"
            );
        }
    }

    #[test]
    fn a_calendar_period_survives_parsing() {
        let period = AggregationPeriod::of_parameter("P1M").expect("parses").expect("non-zero");
        assert_eq!(period.as_iso8601(), "P1M");
    }

    /// Clause 4.5.19.1 admits a duration mixing years or months with days or
    /// time; a period of any of them lasts as long as the months it covers.
    #[test]
    fn a_duration_with_a_year_or_month_part_has_a_calendar_grid() {
        for raw in ["P1M", "P1Y", "P1M1D", "P1MT2H", "P0.5Y", "P2Y6M"] {
            let period = AggregationPeriod::of_parameter(raw).expect("parses").expect("non-zero");
            assert_eq!(period.grid(), PeriodGrid::Calendar, "{raw}");
        }
    }

    #[test]
    fn a_duration_of_years_and_months_alone_is_whole_months() {
        for raw in ["P1M", "P1Y", "P2Y6M", "P0.5Y"] {
            let period = AggregationPeriod::of_parameter(raw).expect("parses").expect("non-zero");
            assert!(period.is_whole_months(), "{raw}");
        }
    }

    #[test]
    fn a_duration_with_a_fraction_of_a_month_or_a_day_or_time_part_is_not_whole_months() {
        for raw in ["P1.5M", "P0.5M", "P1M1D", "P1MT2H", "P1W", "PT1H"] {
            let period = AggregationPeriod::of_parameter(raw).expect("parses").expect("non-zero");
            assert!(!period.is_whole_months(), "{raw}");
        }
    }

    fn between(from: &str, to: &str) -> TimeInterval {
        TimeInterval::Between {
            from: from.parse().expect("a valid instant"),
            to: to.parse().expect("a valid instant"),
        }
    }

    /// A day overlaps at most 25 hourly periods (24 plus one the origin may
    /// split), so it fits a page of 25 and not one of 24.
    #[test]
    fn a_bounded_window_on_an_exact_grid_spans_its_periods_plus_one() {
        let hourly = AggregationPeriod::of_parameter("PT1H").expect("parses").expect("non-zero");
        let day = between("2024-01-01T00:00:00Z", "2024-01-02T00:00:00Z");
        assert!(hourly.spans_at_most(day, 25));
        assert!(!hourly.spans_at_most(day, 24));
        let ten_hours = between("2026-01-01T00:00:00Z", "2026-01-01T10:00:00Z");
        assert!(hourly.spans_at_most(ten_hours, 11));
        assert!(!hourly.spans_at_most(ten_hours, 10));
        let quarter_hours = AggregationPeriod::of_parameter("PT15M").expect("parses").expect("non-zero");
        assert!(quarter_hours.spans_at_most(between("2024-01-01T00:00:00Z", "2024-01-01T00:20:00Z"), 3));
        assert!(!quarter_hours.spans_at_most(between("2024-01-01T00:00:00Z", "2024-01-01T00:20:00Z"), 2));
    }

    /// The count of an open window or a calendar grid is not known before the
    /// instances are read.
    #[test]
    fn an_open_window_or_a_calendar_grid_spans_no_known_count() {
        let hourly = AggregationPeriod::of_parameter("PT1H").expect("parses").expect("non-zero");
        let instant = "2024-01-01T00:00:00Z".parse().expect("a valid instant");
        for open in [TimeInterval::Unbounded, TimeInterval::After(instant), TimeInterval::Before(instant)] {
            assert!(!hourly.spans_at_most(open, u32::MAX), "{open:?}");
        }
        let monthly = AggregationPeriod::of_parameter("P1M").expect("parses").expect("non-zero");
        assert!(!monthly.spans_at_most(between("2024-01-01T00:00:00Z", "2024-01-02T00:00:00Z"), u32::MAX));
    }

    #[test]
    fn a_duration_of_days_and_time_has_an_exact_grid() {
        for raw in ["PT1H", "P1D", "P2W", "P1.5D", "P0.5M", "PT1H30M", "P1DT12H", "PT0.5S"] {
            let period = AggregationPeriod::of_parameter(raw).expect("parses").expect("non-zero");
            assert_eq!(period.grid(), PeriodGrid::Exact, "{raw}");
        }
    }

    /// Clause 4.5.19.1: a month is as long as the calendar makes it, so a period of
    /// one may last 31 days, and is never known to start a whole number of them from
    /// another.
    #[test]
    fn a_calendar_period_reaches_as_far_as_its_longest_months() {
        let month = AggregationPeriod::of_parameter("P1M").expect("a valid duration").expect("a period");
        let at = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let window = between("2026-01-10T00:00:00Z", "2026-02-15T00:00:00Z");
        assert!(month.reaches_into(window, at("2026-01-10T00:00:00Z"), at("2026-02-10T00:00:00Z")));
        assert!(month.reaches_into(window, at("2026-02-10T00:00:00Z"), at("2026-03-10T00:00:00Z")));
        assert!(!month.reaches_into(window, at("2026-01-10T00:00:00Z"), at("2026-02-11T00:00:00Z")));
        assert!(month.lays(at("2026-01-10T00:00:00Z"), at("2026-01-10T00:00:00Z")));
        assert!(!month.lays(at("2026-01-10T00:00:00Z"), at("2026-02-10T00:00:00Z")));
        assert!(!month.misses(at("2026-01-10T00:00:00Z"), at("2026-02-10T00:00:00Z")));
    }

    #[test]
    fn an_exact_grid_has_its_boundaries_whole_durations_apart() {
        let quarter = AggregationPeriod::of_parameter("PT15M").expect("a valid duration").expect("a period");
        let at = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        for (boundary, laid) in [("2026-01-01T09:45:00Z", true), ("2026-01-01T07:15:00Z", true), ("2026-01-01T09:46:00Z", false)] {
            assert_eq!(quarter.lays(at("2026-01-01T08:00:00Z"), at(boundary)), laid, "{boundary}");
            assert_eq!(quarter.misses(at("2026-01-01T08:00:00Z"), at(boundary)), !laid, "{boundary}");
        }
    }
}
