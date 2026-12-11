//! Bytes a client or a peer sent, checked to be the UTF-8 a JSON text is.
//!
//! IETF RFC 8259 section 8.1 makes a JSON text UTF-8 throughout. The JSON
//! reader checks the text of a value it passes over or lends as written for
//! its grammar alone, so bytes are checked whole, once, before any reader
//! reads them, and read as text from then on. Bytes that are not UTF-8 are
//! refused with the reader's own positioned syntax error, so every reader of
//! a refusal files them as text that is no JSON.

use serde::de::{Error as DeserializeError, IgnoredAny};
use std::str;
use thiserror::Error;

/// Bytes that are not UTF-8, for which the JSON reader gave no error of its
/// own.
#[derive(Debug, Error)]
#[error("the JSON text is not UTF-8")]
struct NotUtf8;

/// The text the bytes `bytes` spell.
///
/// # Errors
///
/// Returns the JSON reader's syntax error locating the first byte that is not
/// UTF-8.
pub fn json_text(bytes: &[u8]) -> Result<&str, sonic_rs::Error> {
    str::from_utf8(bytes).map_err(|_| not_utf8(bytes))
}

/// The refusal of `bytes`, which are not UTF-8: the JSON reader's own, which
/// checks the whole text and locates the first byte that is not.
#[cold]
fn not_utf8(bytes: &[u8]) -> sonic_rs::Error {
    match sonic_rs::from_slice::<IgnoredAny>(bytes) {
        Err(refusal) => refusal,
        Ok(IgnoredAny) => <sonic_rs::Error as DeserializeError>::custom(NotUtf8),
    }
}

#[cfg(test)]
mod tests {
    use crate::json_value::json_text::json_text;

    #[test]
    fn utf8_bytes_are_their_text() {
        pretty_assertions::assert_eq!(json_text("{\"a\":\"é😀\"}".as_bytes()).ok(), Some("{\"a\":\"é😀\"}"));
    }

    #[test]
    fn bytes_that_are_not_utf8_are_a_positioned_syntax_error() {
        for (bytes, column) in [(&b"{\"a\":\"\xff\"}"[..], 7), (b"{\"\xff\":1}", 3), (b"[\"x\xc3\"]", 4), (b"\"\xe2\x82\"", 2)] {
            let refused = json_text(bytes).expect_err("not UTF-8");
            assert!(refused.is_syntax(), "{refused}");
            pretty_assertions::assert_eq!((refused.line(), refused.column()), (1, column), "{bytes:?}");
        }
    }
}
