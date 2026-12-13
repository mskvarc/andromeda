//! The syntactic shape of one JSON number token (RFC 8259 section 6).
//!
//! Every question answered here is answered from the token's characters
//! alone: no arbitrary-precision decimal is materialized and nothing is
//! allocated, so a document walk can ask them of every number it visits.

use crate::{MAX_FRACTIONAL_DIGITS, MAX_INTEGRAL_DIGITS};

/// Whether a token carries a leading minus sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sign {
    /// The token starts with `-`.
    Negative,
    /// The token starts with a digit.
    NonNegative,
}

/// Whether a token carries an exponent part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exponent {
    /// The token ends after its integer or fraction digits.
    Absent,
    /// The token ends with `e` or `E`, an optional sign and digits.
    Present,
}

/// The most trailing zeros of an integer `BigDecimal` writes in full; past
/// them it writes an exponent. The workspace build configuration fixes the
/// threshold at this value.
const PLAIN_TRAILING_ZEROS: usize = 15;

/// The most zeros between the decimal point and the first significant digit
/// of a value below one that `BigDecimal` writes in full; past them it writes
/// an exponent. The workspace build configuration fixes the threshold at this
/// value.
const PLAIN_LEADING_ZEROS: usize = 5;

/// The most digits a token's integer and fraction parts may hold together for
/// their digit run to fit a `u64`, whatever the digits are.
const SMALL_DIGITS: usize = 19;

/// The normalized value of a token whose digits fit a machine integer: the
/// value is `mantissa` times ten to the power of minus `scale`, the mantissa
/// carries no trailing zero digit, and a zero is the mantissa 0 at scale 0.
/// That is the representation `BigDecimal::normalized` gives the same value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SmallDecimal {
    /// The signed digits, without trailing zeros.
    pub(crate) mantissa: i128,
    /// The count of fractional digits, negative for an integer whose trailing
    /// zeros were taken off the mantissa.
    pub(crate) scale: i64,
}

/// A JSON number token split into the parts RFC 8259 section 6 names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NumberToken<'a> {
    /// The optional minus sign.
    sign: Sign,
    /// The integer part: `0` or a digit run without a leading zero.
    integer: &'a str,
    /// The digits after the decimal point, when there is one.
    fraction: Option<&'a str>,
    /// Whether the token has an exponent part.
    exponent: Exponent,
}

impl<'a> NumberToken<'a> {
    /// Split `text` into its parts.
    ///
    /// Returns `None` when `text` is not RFC 8259 number grammar.
    pub(crate) fn parse(text: &'a str) -> Option<NumberToken<'a>> {
        let (sign, unsigned) = text.strip_prefix('-').map_or((Sign::NonNegative, text), |rest| (Sign::Negative, rest));
        let (integer, rest) = split_digits(unsigned);
        if integer.is_empty() || (integer.len() > 1 && integer.starts_with('0')) {
            return None;
        }
        let (fraction, rest) = match rest.strip_prefix('.') {
            Some(after_point) => {
                let (fraction, rest) = split_digits(after_point);
                if fraction.is_empty() {
                    return None;
                }
                (Some(fraction), rest)
            }
            None => (None, rest),
        };
        let exponent = if rest.is_empty() {
            Exponent::Absent
        } else {
            let exponent = rest.strip_prefix(['e', 'E'])?;
            let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            Exponent::Present
        };
        Some(NumberToken {
            sign,
            integer,
            fraction,
            exponent,
        })
    }

    /// Whether [`JsonNumber`](crate::JsonNumber) renders this token's value
    /// with exactly this spelling.
    ///
    /// `BigDecimal` switches to exponent notation past two zero-run
    /// thresholds, [`PLAIN_TRAILING_ZEROS`] and [`PLAIN_LEADING_ZEROS`]. The
    /// plain spellings are recognised: no exponent, no trailing zero in a
    /// fraction, at most [`PLAIN_TRAILING_ZEROS`] trailing zeros of an
    /// integer, and at most [`PLAIN_LEADING_ZEROS`] zeros between the decimal
    /// point and the first significant digit of a value below one. A token
    /// with an exponent may still be canonical and merely gets re-rendered.
    pub(crate) fn is_canonical(&self) -> bool {
        if self.exponent == Exponent::Present {
            return false;
        }
        match self.fraction {
            None if self.integer == "0" => self.sign == Sign::NonNegative,
            None => self.integer.bytes().rev().take_while(|digit| *digit == b'0').count() <= PLAIN_TRAILING_ZEROS,
            Some(fraction) => {
                !fraction.ends_with('0') && (self.integer != "0" || fraction.bytes().take_while(|digit| *digit == b'0').count() <= PLAIN_LEADING_ZEROS)
            }
        }
    }

    /// Whether this token carries no exponent and its value lies within the
    /// PostgreSQL `NUMERIC` range, decided from its digits alone.
    ///
    /// Without an exponent, the integer digit run bounds the integral digits
    /// and the fraction digit run without its trailing zeros is exactly the
    /// fractional digits the range is stated over. A token with an exponent is
    /// left to the exact check.
    pub(crate) fn is_plainly_within_range(&self) -> bool {
        self.exponent == Exponent::Absent
            && i64::try_from(self.integer.len()).is_ok_and(|digits| digits <= MAX_INTEGRAL_DIGITS)
            && i64::try_from(self.fraction.map_or(0, |fraction| fraction.trim_end_matches('0').len())).is_ok_and(|digits| digits <= MAX_FRACTIONAL_DIGITS)
    }

    /// The normalized value of a token without an exponent whose integer and
    /// fraction parts hold at most nineteen digits together, which nearly
    /// every number a client writes does; `None` for any other token.
    ///
    /// Nineteen digits lie far inside the PostgreSQL `NUMERIC` range, so a
    /// token this answers for needs no range check.
    pub(crate) fn small_decimal(&self) -> Option<SmallDecimal> {
        let fraction = self.fraction.unwrap_or_default();
        if self.exponent == Exponent::Present || self.integer.len().saturating_add(fraction.len()) > SMALL_DIGITS {
            return None;
        }
        let mut digits = self
            .integer
            .bytes()
            .chain(fraction.bytes())
            .fold(0_u64, |value, digit| value * 10 + u64::from(digit - b'0'));
        if digits == 0 {
            return Some(SmallDecimal { mantissa: 0, scale: 0 });
        }
        let mut scale = i64::try_from(fraction.len()).ok()?;
        while digits % 10 == 0 {
            digits /= 10;
            scale -= 1;
        }
        let unsigned = i128::from(digits);
        Some(SmallDecimal {
            mantissa: match self.sign {
                Sign::Negative => -unsigned,
                Sign::NonNegative => unsigned,
            },
            scale,
        })
    }
}

/// Split the leading ASCII digit run off `text`.
fn split_digits(text: &str) -> (&str, &str) {
    text.split_at(text.bytes().take_while(u8::is_ascii_digit).count())
}

#[cfg(test)]
mod tests {
    use crate::{
        JsonNumber,
        MAX_FRACTIONAL_DIGITS,
        MAX_INTEGRAL_DIGITS,
        number_token::{NumberToken, SmallDecimal},
    };
    use std::str::FromStr;

    /// The recogniser claims a token canonical exactly where rendering its
    /// number gives the token back, over integers with a growing run of
    /// trailing zeros and fractions with a growing run of zeros after the
    /// point, the shapes where the renderer moves to an exponent.
    #[test]
    fn a_token_is_recognised_canonical_exactly_where_rendering_gives_it_back() {
        let tokens = (0..=20).flat_map(|zeros| {
            let run = "0".repeat(zeros);
            [
                format!("1{run}"),
                format!("-12{run}"),
                format!("0.{run}1"),
                format!("-0.{run}25"),
                format!("3.{run}5"),
                format!("40{run}.5"),
            ]
        });
        for token in tokens {
            let rendered = JsonNumber::from_str(&token).expect("a number").to_string();
            let recognised = NumberToken::parse(&token).is_some_and(|parsed| parsed.is_canonical());
            pretty_assertions::assert_eq!(recognised, rendered == token, "{token} renders as {rendered}");
        }
    }

    /// The small decimal of `token`, failing the test for a token without one.
    fn small(token: &str) -> SmallDecimal {
        NumberToken::parse(token).and_then(|parsed| parsed.small_decimal()).expect("a small token")
    }

    /// Trailing zeros leave the mantissa for the scale, past the decimal point
    /// too, and every spelling of zero is the mantissa 0 at scale 0.
    #[test]
    fn a_small_decimal_carries_no_trailing_zero() {
        pretty_assertions::assert_eq!(small("100"), SmallDecimal { mantissa: 1, scale: -2 });
        pretty_assertions::assert_eq!(small("-1.50"), SmallDecimal { mantissa: -15, scale: 1 });
        pretty_assertions::assert_eq!(small("0.05"), SmallDecimal { mantissa: 5, scale: 2 });
        pretty_assertions::assert_eq!(small("7"), SmallDecimal { mantissa: 7, scale: 0 });
        for zero in ["0", "-0", "0.000", "-0.0"] {
            pretty_assertions::assert_eq!(small(zero), SmallDecimal { mantissa: 0, scale: 0 }, "{zero}");
        }
    }

    #[test]
    fn nineteen_digits_are_small_and_twenty_are_not() {
        pretty_assertions::assert_eq!(
            small("-9999999999999999999"),
            SmallDecimal {
                mantissa: -9_999_999_999_999_999_999,
                scale: 0
            }
        );
        pretty_assertions::assert_eq!(small("0.000000000000000001"), SmallDecimal { mantissa: 1, scale: 18 });
        for token in ["99999999999999999999", "0.0000000000000000001", "1e2"] {
            assert!(NumberToken::parse(token).and_then(|parsed| parsed.small_decimal()).is_none(), "{token}");
        }
    }

    /// Tokens covering signs, zeros, 64-bit boundaries, fractions and both
    /// exponent spellings.
    const VALID_TOKENS: [&str; 34] = [
        "0",
        "-0",
        "5",
        "-5",
        "10",
        "100",
        "-120",
        "18446744073709551615",
        "18446744073709551616",
        "9223372036854775807",
        "-9223372036854775808",
        "-9223372036854775809",
        "340282366920938463463374607431768211456",
        "0.1",
        "-0.5",
        "0.05",
        "0.005",
        "0.00001",
        "0.0",
        "1.50",
        "21.5",
        "-21.25",
        "0.100000000000000005",
        "1e2",
        "1E2",
        "1e+2",
        "1e-7",
        "1E-7",
        "-2.5E-400",
        "-2.5e-400",
        "0e-999999",
        "-0.0",
        "-0e5",
        "123456789012345678900",
    ];

    #[test]
    fn rfc_8259_number_grammar_is_accepted_and_everything_else_rejected() {
        assert!(VALID_TOKENS.iter().all(|token| NumberToken::parse(token).is_some()));
        for invalid in [
            "", "-", "+1", "01", "-01", "1.", ".5", "1e", "1e+", "1.e5", "1x", "NaN", "inf", "0x10", "1 ", " 1", "1e5.0", "--1",
        ] {
            assert!(NumberToken::parse(invalid).is_none(), "accepted {invalid:?}");
        }
    }

    #[test]
    fn a_token_recognised_as_canonical_is_exactly_how_json_number_renders_its_value() {
        for token in VALID_TOKENS
            .iter()
            .filter(|token| NumberToken::parse(token).is_some_and(|parsed| parsed.is_canonical()))
        {
            let rendered = JsonNumber::from_str(token).expect("a supported number").to_string();
            pretty_assertions::assert_eq!(&rendered, token);
        }
    }

    #[test]
    fn plain_normalized_spellings_are_canonical_and_everything_else_is_re_rendered() {
        let canonical = [
            "0",
            "5",
            "-5",
            "10",
            "100",
            "18446744073709551616",
            "123456789012345678900",
            "1000000000000000",
            "0.1",
            "-0.5",
            "0.05",
            "0.005",
            "0.00001",
            "0.000001",
            "21.5",
            "0.100000000000000005",
        ];
        let re_rendered = [
            "-0",
            "0.0",
            "1.50",
            "1e2",
            "1E-7",
            "-2.5E-400",
            "-0.0",
            "10000000000000000",
            "0.0000001",
        ];
        assert!(
            canonical
                .iter()
                .all(|token| NumberToken::parse(token).is_some_and(|parsed| parsed.is_canonical()))
        );
        assert!(
            re_rendered
                .iter()
                .all(|token| NumberToken::parse(token).is_some_and(|parsed| !parsed.is_canonical()))
        );
    }

    /// The plain range check agrees with the exact decimal on every token
    /// without an exponent, and leaves every token with one to it.
    #[test]
    fn a_plain_token_is_in_range_exactly_when_its_decimal_is() {
        let fraction_digits = usize::try_from(MAX_FRACTIONAL_DIGITS).expect("a small constant");
        let at_bound = format!("0.{}1", "0".repeat(fraction_digits - 1));
        let past_bound = format!("0.{}1", "0".repeat(fraction_digits));
        let trailing_zeros = format!("{at_bound}{}", "0".repeat(40));
        let integral = format!("1{}", "0".repeat(usize::try_from(MAX_INTEGRAL_DIGITS).expect("a small constant")));
        for token in VALID_TOKENS
            .iter()
            .copied()
            .chain([at_bound.as_str(), past_bound.as_str(), trailing_zeros.as_str(), integral.as_str(), "13.1000000"])
        {
            let parsed = NumberToken::parse(token).expect("a valid token");
            let exact = JsonNumber::from_str(token).is_ok();
            if parsed.is_plainly_within_range() {
                assert!(exact, "{token}");
            } else {
                assert!(!exact || token.contains(['e', 'E']), "{token}");
            }
        }
    }
}
