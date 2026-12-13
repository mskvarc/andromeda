//! The canonical spelling of one JSON number token.
//!
//! A JSON literal keeps each number's value, not its spelling (ETSI GS CIM 009
//! clause 4.6.3), so its canonical text writes every number as [`JsonNumber`]
//! renders it. Most tokens a client writes (`21.5`, `13`, `0.5`) already are
//! that rendering, and their characters alone tell so: such a token is its own
//! canonical spelling, and no decimal is built for it. Only a token in another
//! spelling, or one its characters do not settle, is parsed into its exact
//! value, which renders the spelling.

use crate::{JsonNumber, JsonNumberError, number_token::NumberToken};
use std::str::FromStr;

/// How one JSON number token is written in its canonical spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanonicalSpelling<'a> {
    /// The token itself: it spells its value as [`JsonNumber`] renders it, and
    /// the value lies within the range the broker keeps.
    AsWritten(&'a str),
    /// The value of a token in another spelling, or of one whose characters
    /// alone do not show it canonical; its `Display` is the canonical
    /// spelling.
    Rewritten(JsonNumber),
}

impl<'a> CanonicalSpelling<'a> {
    /// The canonical spelling of the JSON number token `token`, decided from
    /// its characters alone when they suffice.
    ///
    /// # Errors
    ///
    /// Returns the [`JsonNumberError`] [`JsonNumber::from_str`] gives:
    /// [`JsonNumberError::InvalidSyntax`] for a text that is no JSON number,
    /// and [`JsonNumberError::TooManyIntegralDigits`] or
    /// [`JsonNumberError::TooManyFractionalDigits`] for a value outside the
    /// range PostgreSQL `NUMERIC` stores.
    pub fn of(token: &'a str) -> Result<CanonicalSpelling<'a>, JsonNumberError> {
        if NumberToken::parse(token).is_some_and(|parsed| parsed.is_canonical() && parsed.is_plainly_within_range()) {
            return Ok(CanonicalSpelling::AsWritten(token));
        }
        JsonNumber::from_str(token).map(CanonicalSpelling::Rewritten)
    }
}

#[cfg(test)]
mod tests {
    use crate::{JsonNumber, JsonNumberError, canonical_spelling::CanonicalSpelling};
    use std::str::FromStr;

    /// The text `token` is written as in its canonical spelling.
    fn written(token: &str) -> String {
        match CanonicalSpelling::of(token).expect("a number in range") {
            CanonicalSpelling::AsWritten(text) => text.to_owned(),
            CanonicalSpelling::Rewritten(number) => number.to_string(),
        }
    }

    /// The largest integral digit run and the longest fraction the range
    /// keeps, each written without a trailing zero.
    fn range_edges() -> [String; 3] {
        ["9".repeat(131_072), format!("0.{}", "1".repeat(16_383)), format!("-1.{}", "1".repeat(16_383))]
    }

    #[test]
    fn a_canonical_token_within_range_is_its_own_spelling() {
        let edges = range_edges();
        let tokens = [
            "0",
            "13",
            "21.5",
            "0.5",
            "-3",
            "0.05",
            "-21.25",
            "18446744073709551616",
            "0.100000000000000005",
            "100",
            "-120",
            "1000000000000000",
            "0.001",
            "0.00001",
            "0.000001",
        ]
        .into_iter()
        .chain(edges.iter().map(String::as_str));
        for token in tokens {
            pretty_assertions::assert_eq!(CanonicalSpelling::of(token).expect("a number"), CanonicalSpelling::AsWritten(token), "{token}");
        }
    }

    /// Clause 4.6.3 keeps the value: `1.0`, `1e0` and `1` are one number, and
    /// every spelling of zero is `0`.
    #[test]
    fn a_token_in_another_spelling_is_rewritten_from_its_value() {
        for (token, canonical) in [
            ("1.0", "1"),
            ("1e0", "1"),
            ("-0", "0"),
            ("-0.0", "0"),
            ("0.50", "0.5"),
            ("1.50", "1.5"),
            ("1E3", "1000"),
            ("1E-7", "1E-7"),
            ("-2.5e-400", "-2.5E-400"),
            ("15E+299", "15e+299"),
        ] {
            let spelling = CanonicalSpelling::of(token).expect("a number");
            assert!(matches!(&spelling, CanonicalSpelling::Rewritten(_)), "{token}");
            pretty_assertions::assert_eq!(written(token), canonical, "{token}");
        }
    }

    /// Past fifteen trailing zeros of an integer, or five zeros after the
    /// point of a value below one, the canonical spelling carries an exponent.
    #[test]
    fn a_token_past_the_plain_zero_runs_is_rewritten_with_an_exponent() {
        for (token, canonical) in [("10000000000000000", "1e+16"), ("-1200000000000000000", "-12e+17"), ("0.0000001", "1E-7")] {
            let spelling = CanonicalSpelling::of(token).expect("a number");
            assert!(matches!(&spelling, CanonicalSpelling::Rewritten(_)), "{token}");
            pretty_assertions::assert_eq!(written(token), canonical, "{token}");
        }
    }

    #[test]
    fn a_token_outside_the_range_or_the_grammar_is_refused_as_the_exact_parse_refuses_it() {
        let [integral, fractional, _] = range_edges();
        for token in [format!("{integral}9"), String::from("1e131072"), String::from("1e999999999999999999999999")] {
            assert!(matches!(CanonicalSpelling::of(&token), Err(JsonNumberError::TooManyIntegralDigits)), "{token}");
        }
        for token in [format!("{fractional}1"), String::from("1e-16384"), String::from("-1e-999999999999999999999999")] {
            assert!(
                matches!(CanonicalSpelling::of(&token), Err(JsonNumberError::TooManyFractionalDigits)),
                "{token}"
            );
        }
        for token in ["", "01", "-01", "+1", "1.", ".5", "1e", "NaN", "1 "] {
            assert!(matches!(CanonicalSpelling::of(token), Err(JsonNumberError::InvalidSyntax)), "{token:?}");
        }
    }

    /// The spelling is the text the exact parse renders, for every token,
    /// whichever way it is decided.
    #[test]
    fn the_spelling_is_the_rendering_of_the_exact_parse() {
        let edges = range_edges();
        let tokens = [
            "0",
            "-0",
            "0.0",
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
            "1E-7",
            "1E3",
            "-2.5E-400",
            "15E+299",
            "1e400",
            "0e-999999",
            "18446744073709551616",
            "123456789012345678900",
            "0.100000000000000005",
        ]
        .into_iter()
        .chain(edges.iter().map(String::as_str));
        for token in tokens {
            pretty_assertions::assert_eq!(written(token), JsonNumber::from_str(token).expect("a number").to_string(), "{token}");
        }
    }
}
