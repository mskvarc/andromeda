//! A JSON string of an expanded document, read in place when it is written
//! without escapes.
//!
//! The codec decodes from a text it holds for the whole decode, so a string
//! with no escape is a slice of that text and costs no allocation; only a
//! string whose escapes have to be resolved is copied, once.

use serde::Deserialize;
use std::borrow::Cow;

/// One JSON string, borrowed from the decoded text when it holds no escape.
#[derive(Debug, Deserialize)]
#[serde(transparent)]
pub(crate) struct BorrowedText<'a>(#[serde(borrow)] pub(crate) Cow<'a, str>);

#[cfg(test)]
mod tests {
    use crate::codec::borrowed_text::BorrowedText;
    use std::borrow::Cow;

    #[test]
    fn a_string_without_escapes_is_borrowed_from_the_text() {
        let text: BorrowedText<'_> = serde_json::from_str(r#""https://example.org/T""#).expect("a string");
        assert!(matches!(text.0, Cow::Borrowed("https://example.org/T")), "{text:?}");
    }

    #[test]
    fn a_string_with_escapes_is_unescaped_into_its_own_text() {
        let text: BorrowedText<'_> = serde_json::from_str(r#""a\"b""#).expect("a string");
        assert!(matches!(&text.0, Cow::Owned(unescaped) if unescaped == "a\"b"), "{text:?}");
    }
}
