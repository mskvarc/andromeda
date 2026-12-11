//! The content of a value object's `@value`, read without knowing yet whether
//! the object is a literal or a JSON literal.
//!
//! JSON-LD orders nothing inside an object, so `@type: @json` may come after
//! `@value`. The content is therefore kept as the text it was written as, and
//! read as a literal or admitted as a JSON literal once the object is closed.
//! A string is unescaped as it is read, because the NGSI-LD Null is recognised
//! in `@value` whatever the object turns out to be: written without escapes it
//! is read in place, and with escapes it is unescaped once, straight into the
//! text a literal keeps.

use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError, piece::JsonPiece};
use andromeda_ngsi_ld_number::{
    JsonNumber,
    json_value::{json_error_text::JsonErrorText, reader_tokens::deserialize_raw_value},
};
use compact_str::CompactString;
use serde::{
    Deserialize,
    Deserializer,
    de::{Error, Visitor},
};
use std::{borrow::Cow, fmt, str::FromStr};

/// The content of one `@value`.
#[derive(Debug)]
pub(crate) struct RawScalar<'de> {
    /// The content as written, the text of one JSON value the reader
    /// validated: borrowed from the decoded document, copied only when the
    /// reader lends no text with an escape in it.
    raw: Cow<'de, str>,
    /// The content unescaped, when it is a string.
    text: Option<ScalarText<'de>>,
}

/// A string `@value`, unescaped.
#[derive(Debug)]
pub(crate) enum ScalarText<'de> {
    /// Written without escapes: the text as it stands in the decoded document.
    InPlace(&'de str),
    /// Written with escapes: the text they resolve to, held inline when short.
    Unescaped(CompactString),
}

impl ScalarText<'_> {
    /// The text.
    pub(crate) fn as_str(&self) -> &str {
        match self {
            ScalarText::InPlace(text) => text,
            ScalarText::Unescaped(text) => text.as_str(),
        }
    }

    /// The text as a literal keeps it: copied once when read in place, given up
    /// when already unescaped.
    pub(crate) fn into_compact(self) -> CompactString {
        match self {
            ScalarText::InPlace(text) => CompactString::from(text),
            ScalarText::Unescaped(text) => text,
        }
    }

    /// The text as an owned string.
    pub(crate) fn into_string(self) -> String {
        match self {
            ScalarText::InPlace(text) => text.to_owned(),
            ScalarText::Unescaped(text) => text.into_string(),
        }
    }
}

impl<'de> Deserialize<'de> for ScalarText<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ScalarText<'de>, D::Error> {
        deserializer.deserialize_str(ScalarTextVisitor)
    }
}

/// Reads one JSON string as a [`ScalarText`].
struct ScalarTextVisitor;

impl<'de> Visitor<'de> for ScalarTextVisitor {
    type Value = ScalarText<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a string")
    }

    fn visit_borrowed_str<E: Error>(self, text: &'de str) -> Result<ScalarText<'de>, E> {
        Ok(ScalarText::InPlace(text))
    }

    fn visit_str<E: Error>(self, text: &str) -> Result<ScalarText<'de>, E> {
        Ok(ScalarText::Unescaped(CompactString::from(text)))
    }

    fn visit_string<E: Error>(self, text: String) -> Result<ScalarText<'de>, E> {
        Ok(ScalarText::Unescaped(CompactString::from(text)))
    }
}

/// The content of one `@value` read as a literal clause 4.6.3 can hold.
#[derive(Debug)]
pub(crate) enum ScalarContent {
    /// An exact number.
    Number(JsonNumber),
    /// A string.
    String(CompactString),
    /// A boolean.
    Boolean(bool),
}

/// The text of the string `written` holds when it holds no escape: the
/// reader validated the string, so the text is what stands between its quotes.
fn unescaped(written: &str) -> Option<&str> {
    if written.contains('\\') {
        return None;
    }
    written.strip_prefix('"')?.strip_suffix('"')
}

impl<'de> RawScalar<'de> {
    /// Read the content captured as `raw`. The capture tells a string from any
    /// other content only once it is read, so a string is unescaped from the
    /// captured text.
    ///
    /// # Errors
    ///
    /// Returns the reader's failure for a string it cannot unescape.
    pub(crate) fn from_written(raw: Cow<'de, str>) -> Result<RawScalar<'de>, sonic_rs::Error> {
        let text = match &raw {
            Cow::Borrowed(written) => match unescaped(written) {
                Some(text) => Some(ScalarText::InPlace(text)),
                None if written.starts_with('"') => Some(sonic_rs::from_str::<ScalarText<'de>>(written)?),
                None => None,
            },
            Cow::Owned(written) if written.starts_with('"') => Some(ScalarText::Unescaped(sonic_rs::from_str::<ScalarText<'_>>(written)?.into_compact())),
            Cow::Owned(_) => None,
        };
        Ok(RawScalar { raw, text })
    }

    /// The content when it is a string.
    pub(crate) fn text(&self) -> Option<&str> {
        self.text.as_ref().map(ScalarText::as_str)
    }

    /// The content when it is a string, given up.
    pub(crate) fn into_text(self) -> Option<ScalarText<'de>> {
        self.text
    }

    /// The content as the nearest binary64 value, when it is a number.
    pub(crate) fn as_f64(&self) -> Option<f64> {
        self.number_text().and_then(|text| text.parse().ok())
    }

    /// The content's text when it is a number.
    fn number_text(&self) -> Option<&str> {
        let text = self.raw.as_ref();
        text.starts_with(['-', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9']).then_some(text)
    }

    /// The content as the JSON literal a `@json` value object carries,
    /// admitted from the text already captured.
    ///
    /// # Errors
    ///
    /// Returns the [`JsonLiteralError`] admission raises.
    pub(crate) fn into_json_literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        JsonLiteral::admit_raw(JsonPiece::new(&self.raw))
    }

    /// The content as a literal: `None` for an object, an array, `null` or a
    /// number outside the supported range, none of which a plain value object
    /// carries.
    pub(crate) fn into_scalar(self) -> Option<ScalarContent> {
        if let Some(number) = self.number_text() {
            return JsonNumber::from_str(number).ok().map(ScalarContent::Number);
        }
        if let Some(text) = self.text {
            return Some(ScalarContent::String(text.into_compact()));
        }
        match self.raw.as_ref() {
            "true" => Some(ScalarContent::Boolean(true)),
            "false" => Some(ScalarContent::Boolean(false)),
            // `&str` is unbounded; anything else is `null`, an object or an
            // array.
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for RawScalar<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RawScalar<'de>, D::Error> {
        deserialize_raw_value(deserializer, RawScalarVisitor)
    }
}

/// Reads one `@value` as the text the JSON reader hands it over as.
struct RawScalarVisitor;

impl<'de> Visitor<'de> for RawScalarVisitor {
    type Value = RawScalar<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("one JSON value as written")
    }

    fn visit_borrowed_str<E: Error>(self, written: &'de str) -> Result<RawScalar<'de>, E> {
        RawScalar::from_written(Cow::Borrowed(written)).map_err(|error| E::custom(JsonErrorText::new(&error)))
    }

    fn visit_str<E: Error>(self, written: &str) -> Result<RawScalar<'de>, E> {
        RawScalar::from_written(Cow::Owned(written.to_owned())).map_err(|error| E::custom(JsonErrorText::new(&error)))
    }
}

#[cfg(test)]
mod tests {
    use crate::codec::raw_scalar::{RawScalar, ScalarContent, ScalarText};

    #[test]
    fn a_long_decimal_keeps_its_value() {
        let scalar: RawScalar<'_> = sonic_rs::from_str("123456789012345678901234567890.5").expect("a number");
        assert!(matches!(scalar.into_scalar(), Some(ScalarContent::Number(number)) if number.to_string() == "123456789012345678901234567890.5"));
    }

    #[test]
    fn an_object_is_kept_as_its_text() {
        let scalar: RawScalar<'_> = sonic_rs::from_str(r#"{"a": 1.50}"#).expect("an object");
        pretty_assertions::assert_eq!(scalar.into_json_literal().expect("a JSON literal").text(), r#"{"a":1.5}"#);
    }

    #[test]
    fn a_string_is_unescaped_once() {
        let scalar: RawScalar<'_> = sonic_rs::from_str(r#""a\"b""#).expect("a string");
        pretty_assertions::assert_eq!(scalar.text(), Some("a\"b"));
        assert!(matches!(scalar.into_text(), Some(ScalarText::Unescaped(text)) if text == "a\"b"));
    }

    #[test]
    fn a_string_without_escapes_is_read_in_place() {
        let scalar: RawScalar<'_> = sonic_rs::from_str(r#""a string longer than twenty-four bytes""#).expect("a string");
        assert!(matches!(
            scalar.into_text(),
            Some(ScalarText::InPlace("a string longer than twenty-four bytes"))
        ));
    }

    /// A short escaped string resolves straight into an inline text.
    #[test]
    fn a_short_escaped_string_is_held_inline() {
        let scalar: RawScalar<'_> = sonic_rs::from_str(r#""a\tb""#).expect("a string");
        assert!(matches!(scalar.into_scalar(), Some(ScalarContent::String(text)) if text == "a\tb" && !text.is_heap_allocated()));
    }

    /// RFC 8259 section 7: a character outside the Basic Multilingual Plane
    /// escapes as a surrogate pair, which resolves to that one character; a
    /// lone surrogate escapes no character.
    #[test]
    fn an_escaped_surrogate_pair_resolves_to_its_one_character() {
        let scalar: RawScalar<'_> = sonic_rs::from_str("\"\\ud83d\\ude00\"").expect("a string");
        assert!(matches!(scalar.into_text(), Some(ScalarText::Unescaped(text)) if text == "\u{1F600}"));
        assert!(sonic_rs::from_str::<RawScalar<'_>>(r#""\ud83d""#).is_err());
    }
}
