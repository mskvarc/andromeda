//! A strictly positive period in milliseconds, held as the exact number it is
//! written as.

use andromeda_ngsi_ld_number::JsonNumber;
use derive_more::Display;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

/// The power of ten that turns milliseconds into nanoseconds.
const NANOSECONDS_PER_MILLISECOND_EXPONENT: u8 = 6;

/// The nanoseconds of a second.
const NANOSECONDS_PER_SECOND: u128 = 1_000_000_000;

/// A period in milliseconds the spec restricts to "Greater than 0".
///
/// Two data types carry a pair of these under the same restriction: the
/// `RegistrationManagementInfo` of Table 5.2.34-1 and the `Endpoint` of
/// Table 5.2.15-1, each with a `cooldown` and a `timeout`. Both tables give the
/// member the data type Number, and mark a whole number as Positive Integer
/// or Unsigned integer where they require one, so a fraction and an exponent
/// are valid. The period is the exact number written, in the range of every
/// JSON number the broker holds, and is written back in that number's
/// canonical spelling: `1e3` and `1000.0` are both written `1000`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Display, Serialize, Deserialize)]
#[display("{_0}")]
#[serde(try_from = "JsonNumber")]
pub struct PositiveMilliseconds(JsonNumber);

/// Why a number cannot be a [`PositiveMilliseconds`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PositiveMillisecondsError {
    /// The value was zero or negative.
    #[error("millisecond value must be greater than 0, got {0}")]
    NotPositive(JsonNumber),
}

impl PositiveMilliseconds {
    /// The number of milliseconds, exactly.
    #[must_use]
    pub const fn number(&self) -> &JsonNumber {
        &self.0
    }

    /// The period as a standard-library duration, rounded up to the next
    /// whole nanosecond, so a wait is never shorter than the period. A period
    /// past the longest duration is the longest duration.
    #[must_use]
    pub fn as_duration(&self) -> Duration {
        self.0
            .scaled_ceiling(NANOSECONDS_PER_MILLISECOND_EXPONENT)
            .and_then(duration_of_nanoseconds)
            .unwrap_or(Duration::MAX)
    }
}

/// The duration of `nanoseconds`; `None` past the longest duration.
fn duration_of_nanoseconds(nanoseconds: u128) -> Option<Duration> {
    let seconds = u64::try_from(nanoseconds / NANOSECONDS_PER_SECOND).ok()?;
    let subsecond = u32::try_from(nanoseconds % NANOSECONDS_PER_SECOND).ok()?;
    Some(Duration::new(seconds, subsecond))
}

impl TryFrom<JsonNumber> for PositiveMilliseconds {
    type Error = PositiveMillisecondsError;

    fn try_from(number: JsonNumber) -> Result<PositiveMilliseconds, PositiveMillisecondsError> {
        if number > JsonNumber::from(0_u8) {
            Ok(PositiveMilliseconds(number))
        } else {
            Err(PositiveMillisecondsError::NotPositive(number))
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::positive_milliseconds::{PositiveMilliseconds, PositiveMillisecondsError};
    use andromeda_ngsi_ld_number::JsonNumber;
    use sonic_rs::error::Category;
    use std::{str::FromStr, time::Duration};

    fn read(text: &str) -> PositiveMilliseconds {
        sonic_rs::from_str(text).expect("a positive millisecond count")
    }

    /// Table 5.2.15-1 and Table 5.2.34-1 give `cooldown` and `timeout` the data
    /// type Number, so a fraction and an exponent read as the number they
    /// spell and are written in its canonical spelling.
    #[test]
    fn a_fraction_or_an_exponent_reads_as_its_number_and_is_written_canonically() {
        let cases = [
            ("1.5", "1.5"),
            ("1000.0", "1000"),
            ("1e3", "1000"),
            ("0.001", "0.001"),
            ("250.25", "250.25"),
            ("3000", "3000"),
            ("9223372036854775808", "9223372036854775808"),
        ];
        for (written, canonical) in cases {
            let period = read(written);
            pretty_assertions::assert_eq!(sonic_rs::to_string(&period).expect("a JSON number"), canonical, "{written}");
            pretty_assertions::assert_eq!(period.number(), &JsonNumber::from_str(written).expect("a number"), "{written}");
        }
    }

    #[test]
    fn zero_and_negative_numbers_are_refused_as_not_positive() {
        for text in ["0", "0.0", "-0", "-1", "-0.5", "-1e-7"] {
            let number = JsonNumber::from_str(text).expect("a number");
            pretty_assertions::assert_eq!(
                PositiveMilliseconds::try_from(number.clone()),
                Err(PositiveMillisecondsError::NotPositive(number)),
                "{text}"
            );
            let refused = sonic_rs::from_str::<PositiveMilliseconds>(text).expect_err("not positive");
            pretty_assertions::assert_eq!(refused.classify(), Category::TypeUnmatched, "{text}");
        }
    }

    #[test]
    fn a_string_or_another_value_is_no_period() {
        for text in [r#""10""#, r#""1.5""#, "true", "null", "[1]"] {
            let refused = sonic_rs::from_str::<PositiveMilliseconds>(text).expect_err("no number");
            pretty_assertions::assert_eq!(refused.classify(), Category::TypeUnmatched, "{text}");
        }
    }

    /// A wait rounds a fraction of a nanosecond up, so it is never shorter
    /// than the period.
    #[test]
    fn a_period_is_waited_for_rounded_up_to_the_next_nanosecond() {
        let cases = [
            ("1.5", Duration::from_micros(1_500)),
            ("1e3", Duration::from_secs(1)),
            ("0.001", Duration::from_micros(1)),
            ("0.0000001", Duration::from_nanos(1)),
            ("0.0000015", Duration::from_nanos(2)),
            ("4294967296000", Duration::from_secs(4_294_967_296)),
            ("9223372036854775807", Duration::new(9_223_372_036_854_775, 807_000_000)),
        ];
        for (text, wait) in cases {
            pretty_assertions::assert_eq!(read(text).as_duration(), wait, "{text}");
        }
    }

    /// `18446744073709551616000` milliseconds are `u64::MAX + 1` seconds, a
    /// nanosecond past the longest duration.
    #[test]
    fn a_period_past_the_longest_duration_waits_the_longest_duration() {
        pretty_assertions::assert_eq!(read("18446744073709551616000").as_duration(), Duration::MAX);
        pretty_assertions::assert_eq!(read("1e30").as_duration(), Duration::MAX);
    }
}
