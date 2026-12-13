//! A stored array of strings read straight into the values the strings spell.
//!
//! A Relationship's targets and a `VocabProperty`'s terms are stored as an
//! array of their strings. Each string is parsed as it is read, borrowed from
//! the stored text unless it holds an escape, so no string and no array of
//! strings is built on the way. A string that does not parse is reported only
//! once the whole text has read as one array of strings: a text that is not
//! one is refused as such, whichever of its strings parse.

use crate::codec::borrowed_text::BorrowedText;
use serde::de::{DeserializeSeed, Deserializer, SeqAccess, Visitor};
use std::{fmt, marker::PhantomData, str::FromStr};

/// The seed reading one array of strings as the `T` each spells.
#[derive(Debug)]
pub(crate) struct ParsedStrings<T>(PhantomData<T>);

impl<T> ParsedStrings<T> {
    /// The seed reading an array of strings as `T`s.
    pub(crate) const fn new() -> ParsedStrings<T> {
        ParsedStrings(PhantomData)
    }
}

impl<'de, T: FromStr> DeserializeSeed<'de> for ParsedStrings<T> {
    type Value = Result<Vec<T>, T::Err>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Result<Vec<T>, T::Err>, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de, T: FromStr> Visitor<'de> for ParsedStrings<T> {
    type Value = Result<Vec<T>, T::Err>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a sequence")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut strings: A) -> Result<Result<Vec<T>, T::Err>, A::Error> {
        let mut parsed = Vec::new();
        let mut refused = None;
        while let Some(BorrowedText(text)) = strings.next_element::<BorrowedText<'de>>()? {
            if refused.is_none() {
                match text.parse::<T>() {
                    Ok(value) => parsed.push(value),
                    Err(refusal) => refused = Some(refusal),
                }
            }
        }
        Ok(refused.map_or(Ok(parsed), Err))
    }
}

#[cfg(test)]
mod tests {
    use crate::codec::parsed_strings::ParsedStrings;
    use serde::de::DeserializeSeed;
    use std::num::{IntErrorKind, ParseIntError};

    fn parsed(json: &str) -> Result<Result<Vec<u8>, ParseIntError>, sonic_rs::Error> {
        let mut deserializer = sonic_rs::Deserializer::from_str(json);
        let value = ParsedStrings::<u8>::new().deserialize(&mut deserializer)?;
        deserializer.end()?;
        Ok(value)
    }

    #[test]
    fn each_string_is_parsed_in_order() {
        pretty_assertions::assert_eq!(parsed(r#"["1", "2", "30"]"#).expect("an array of strings").expect("numbers"), [1, 2, 30]);
        pretty_assertions::assert_eq!(parsed("[]").expect("an array of strings").expect("numbers"), Vec::<u8>::new());
    }

    #[test]
    fn the_first_string_that_does_not_parse_is_the_refusal() {
        let refusal = parsed(r#"["1", "x", "300"]"#)
            .expect("an array of strings")
            .expect_err("a string that is no number");
        pretty_assertions::assert_eq!(refusal.kind(), &IntErrorKind::InvalidDigit);
    }

    #[test]
    fn a_text_that_is_no_array_of_strings_is_refused_before_any_string_that_does_not_parse() {
        assert!(parsed(r#"["x", 5]"#).is_err());
        assert!(parsed(r#"["x"] y"#).is_err());
        assert!(parsed(r#""1""#).is_err());
    }
}
