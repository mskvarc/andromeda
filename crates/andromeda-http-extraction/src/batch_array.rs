//! Reading the array a batch request carries, item by item.
//!
//! Clauses 5.6.7 to 5.6.10 and 5.6.20 take a non-empty JSON array. Its items
//! are read as the caller asks, either as the slice of text an entity is (to be
//! decoded straight from it) or as the small JSON value an Entity ID is, so a
//! batch of entities carrying large geometries is never built into one JSON
//! tree first.
//!
//! A body that is not an array is told apart before it is read: its first
//! byte names it, and the rest is only validated, so a number spelled past
//! what a double holds is a value that is no array rather than a refusal of
//! the reader.

use crate::{
    batch_body_refusal::{BatchBodyRefusal, BatchMembers},
    not_json_document::NotJsonDocument,
};
use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_number::json_value::json_text::json_text;
use serde::de::{Deserialize, DeserializeSeed, Deserializer, IgnoredAny, SeqAccess, Visitor};
use sonic_rs::Deserializer as JsonReader;
use std::fmt;

/// Read `body` as the non-empty JSON array a batch operation requires,
/// holding `members`, each item read as a `T`.
///
/// # Errors
///
/// Returns the [`BatchBodyRefusal`] for a body that is not JSON, not an
/// array, or an empty array.
pub(crate) fn batch_items<'b, T: Deserialize<'b>>(body: &'b [u8], members: BatchMembers) -> Result<Vec<T>, BatchBodyRefusal> {
    let text = json_text(body).map_err(not_json)?;
    read_array(text, members, || sonic_rs::from_str(text))
}

/// Read `body` as [`batch_items`] does, each item as the slice of `body` it
/// is written as, escapes and all.
///
/// # Errors
///
/// As [`batch_items`].
pub(crate) fn batch_pieces(body: &[u8], members: BatchMembers) -> Result<Vec<JsonPiece<'_>>, BatchBodyRefusal> {
    let text = json_text(body).map_err(not_json)?;
    read_array(text, members, || {
        let mut reader = JsonReader::from_str(text);
        let pieces = PieceArraySeed(text).deserialize(&mut reader)?;
        reader.end()?;
        Ok(pieces)
    })
}

/// Read `text` as a non-empty array with `read` once its first byte opens one.
fn read_array<T>(text: &str, members: BatchMembers, read: impl FnOnce() -> Result<Vec<T>, sonic_rs::Error>) -> Result<Vec<T>, BatchBodyRefusal> {
    if text.trim_ascii_start().as_bytes().first() != Some(&b'[') {
        sonic_rs::from_str::<IgnoredAny>(text).map_err(not_json)?;
        return Err(BatchBodyRefusal::NotAnArray { members });
    }
    let items = read().map_err(not_json)?;
    if items.is_empty() {
        return Err(BatchBodyRefusal::Empty { members });
    }
    Ok(items)
}

/// The refusal of a body that is no JSON document.
const fn not_json(source: sonic_rs::Error) -> BatchBodyRefusal {
    BatchBodyRefusal::NotJson(NotJsonDocument(source))
}

/// Reads an array of the text `0` as the pieces its items are.
#[derive(Debug, Clone, Copy)]
struct PieceArraySeed<'b>(&'b str);

impl<'de, 'b> DeserializeSeed<'de> for PieceArraySeed<'b> {
    type Value = Vec<JsonPiece<'b>>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Vec<JsonPiece<'b>>, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de, 'b> Visitor<'de> for PieceArraySeed<'b> {
    type Value = Vec<JsonPiece<'b>>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON array")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Vec<JsonPiece<'b>>, A::Error> {
        let mut read = Vec::with_capacity(items.size_hint().unwrap_or(0));
        while let Some(item) = items.next_element_seed(JsonPiece::seed(self.0))? {
            read.push(item);
        }
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        batch_array::{batch_items, batch_pieces},
        batch_body_refusal::{BatchBodyRefusal, BatchMembers},
    };
    use andromeda_json_literal::piece::JsonPiece;
    use sonic_rs::Value;

    #[test]
    fn an_array_body_is_read_item_by_item() {
        // The reverse solidus of the unicode escape is a format argument, so no tool rewrites the escape into the character it names.
        let escaped = format!(r#""{}u00e9""#, '\\');
        let body = format!(r#"[{{"id":"a"}}, 7, null, {escaped}]"#);
        let items = batch_pieces(body.as_bytes(), BatchMembers::Entities).expect("an array");
        pretty_assertions::assert_eq!(
            items.iter().map(|item| item.text()).collect::<Vec<_>>(),
            vec![r#"{"id":"a"}"#, "7", "null", escaped.as_str()]
        );
    }

    /// Each item is a slice of the body, escapes and all, so a batch hands its
    /// items on without copying them.
    #[test]
    fn every_item_is_a_slice_of_the_body() {
        let text = format!(r#"[{{"id":"{}u0061"}}, {{"id":"b"}}]"#, '\\');
        let body = text.as_bytes();
        let items: Vec<JsonPiece<'_>> = batch_pieces(body, BatchMembers::Entities).expect("an array");
        for item in items {
            let start = item.text().as_ptr() as usize - body.as_ptr() as usize;
            assert!(start + item.text().len() <= body.len(), "{}", item.text());
        }
    }

    #[test]
    fn a_body_that_is_no_non_empty_array_is_refused_for_what_it_is() {
        assert!(matches!(
            batch_items::<Value>(b"[]", BatchMembers::EntityIds),
            Err(BatchBodyRefusal::Empty { .. })
        ));
        for body in [&br#"{"a":[1]}"#[..], b"7", b"\"x\"", b"null", b" 1e400", b"-0"] {
            assert!(matches!(
                batch_items::<Value>(body, BatchMembers::EntityIds),
                Err(BatchBodyRefusal::NotAnArray { .. })
            ));
        }
        for body in [&b"[1,"[..], b"[1] x", b"{", b"", b"7 x"] {
            assert!(matches!(batch_items::<Value>(body, BatchMembers::EntityIds), Err(BatchBodyRefusal::NotJson(_))));
            assert!(matches!(batch_pieces(body, BatchMembers::Entities), Err(BatchBodyRefusal::NotJson(_))));
        }
    }

    /// Clause 5.5.4: the batch reader words a body that is no JSON as every
    /// other body reader does.
    #[test]
    fn a_body_that_is_no_json_is_named_as_every_reader_names_it() {
        let refusal = batch_items::<Value>(b"[1,", BatchMembers::Entities).expect_err("not a JSON document");
        assert!(refusal.to_string().starts_with("request body is not a JSON document:"), "{refusal}");
    }

    /// RFC 8259 section 8.1: JSON text is UTF-8, so a body holding a string
    /// of other bytes is no JSON document, whether its items are read as
    /// values or as the slices they are written as.
    #[test]
    fn a_body_that_is_no_utf8_is_no_json() {
        for body in [&b"[\"\xff\"]"[..], b"{\"a\":\"\xff\xfe\"}", b"[{\"id\":\"urn:a\",\"n\":\"\xff\xfe\"}]"] {
            assert!(matches!(batch_items::<Value>(body, BatchMembers::EntityIds), Err(BatchBodyRefusal::NotJson(_))));
            assert!(matches!(batch_pieces(body, BatchMembers::Entities), Err(BatchBodyRefusal::NotJson(_))));
        }
    }
}
