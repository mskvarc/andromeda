//! The exact carry of an ISO 8601 duration's components into whole months,
//! whole days and whole microseconds.
//!
//! Each part keeps the whole of its total and carries its fraction to the next
//! part: a year is 12 months, a week 7 days, a fraction of a month 30 days
//! (ISO 8601-1:2019 clause 3.1.2.18 note 2) and a fraction of a day 24 hours.
//! ISO 8601-1:2019 clause 5.5.2.3 b) lets only the lowest component written
//! carry a fraction, so each part's fraction comes from one component.

use crate::duration::{
    Iso8601Duration,
    MAX_DAYS,
    MAX_MICROSECONDS,
    MAX_MONTHS,
    MICROSECONDS_PER_DAY,
    MICROSECONDS_PER_HOUR,
    MICROSECONDS_PER_MINUTE,
    MICROSECONDS_PER_SECOND,
    error::Iso8601DurationError,
};
use tempora::{Decimal, DecimalOutOfRange, Unit, iso};

/// The days a month's fraction carries down at.
const DAYS_PER_MONTH: u64 = 30;

/// The microseconds of a month of 30 days.
const MICROSECONDS_PER_MONTH: u64 = DAYS_PER_MONTH * MICROSECONDS_PER_DAY;

/// The clock units and the microseconds each lasts.
const CLOCK_UNITS: [(Unit, u64); 3] = [
    (Unit::Hours, MICROSECONDS_PER_HOUR),
    (Unit::Minutes, MICROSECONDS_PER_MINUTE),
    (Unit::Seconds, MICROSECONDS_PER_SECOND),
];

/// `duration` held as whole months, whole days and whole microseconds.
///
/// The parts are checked in order: months, then days, then microseconds.
pub(super) fn carried(duration: iso::Duration) -> Result<Iso8601Duration, Iso8601DurationError> {
    let duration = duration
        .with_years_as_months()
        .map_err(|DecimalOutOfRange| Iso8601DurationError::MonthsOutOfRange)?
        .with_weeks_as_days()
        .map_err(|DecimalOutOfRange| Iso8601DurationError::DaysOutOfRange)?;

    let months = duration.get(Unit::Months);
    let whole_months = u32::try_from(months.integer_part())
        .ok()
        .filter(|count| *count <= MAX_MONTHS)
        .ok_or(Iso8601DurationError::MonthsOutOfRange)?;
    let month_fraction = fraction_count(months.fractional_part(), MICROSECONDS_PER_MONTH)?;

    let days = duration.get(Unit::Days);
    let whole_days = days
        .integer_part()
        .checked_add(month_fraction / u128::from(MICROSECONDS_PER_DAY))
        .and_then(|count| u32::try_from(count).ok())
        .filter(|count| *count <= MAX_DAYS)
        .ok_or(Iso8601DurationError::DaysOutOfRange)?;
    let carried_time = (month_fraction % u128::from(MICROSECONDS_PER_DAY)) + fraction_count(days.fractional_part(), MICROSECONDS_PER_DAY)?;

    let microseconds = CLOCK_UNITS
        .into_iter()
        .try_fold(Some(carried_time), |sum, (unit, per_unit)| {
            let count = clock_count(duration.get(unit), per_unit)?;
            Ok::<_, Iso8601DurationError>(sum.zip(count).and_then(|(sum, count)| sum.checked_add(count)))
        })?
        .and_then(|count| u64::try_from(count).ok())
        .filter(|count| *count <= MAX_MICROSECONDS)
        .ok_or(Iso8601DurationError::TimeOutOfRange)?;

    Iso8601Duration::new(whole_months, whole_days, microseconds)
}

/// The microseconds `component` of a clock unit lasting `per_unit`
/// microseconds makes, `None` past `u128`.
fn clock_count(component: Decimal, per_unit: u64) -> Result<Option<u128>, Iso8601DurationError> {
    let fraction = fraction_count(component.fractional_part(), per_unit)?;
    Ok(component
        .integer_part()
        .checked_mul(u128::from(per_unit))
        .and_then(|whole| whole.checked_add(fraction)))
}

/// The whole microseconds the fraction `fraction` of a unit lasting
/// `per_unit` microseconds makes.
///
/// `fraction` is `mantissa / 10^scale`, so the count is whole only when
/// `mantissa * per_unit` is a multiple of `10^scale`. No unit lasts more than a
/// month, 2^14 * 3^4 * 5^9 microseconds, and the last digit of a fraction's
/// mantissa is not zero, so no fraction of more than 14 digits makes whole
/// microseconds: a product past `u128` has a mantissa of at least 27 digits,
/// and is finer than a microsecond.
fn fraction_count(fraction: Decimal, per_unit: u64) -> Result<u128, Iso8601DurationError> {
    let product = fraction.mantissa().checked_mul(u128::from(per_unit));
    let unit = 10_u128.checked_pow(u32::from(fraction.scale()));
    match (product, unit) {
        (Some(product), Some(unit)) if product.is_multiple_of(unit) => Ok(product / unit),
        (Some(_) | None, Some(_) | None) => Err(Iso8601DurationError::FinerThanMicrosecond),
    }
}
