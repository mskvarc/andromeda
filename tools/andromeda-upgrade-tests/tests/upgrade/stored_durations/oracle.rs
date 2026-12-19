//! The interval a stored duration text converts to, computed exactly in
//! decimal: the conversion's own rules, reached without PostgreSQL.
//!
//! A text of the stored grammar, `P`, then optional years, months and days,
//! then an optional `T` with optional hours, minutes and seconds, each a run
//! of digits with an optional full stop and digits, is carried field by
//! field: the months are 12 times the years plus the months; the days are the
//! days plus 30 for each month of the months' fraction; the microseconds are
//! those of the hours, minutes and seconds plus 86,400,000,000 for each day of
//! the days' fraction, rounded to the nearest, a half away from zero. A text
//! past a field's bound, at every bound at once, or of another shape converts
//! to nothing.

use andromeda_ngsi_ld_lexicon::duration::Iso8601Duration;
use bigdecimal::{BigDecimal, RoundingMode, ToPrimitive};
use sqlx::postgres::types::PgInterval;

/// An interval's three fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fields {
    /// Whole months.
    pub(crate) months: i64,
    /// Whole days.
    pub(crate) days: i64,
    /// Whole microseconds of time.
    pub(crate) microseconds: i64,
}

impl Fields {
    /// `months` months, `days` days and `microseconds` microseconds.
    pub(crate) const fn new(months: i64, days: i64, microseconds: i64) -> Fields {
        Fields { months, days, microseconds }
    }

    /// The fields of a stored interval.
    pub(crate) fn of_interval(interval: &PgInterval) -> Fields {
        Fields {
            months: i64::from(interval.months),
            days: i64::from(interval.days),
            microseconds: interval.microseconds,
        }
    }

    /// The fields of a duration the broker reads.
    pub(crate) fn of_duration(duration: Iso8601Duration) -> Option<Fields> {
        Some(Fields {
            months: i64::from(duration.months()),
            days: i64::from(duration.days()),
            microseconds: i64::try_from(duration.microseconds()).ok()?,
        })
    }
}

/// The largest month or day count an interval holds.
const FIELD_BOUND: i64 = 2_147_483_647;

/// The largest microsecond count an interval holds.
const TIME_BOUND: i64 = i64::MAX;

/// The fields the stored text `stored` converts to, or `None` where the
/// conversion removes it.
pub(crate) fn converted(stored: &str) -> Option<Fields> {
    let [years, months, days, hours, minutes, seconds] = elements(stored)?;
    let month_total = years * whole(12) + months;
    let whole_months = month_total.with_scale(0);
    let day_total = days + (&month_total - &whole_months) * whole(30);
    let whole_days = day_total.with_scale(0);
    let time = (&day_total - &whole_days) * whole(86_400_000_000) + hours * whole(3_600_000_000) + minutes * whole(60_000_000) + seconds * whole(1_000_000);
    let fields = Fields {
        months: whole_months.to_i64()?,
        days: whole_days.to_i64()?,
        microseconds: time.with_scale_round(0, RoundingMode::HalfUp).to_i64()?,
    };
    let past_a_bound = fields.months > FIELD_BOUND || fields.days > FIELD_BOUND;
    let at_every_bound = fields.months == FIELD_BOUND && fields.days == FIELD_BOUND && fields.microseconds == TIME_BOUND;
    (!past_a_bound && !at_every_bound).then_some(fields)
}

/// `value` as a decimal.
fn whole(value: u64) -> BigDecimal {
    BigDecimal::from(value)
}

/// The years, months, days, hours, minutes and seconds of `stored`, each zero
/// where the text has none, or `None` for a text of another shape.
fn elements(stored: &str) -> Option<[BigDecimal; 6]> {
    let rest = stored.strip_prefix('P')?;
    let (date, time) = rest.split_once('T').map_or((rest, None), |(date, time)| (date, Some(time)));
    let [years, months, days] = part(date, ['Y', 'M', 'D'])?;
    let [hours, minutes, seconds] = time.map_or_else(|| Some([whole(0), whole(0), whole(0)]), |time| part(time, ['H', 'M', 'S']))?;
    Some([years, months, days, hours, minutes, seconds])
}

/// The three numbers of `text` under `designators`, which they follow in
/// order, each at most once, or `None` where `text` is not such a sequence.
fn part(text: &str, designators: [char; 3]) -> Option<[BigDecimal; 3]> {
    let mut numbers = [whole(0), whole(0), whole(0)];
    let mut next = 0;
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(|character: char| !character.is_ascii_digit() && character != '.')?;
        let (number, after) = rest.split_at(end);
        let designator = after.chars().next()?;
        let slot = next + designators[next..].iter().position(|candidate| *candidate == designator)?;
        numbers[slot] = decimal(number)?;
        next = slot + 1;
        rest = &after[designator.len_utf8()..];
    }
    Some(numbers)
}

/// The decimal `text` spells as a run of digits with an optional full stop
/// and digits, or `None` for any other text.
fn decimal(text: &str) -> Option<BigDecimal> {
    let digits = |run: &str| !run.is_empty() && run.bytes().all(|byte| byte.is_ascii_digit());
    let spelled = text
        .split_once('.')
        .map_or_else(|| digits(text), |(integer, fraction)| digits(integer) && digits(fraction));
    spelled.then(|| text.parse().ok()).flatten()
}
