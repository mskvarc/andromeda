//! The two newtype names sonic-rs reserves for JSON text carried as written.
//!
//! sonic-rs writes a struct named by one of these names, whose one field
//! carries the same name, by copying the field's text into the output
//! unchanged: as one number for [`RAW_NUMBER_TOKEN`], as one JSON value for
//! [`RAW_VALUE_TOKEN`]. Its reader, asked for a newtype of
//! [`RAW_VALUE_TOKEN`], hands the next value over as the text it was written
//! as, validated, instead of reading it. Every other serializer and
//! deserializer treats the names as ordinary ones.
//!
//! This module is the one place the names are spelled; every reader and
//! writer that carries text verbatim goes through the functions here or
//! compares names against the constants.

use serde::{Deserializer, Serializer, de::Visitor, ser::SerializeStruct};

/// The newtype name sonic-rs writes a number's text under verbatim.
pub const RAW_NUMBER_TOKEN: &str = "$sonic_rs::private::JsonNumber";

/// The newtype name sonic-rs writes, and reads, one JSON value's text under
/// verbatim.
pub const RAW_VALUE_TOKEN: &str = "$sonic_rs::LazyValue";

/// Whether `name` is one of the newtype names sonic-rs carries text under
/// verbatim, which a deserializer rewriting what it reads hands over
/// untouched.
#[must_use]
pub fn is_reader_token(name: &str) -> bool {
    name == RAW_VALUE_TOKEN || name == RAW_NUMBER_TOKEN
}

/// Write `text`, the text of one JSON value, verbatim.
///
/// sonic-rs copies the text into its output unchecked, so `text` must be
/// valid JSON already.
///
/// # Errors
///
/// Returns the serializer's error.
pub fn serialize_raw_value<S: Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serialize_token(RAW_VALUE_TOKEN, text, serializer)
}

/// Write `spelling`, the text of one JSON number, verbatim.
///
/// sonic-rs copies the spelling into its output unchecked, so `spelling` must
/// follow the number grammar of IETF RFC 8259 section 6 already.
///
/// # Errors
///
/// Returns the serializer's error.
pub fn serialize_raw_number<S: Serializer>(spelling: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serialize_token(RAW_NUMBER_TOKEN, spelling, serializer)
}

/// Write `text` as the one field of a struct named `token`.
fn serialize_token<S: Serializer>(token: &'static str, text: &str, serializer: S) -> Result<S::Ok, S::Error> {
    let mut written = serializer.serialize_struct(token, 1)?;
    written.serialize_field(token, text)?;
    written.end()
}

/// Ask `deserializer` for its next value as written.
///
/// sonic-rs's reader skips the value with full validation and calls
/// `visitor.visit_borrowed_str` with its text when the text holds no escape,
/// or `visitor.visit_str` with the same slice of its input when it does; the
/// text excludes the whitespace around the value. Every other deserializer
/// calls `visitor.visit_newtype_struct` with itself.
///
/// # Errors
///
/// Returns the deserializer's error, or the visitor's.
pub fn deserialize_raw_value<'de, D: Deserializer<'de>, V: Visitor<'de>>(deserializer: D, visitor: V) -> Result<V::Value, D::Error> {
    deserializer.deserialize_newtype_struct(RAW_VALUE_TOKEN, visitor)
}

#[cfg(test)]
mod tests {
    use crate::json_value::reader_tokens::{
        RAW_NUMBER_TOKEN,
        RAW_VALUE_TOKEN,
        deserialize_raw_value,
        is_reader_token,
        serialize_raw_number,
        serialize_raw_value,
    };
    use serde::{
        Deserialize,
        Deserializer,
        Serialize,
        Serializer,
        de::{Error, Visitor},
    };
    use std::fmt;

    /// Text written verbatim by the token it names.
    struct Verbatim(&'static str, &'static str);

    impl Serialize for Verbatim {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            match self.0 {
                "value" => serialize_raw_value(self.1, serializer),
                _ => serialize_raw_number(self.1, serializer),
            }
        }
    }

    /// The text sonic-rs's reader hands over for a value, and whether it was
    /// lent as a borrowed slice.
    #[derive(Debug, PartialEq, Eq)]
    struct Written(String, bool);

    /// Collects what the reader hands over.
    struct WrittenVisitor;

    impl<'de> Visitor<'de> for WrittenVisitor {
        type Value = Written;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a value as written")
        }

        fn visit_borrowed_str<E: Error>(self, text: &'de str) -> Result<Written, E> {
            Ok(Written(text.to_owned(), true))
        }

        fn visit_str<E: Error>(self, text: &str) -> Result<Written, E> {
            Ok(Written(text.to_owned(), false))
        }
    }

    impl<'de> Deserialize<'de> for Written {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Written, D::Error> {
            deserialize_raw_value(deserializer, WrittenVisitor)
        }
    }

    #[test]
    fn a_raw_value_and_a_raw_number_are_written_verbatim() {
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&[Verbatim("value", r#"{"b" : 1.50,"a":[1E2]}"#), Verbatim("number", "-0")]).ok(),
            Some(r#"[{"b" : 1.50,"a":[1E2]},-0]"#.to_owned())
        );
    }

    #[test]
    fn the_reader_hands_a_value_over_as_written_without_its_surrounding_whitespace() {
        let read: Vec<Written> = sonic_rs::from_str(r#"[ {"a" : 1.50} , "x\ny" , 1E2 ]"#).expect("a text");
        pretty_assertions::assert_eq!(
            read,
            vec![
                Written(r#"{"a" : 1.50}"#.to_owned(), true),
                Written(r#""x\ny""#.to_owned(), false),
                Written("1E2".to_owned(), true),
            ]
        );
    }

    #[test]
    fn only_the_two_reader_tokens_are_reader_tokens() {
        assert!(is_reader_token(RAW_VALUE_TOKEN));
        assert!(is_reader_token(RAW_NUMBER_TOKEN));
        assert!(!is_reader_token("JsonLiteral"));
    }
}
