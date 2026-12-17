//! A value read from the string a deserializer hands over, parsed where the
//! deserializer lends it.
//!
//! A type that parses from text names [`ParsedText`] of itself in
//! `#[serde(try_from = "...")]` and converts it with
//! [`ParsedText::into_result`]. Its string is parsed while the deserializer
//! lends it, so no string of its own is built for a parse that keeps none of
//! it. The visitor accepts every string and hands the parse's outcome over,
//! and the conversion raises a refused text's error once the deserializer has
//! returned: a refusal reads as a reading through an owned string raises it,
//! where a reader adds the position only of an error raised while it reads.

use serde::de::{Deserialize, Deserializer, Error as DeserializeError, Unexpected, Visitor};
use std::{fmt, marker::PhantomData, str::FromStr};

/// The outcome of parsing the string a deserializer handed over as a `T`.
pub struct ParsedText<T: FromStr>(Result<T, T::Err>);

impl<T: FromStr> ParsedText<T> {
    /// The value the string parsed into, or the error that refused it.
    ///
    /// # Errors
    ///
    /// Returns the parse error of `T` for a string `T` refuses.
    pub fn into_result(self) -> Result<T, T::Err> {
        self.0
    }
}

/// Implements `TryFrom<ParsedText<$type>>` for `$type`, the conversion
/// `#[serde(try_from = "ParsedText<Self>")]` requires.
///
/// Expands to one impl whose error is the `FromStr` error of `$type` and whose
/// body is [`ParsedText::into_result`]: parsing stays in `FromStr`, and this
/// only hands its outcome to serde. A type whose conversion does more than
/// return that outcome (a type parsed as one stage and checked into another)
/// writes its own impl.
///
/// # Usage
///
/// ```ignore
/// andromeda_ngsi_ld_lexicon::impl_try_from_parsed_text!(CountPolicy);
/// ```
#[macro_export]
macro_rules! impl_try_from_parsed_text {
    ($type:ty) => {
        impl ::core::convert::TryFrom<$crate::parsed_text::ParsedText<$type>> for $type {
            type Error = <$type as ::core::str::FromStr>::Err;

            fn try_from(parsed: $crate::parsed_text::ParsedText<$type>) -> ::core::result::Result<Self, Self::Error> {
                parsed.into_result()
            }
        }
    };
}

// Hand-written: the string is parsed by `T`'s `FromStr` inside the visitor,
// with its outcome handed over whole, which no derive expresses.
impl<'de, T: FromStr> Deserialize<'de> for ParsedText<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ParsedText<T>, D::Error> {
        deserializer.deserialize_string(ParsedTextVisitor(PhantomData))
    }
}

/// Parses the string a deserializer hands over as a `T`, expecting what a
/// string's own reading expects.
struct ParsedTextVisitor<T>(PhantomData<T>);

impl<T: FromStr> Visitor<'_> for ParsedTextVisitor<T> {
    type Value = ParsedText<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a string")
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<ParsedText<T>, E> {
        Ok(ParsedText(text.parse()))
    }

    fn visit_bytes<E: DeserializeError>(self, bytes: &[u8]) -> Result<ParsedText<T>, E> {
        str::from_utf8(bytes)
            .map(|text| ParsedText(text.parse()))
            .map_err(|_| E::invalid_value(Unexpected::Bytes(bytes), &self))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        parsed_text::ParsedText,
        time::{
            date_time::{NgsiLdDateTime, NgsiLdDateTimeError},
            lexical::LexicalError,
        },
    };
    use serde::{
        Deserialize,
        de::value::{BorrowedStrDeserializer, Error as ValueError, StringDeserializer},
    };

    #[test]
    fn a_borrowed_and_an_owned_string_parse_into_the_same_value() {
        let text = "2026-08-04T12:00:00Z";
        let borrowed = ParsedText::<NgsiLdDateTime>::deserialize(BorrowedStrDeserializer::<ValueError>::new(text)).map(ParsedText::into_result);
        let owned = ParsedText::<NgsiLdDateTime>::deserialize(StringDeserializer::<ValueError>::new(text.to_owned())).map(ParsedText::into_result);
        let parsed = text.parse::<NgsiLdDateTime>();
        assert_eq!(borrowed, Ok(parsed));
        assert_eq!(owned, Ok(parsed));
    }

    #[test]
    fn a_refused_string_is_handed_over_with_its_parse_error() {
        let read = ParsedText::<NgsiLdDateTime>::deserialize(BorrowedStrDeserializer::<ValueError>::new("2026-08-04")).map(ParsedText::into_result);
        assert_eq!(read, Ok(Err(NgsiLdDateTimeError::Lexical(LexicalError::Malformed))));
    }
}
