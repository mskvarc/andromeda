//! Exact JSON numbers in the NGSI-LD value family (ETSI GS CIM 009 clause 4.6.3).
//!
//! Andromeda preserves the mathematical value of every accepted JSON number.
//! PostgreSQL `NUMERIC` supplies the persistence domain, so accepted non-zero
//! values are limited to 131,072 integral digits and 16,383 fractional digits.
//! The text a client hands the broker is held to what the store can hold as
//! well: [`held_text`] owns that rule, and the request text admission applies
//! it with the number range in one pass.

use crate::{number_token::NumberToken, spelled_number::SpelledNumber};
use bigdecimal::{BigDecimal, ParseBigDecimalError, RoundingMode, ToPrimitive, Zero, num_bigint::BigInt};
use serde::{Serialize, Serializer};
use std::{
    num::{NonZeroU8, NonZeroU64},
    str::FromStr,
};
use thiserror::Error;

pub mod canonical_spelling;
pub mod declared_number;
pub mod float_spelling;
pub mod held_text;
pub mod json_value;
mod number_reading;
mod number_token;
pub mod spelled_number;
mod written_spelling;

/// Maximum decimal digits PostgreSQL `NUMERIC` supports before the decimal point.
pub const MAX_INTEGRAL_DIGITS: i64 = 131_072;

/// Maximum decimal digits PostgreSQL `NUMERIC` supports after the decimal point.
pub const MAX_FRACTIONAL_DIGITS: i64 = 16_383;

/// Errors raised while constructing an exact JSON number.
#[derive(Debug, Error)]
pub enum JsonNumberError {
    /// The input is not JSON number syntax (IETF RFC 8259 section 6).
    #[error("the text is no JSON number")]
    InvalidSyntax,
    /// A syntactically valid JSON number could not be represented as a decimal.
    #[error("invalid decimal value: {source}")]
    InvalidDecimal {
        /// The decimal parsing error.
        source: ParseBigDecimalError,
    },
    /// A non-zero value needs more digits before the decimal point than
    /// PostgreSQL `NUMERIC` stores.
    #[error(
        "the number needs more than {MAX_INTEGRAL_DIGITS} digits before the decimal point; Andromeda stores numbers of at most {MAX_INTEGRAL_DIGITS} digits before and {MAX_FRACTIONAL_DIGITS} digits after it"
    )]
    TooManyIntegralDigits,
    /// A non-zero value needs more digits after the decimal point than
    /// PostgreSQL `NUMERIC` stores.
    #[error(
        "the number needs more than {MAX_FRACTIONAL_DIGITS} digits after the decimal point; Andromeda stores numbers of at most {MAX_INTEGRAL_DIGITS} digits before and {MAX_FRACTIONAL_DIGITS} digits after it"
    )]
    TooManyFractionalDigits,
    /// A text is no XSD 1.1 lexical form of a numeric datatype.
    #[error("the text is no XSD lexical form of a number")]
    NotXsdLexical,
    /// A floating-point value has no JSON number representation.
    #[error("a JSON number cannot carry the non-finite floating-point value {value}")]
    NotFinite {
        /// The rejected floating-point value.
        value: f64,
    },
}

/// A mathematical decimal value accepted by both JSON and PostgreSQL `NUMERIC`.
///
/// Equality and ordering are value-based: `1`, `1.0`, and `1e0` are the same
/// number. Serialization emits a bare canonical JSON number and does not
/// preserve the spelling used by the client.
#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct JsonNumber(BigDecimal);

impl JsonNumber {
    /// Constructs a checked number from an arbitrary-precision decimal.
    ///
    /// # Errors
    ///
    /// Returns [`JsonNumberError::TooManyIntegralDigits`] or
    /// [`JsonNumberError::TooManyFractionalDigits`] when the normalized value
    /// cannot be stored in PostgreSQL `NUMERIC`.
    pub fn from_decimal(value: &BigDecimal) -> Result<JsonNumber, JsonNumberError> {
        let value = value.normalized();
        validate_decimal_range(&value)?;
        Ok(JsonNumber(value))
    }

    /// Borrows the exact decimal for database bindings and arithmetic.
    #[must_use]
    pub const fn decimal(&self) -> &BigDecimal {
        &self.0
    }

    /// Gives up the exact decimal, for a database binding that owns it.
    #[must_use]
    pub fn into_decimal(self) -> BigDecimal {
        self.0
    }

    /// The number rounded half to even to at most `decimals` fractional
    /// digits.
    ///
    /// # Errors
    ///
    /// Returns [`JsonNumberError`] as [`JsonNumber::from_decimal`] does when
    /// the rounded value leaves the range `NUMERIC` stores.
    pub fn rounded_to_decimals(&self, decimals: u8) -> Result<JsonNumber, JsonNumberError> {
        JsonNumber::from_decimal(&self.0.with_scale_round(i64::from(decimals), RoundingMode::HalfEven))
    }

    /// The number rounded half to even to at most `digits` significant
    /// digits.
    ///
    /// # Errors
    ///
    /// Returns [`JsonNumberError`] as [`JsonNumber::from_decimal`] does when
    /// the rounded value leaves the range `NUMERIC` stores.
    pub fn rounded_to_significant_digits(&self, digits: NonZeroU8) -> Result<JsonNumber, JsonNumberError> {
        JsonNumber::from_decimal(&self.0.with_precision_round(NonZeroU64::from(digits), RoundingMode::HalfEven))
    }

    /// The binary64 value nearest this number; `None` when its magnitude
    /// rounds past the largest finite double.
    #[must_use]
    pub fn nearest_f64(&self) -> Option<f64> {
        self.to_string().parse::<f64>().ok().filter(|value| value.is_finite())
    }

    /// The least whole number at or above this number times ten to the power
    /// `power_of_ten`; `None` when that whole number is negative or above
    /// `u128::MAX`.
    ///
    /// A number with more integral digits than `u128::MAX` once scaled is
    /// refused from its digit count, before any digit is moved.
    #[must_use]
    pub fn scaled_ceiling(&self, power_of_ten: u8) -> Option<u128> {
        let power_of_ten = i64::from(power_of_ten);
        let digits = i64::try_from(self.0.digits()).unwrap_or(i64::MAX);
        let integral_digits = digits.saturating_sub(self.0.fractional_digit_count()).saturating_add(power_of_ten);
        if integral_digits > U128_DIGITS {
            return None;
        }
        let (mantissa, scale) = self.0.as_bigint_and_scale();
        BigDecimal::new(mantissa.into_owned(), scale.saturating_sub(power_of_ten))
            .with_scale_round(0, RoundingMode::Ceiling)
            .to_u128()
    }
}

/// The decimal digits of `u128::MAX`.
const U128_DIGITS: i64 = 39;

// Hand-written: the written spelling is handed over verbatim as a JSON
// number, which no derive expresses.
impl Serialize for JsonNumber {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.with_written_spelling(|spelling| SpelledNumber(spelling).serialize(serializer))
    }
}

impl FromStr for JsonNumber {
    type Err = JsonNumberError;

    fn from_str(value: &str) -> Result<JsonNumber, JsonNumberError> {
        let token = NumberToken::parse(value).ok_or(JsonNumberError::InvalidSyntax)?;
        match token.small_decimal() {
            Some(small) => Ok(JsonNumber(BigDecimal::new(BigInt::from(small.mantissa), small.scale))),
            None => exact_decimal_from_json(value),
        }
    }
}

impl TryFrom<BigDecimal> for JsonNumber {
    type Error = JsonNumberError;

    fn try_from(value: BigDecimal) -> Result<JsonNumber, JsonNumberError> {
        JsonNumber::from_decimal(&value)
    }
}

impl TryFrom<f64> for JsonNumber {
    type Error = JsonNumberError;

    fn try_from(value: f64) -> Result<JsonNumber, JsonNumberError> {
        if !value.is_finite() {
            return Err(JsonNumberError::NotFinite { value });
        }
        checked_decimal_from_json(zmij::Buffer::new().format_finite(value))
    }
}

/// Expands to an infallible `From<integer> for JsonNumber` for each listed primitive integer type.
macro_rules! impl_integer_conversion {
    ($($integer:ty),+ $(,)?) => {
        $(
            impl From<$integer> for JsonNumber {
                fn from(value: $integer) -> JsonNumber {
                    JsonNumber(BigDecimal::from(value))
                }
            }
        )+
    };
}

// Every primitive integer is many orders of magnitude inside PostgreSQL's
// range, so these conversions are infallible without bypassing validation.
impl_integer_conversion!(i8, i16, i32, i64, i128, u8, u16, u32, u64, u128);

/// Parse a grammar-checked JSON number, built straight from its digits when
/// they fit a machine integer and through the exact decimal otherwise.
fn checked_decimal_from_json(value: &str) -> Result<JsonNumber, JsonNumberError> {
    small_number(value).map_or_else(|| exact_decimal_from_json(value), Ok)
}

/// The number a token without an exponent and of at most nineteen digits
/// spells, built from its digits with no text, no digit buffer and no
/// normalizing round trip. The big integer holds its one digit word inline, so
/// nothing is allocated. The decimal is the one [`exact_decimal_from_json`]
/// builds for the same token, scale included.
fn small_number(value: &str) -> Option<JsonNumber> {
    let small = NumberToken::parse(value)?.small_decimal()?;
    Some(JsonNumber(BigDecimal::new(BigInt::from(small.mantissa), small.scale)))
}

/// Parse a grammar-checked JSON number after validating its range from the
/// compact spelling. A zero bypasses exponent parsing because all spellings of
/// zero normalize to the same supported value, including extreme exponents.
fn exact_decimal_from_json(value: &str) -> Result<JsonNumber, JsonNumberError> {
    let Some(shape) = DecimalShape::parse(value) else {
        return Ok(JsonNumber(BigDecimal::zero()));
    };
    shape.check()?;
    let decimal = BigDecimal::from_str(value).map_err(|source| JsonNumberError::InvalidDecimal { source })?;
    Ok(JsonNumber(decimal.normalized()))
}

/// Validate a decimal supplied by a non-JSON source without rendering an
/// expanded plain-decimal representation.
fn validate_decimal_range(value: &BigDecimal) -> Result<(), JsonNumberError> {
    if value.is_zero() {
        return Ok(());
    }
    let digits = i64::try_from(value.digits()).unwrap_or(i64::MAX);
    let scale = value.fractional_digit_count();
    DecimalShape {
        integral_digits: digits.saturating_sub(scale).max(0),
        fractional_digits: scale.max(0),
    }
    .check()
}

/// Significant digit extents of a non-zero number after applying a compact
/// JSON exponent. An extent too large for `i64` saturates, which every limit
/// refuses.
struct DecimalShape {
    /// Digits left of the decimal point once the exponent is applied.
    integral_digits: i64,
    /// Digits right of the decimal point once the exponent is applied, zero for an integer.
    fractional_digits: i64,
}

impl DecimalShape {
    /// Refuse the shape by the first limit it breaks.
    const fn check(&self) -> Result<(), JsonNumberError> {
        if self.integral_digits > MAX_INTEGRAL_DIGITS {
            Err(JsonNumberError::TooManyIntegralDigits)
        } else if self.fractional_digits > MAX_FRACTIONAL_DIGITS {
            Err(JsonNumberError::TooManyFractionalDigits)
        } else {
            Ok(())
        }
    }

    /// Inspect a grammar-checked JSON number without materializing the
    /// exponent as zero padding. `None` is a zero.
    fn parse(value: &str) -> Option<DecimalShape> {
        let unsigned = value.strip_prefix('-').unwrap_or(value);
        let (mantissa, exponent_text) = unsigned
            .split_once(['e', 'E'])
            .map_or((unsigned, None), |(mantissa, exponent)| (mantissa, Some(exponent)));
        let integral_width = mantissa.find('.').unwrap_or(mantissa.len());
        let digits = mantissa.bytes().filter(u8::is_ascii_digit).collect::<Vec<_>>();
        let first_nonzero = digits.iter().position(|digit| *digit != b'0')?;
        let exponent = exponent_text.map_or(0, saturating_exponent);
        let last_nonzero = digits.iter().rposition(|digit| *digit != b'0').unwrap_or(first_nonzero);
        let point = i64::try_from(integral_width).unwrap_or(i64::MAX).saturating_add(exponent);
        let first_nonzero = i64::try_from(first_nonzero).unwrap_or(i64::MAX);
        let after_last_nonzero = i64::try_from(last_nonzero).unwrap_or(i64::MAX).saturating_add(1);
        Some(DecimalShape {
            integral_digits: point.saturating_sub(first_nonzero).max(0),
            fractional_digits: after_last_nonzero.saturating_sub(point).max(0),
        })
    }
}

/// Parse a grammar-checked JSON exponent. Its digits fail to parse only when
/// they overflow `i64`, so the overflow saturates toward its sign.
fn saturating_exponent(value: &str) -> i64 {
    value.parse::<i64>().unwrap_or(if value.starts_with('-') { i64::MIN } else { i64::MAX })
}

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [],
    allow_workspace_dev_dependencies: [],
    allow_production_dependencies: [],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();

#[cfg(test)]
mod tests {
    use crate::{JsonNumber, JsonNumberError, MAX_FRACTIONAL_DIGITS, MAX_INTEGRAL_DIGITS, exact_decimal_from_json, small_number};
    use std::{num::NonZeroU8, str::FromStr};

    /// The digits path must build the very representation the exact decimal
    /// builds, scale included, so every number renders and binds as before.
    #[test]
    fn a_small_token_builds_the_decimal_the_exact_path_builds() {
        let tokens = [
            "0",
            "-0",
            "0.0",
            "-0.0",
            "5",
            "-5",
            "10",
            "100",
            "-120",
            "1.50",
            "21.5",
            "-21.25",
            "0.05",
            "0.005",
            "0.100",
            "13.1000000",
            "9999999999999999999",
            "-9999999999999999999",
            "1000000000000000000",
            "0.000000000000000001",
            "123456789.0123456789",
        ];
        for token in tokens {
            let small = small_number(token).expect("a small token");
            let exact = exact_decimal_from_json(token).expect("an exact number");
            pretty_assertions::assert_eq!(small.decimal().as_bigint_and_exponent(), exact.decimal().as_bigint_and_exponent(), "{token}");
            pretty_assertions::assert_eq!(small.to_string(), exact.to_string(), "{token}");
            pretty_assertions::assert_eq!(JsonNumber::from_str(token).expect("a number"), exact, "{token}");
        }
    }

    #[test]
    fn a_token_with_an_exponent_or_twenty_digits_takes_the_exact_path() {
        for token in ["1e2", "1E-7", "0e5", "12345678901234567890", "-0.1234567890123456789", "01", "1.", "+1"] {
            assert!(small_number(token).is_none(), "{token}");
        }
        pretty_assertions::assert_eq!(
            JsonNumber::from_str("12345678901234567890.5").expect("a long number").to_string(),
            "12345678901234567890.5"
        );
    }

    #[test]
    fn raw_numbers_preserve_their_exact_mathematical_values() {
        let cases = [
            ("0.100000000000000005", "0.100000000000000005"),
            ("18446744073709551616", "18446744073709551616"),
            ("-2.5e-400", "-2.5E-400"),
            ("1.234567890123456789e20", "123456789012345678900"),
        ];
        for (input, expected) in cases {
            let number = JsonNumber::from_str(input).expect("a supported exact JSON number");
            pretty_assertions::assert_eq!(number.decimal().to_string(), expected);
            let encoded = sonic_rs::to_string(&number).expect("a bare JSON number");
            pretty_assertions::assert_eq!(JsonNumber::from_str(&encoded).expect("the serialized number"), number);
        }
    }

    /// Half to even rounds a tie to the even digit and never pads, so a number
    /// with fewer digits than asked is itself.
    #[test]
    fn rounding_is_half_to_even_and_never_pads() {
        let number = |text: &str| JsonNumber::from_str(text).expect("a number");
        assert_eq!(number("129.41675").rounded_to_decimals(4).expect("in range"), number("129.4168"));
        assert_eq!(number("0.125").rounded_to_decimals(2).expect("in range"), number("0.12"));
        assert_eq!(number("0.135").rounded_to_decimals(2).expect("in range"), number("0.14"));
        assert_eq!(number("52.6").rounded_to_decimals(15).expect("in range"), number("52.6"));
        let sixteen = NonZeroU8::MIN.saturating_add(15);
        assert_eq!(
            number("1.2345678901234567e-9").rounded_to_significant_digits(sixteen).expect("in range"),
            number("1.234567890123457e-9")
        );
        assert_eq!(number("2e20").rounded_to_significant_digits(sixteen).expect("in range"), number("2e20"));
    }

    #[test]
    fn equivalent_spellings_have_value_based_equality_and_canonical_output() {
        let numbers = ["1", "1.0", "1e0"].map(|value| JsonNumber::from_str(value).expect("an equivalent one"));
        assert!(numbers.windows(2).all(|pair| pair[0] == pair[1]));
        pretty_assertions::assert_eq!(sonic_rs::to_string(&numbers[0]).expect("one"), "1");

        let zeroes = ["-0", "0.000"].map(|value| JsonNumber::from_str(value).expect("an equivalent zero"));
        pretty_assertions::assert_eq!(zeroes[0], zeroes[1]);
        pretty_assertions::assert_eq!(sonic_rs::to_string(&zeroes[0]).expect("zero"), "0");
    }

    #[test]
    fn postgresql_numeric_boundaries_are_checked_without_expanding_exponents() {
        let largest_integral = "9".repeat(usize::try_from(MAX_INTEGRAL_DIGITS).expect("positive limit"));
        assert!(JsonNumber::from_str(&largest_integral).is_ok());
        let oversized_integral = format!("{largest_integral}9");
        assert!(matches!(JsonNumber::from_str(&oversized_integral), Err(JsonNumberError::TooManyIntegralDigits)));
        assert!(matches!(JsonNumber::from_str("1e200000"), Err(JsonNumberError::TooManyIntegralDigits)));
        assert!(JsonNumber::from_str("1e-16383").is_ok());
        assert!(matches!(JsonNumber::from_str("1e-16384"), Err(JsonNumberError::TooManyFractionalDigits)));
        assert!(JsonNumber::from_str("0e-999999999999999999999999999999999999").is_ok());
        assert!(matches!(
            JsonNumber::from_str("1e999999999999999999999999999999999999"),
            Err(JsonNumberError::TooManyIntegralDigits)
        ));
        assert!(matches!(
            JsonNumber::from_str("1e-999999999999999999999999999999999999"),
            Err(JsonNumberError::TooManyFractionalDigits)
        ));
        pretty_assertions::assert_eq!(MAX_FRACTIONAL_DIGITS, 16_383);
    }

    #[test]
    fn invalid_json_number_syntax_and_non_finite_floats_are_typed_errors() {
        for invalid in ["01", "1e", "NaN", "inf", "+1"] {
            assert!(
                matches!(JsonNumber::from_str(invalid), Err(JsonNumberError::InvalidSyntax)),
                "accepted {invalid}"
            );
        }
        assert!(matches!(JsonNumber::try_from(f64::NAN), Err(JsonNumberError::NotFinite { .. })));
        assert!(matches!(JsonNumber::try_from(f64::INFINITY), Err(JsonNumberError::NotFinite { .. })));
    }

    /// A fraction left once the number is scaled rounds up, whatever its
    /// length, and a scaled number past `u128` or a ceiling below zero has no
    /// result.
    #[test]
    fn the_scaled_ceiling_rounds_a_fraction_up_and_stays_inside_u128() {
        let ceiling = |text: &str, power: u8| JsonNumber::from_str(text).expect("a number").scaled_ceiling(power);
        pretty_assertions::assert_eq!(ceiling("1.5", 6), Some(1_500_000));
        pretty_assertions::assert_eq!(ceiling("1e3", 6), Some(1_000_000_000));
        pretty_assertions::assert_eq!(ceiling("0.001", 6), Some(1_000));
        pretty_assertions::assert_eq!(ceiling("1000.0000001", 6), Some(1_000_000_001));
        pretty_assertions::assert_eq!(ceiling("1e-16383", 6), Some(1));
        pretty_assertions::assert_eq!(ceiling("0", 6), Some(0));
        pretty_assertions::assert_eq!(ceiling("-0.5", 0), Some(0));
        pretty_assertions::assert_eq!(ceiling("-1.5", 0), None);
        pretty_assertions::assert_eq!(ceiling("340282366920938463463374607431768211455", 0), Some(u128::MAX));
        pretty_assertions::assert_eq!(ceiling("340282366920938463463374607431768211454.5", 0), Some(u128::MAX));
        pretty_assertions::assert_eq!(ceiling("340282366920938463463374607431768211455.5", 0), None);
        pretty_assertions::assert_eq!(ceiling("1e33", 6), None);
        pretty_assertions::assert_eq!(ceiling("1e131071", 6), None);
    }

    #[test]
    fn the_nearest_double_rounds_and_refuses_a_magnitude_past_binary64() {
        let nearest = |text: &str| JsonNumber::from_str(text).expect("a number").nearest_f64();
        pretty_assertions::assert_eq!(nearest("13.4"), Some(13.4));
        pretty_assertions::assert_eq!(nearest("-180"), Some(-180.0));
        pretty_assertions::assert_eq!(nearest("0.100000000000000005"), Some(0.1));
        pretty_assertions::assert_eq!(nearest("1e-400"), Some(0.0));
        pretty_assertions::assert_eq!(nearest("1e400"), None);
        pretty_assertions::assert_eq!(nearest("-1e400"), None);
    }

    #[test]
    fn a_number_is_read_from_its_text_and_written_as_a_bare_number() {
        let input = "0.100000000000000005";
        let number = sonic_rs::from_str::<JsonNumber>(input).expect("an exact number");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&number).expect("a JSON number"), input);
        let past_a_double = sonic_rs::from_str::<Vec<JsonNumber>>("[1e400,-0,123456789012345678901234567890]").expect("exact numbers");
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&past_a_double).expect("JSON numbers"),
            "[1e+400,0,123456789012345678901234567890]"
        );
    }

    /// Every spelling reads through the JSON reader into its exact value,
    /// is written in its canonical spelling, and reads back as the same
    /// number, alone and inside an array.
    #[test]
    fn every_spelling_round_trips_through_the_json_reader_and_writer() {
        let spellings = ["0", "-0", "1.50", "1E-7", "1E3", "-2.5E-400", "15E+299", "18446744073709551616"];
        let written = ["0", "0", "1.5", "1e-7", "1000", "-2.5e-400", "15e+299", "18446744073709551616"];
        for (spelling, expected) in spellings.into_iter().zip(written) {
            let read = sonic_rs::from_str::<JsonNumber>(spelling).expect("an exact number");
            pretty_assertions::assert_eq!(read, JsonNumber::from_str(spelling).expect("the same number"), "{spelling}");
            let text = sonic_rs::to_string(&read).expect("a JSON number");
            pretty_assertions::assert_eq!(text, expected, "{spelling}");
            pretty_assertions::assert_eq!(sonic_rs::from_slice::<JsonNumber>(text.as_bytes()).expect("read back"), read, "{spelling}");
        }
        let array = format!("[{}]", spellings.join(","));
        let read = sonic_rs::from_str::<Vec<JsonNumber>>(&array).expect("exact numbers");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&read).expect("JSON numbers"), format!("[{}]", written.join(",")));
    }

    /// Only a bare JSON number is a number: a string spelling one, which the
    /// JSON grammar keeps apart, is refused.
    #[test]
    fn a_quoted_number_or_another_value_is_no_number() {
        for text in [r#""1.5""#, "true", "null", "[1]", r#"{"a":1}"#] {
            assert!(sonic_rs::from_str::<JsonNumber>(text).is_err(), "{text}");
        }
    }

    /// A number read by a deserializer that holds no JSON text, as serde's
    /// buffer for a flattened struct is, is read from what it delivers.
    #[test]
    fn a_number_held_by_a_buffering_deserializer_is_read_from_what_it_delivers() {
        /// A number among flattened members.
        #[derive(serde::Deserialize)]
        struct Inner {
            /// The number.
            n: JsonNumber,
        }
        /// Members flattened into an outer object.
        #[derive(serde::Deserialize)]
        struct Outer {
            /// The flattened members.
            #[serde(flatten)]
            inner: Inner,
        }
        let read = sonic_rs::from_str::<Outer>(r#"{"n":21.5}"#).expect("a flattened number");
        pretty_assertions::assert_eq!(read.inner.n, JsonNumber::from_str("21.5").expect("a number"));
    }
}

#[cfg(test)]
mod spelled_number_golden_tests;
