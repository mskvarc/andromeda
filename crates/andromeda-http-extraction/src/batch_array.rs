//! Reading the array of Entity IDs a batch delete carries.
//!
//! Clause 5.6.10 takes a non-empty JSON array of Entity IDs, each item a
//! small JSON value read as it is decoded.
//!
//! A body that is not an array is told apart before it is read: its first
//! byte names it, and the rest is only validated, so a number spelled past
//! what a double holds is a value that is no array rather than a refusal of
//! the reader.

use crate::{
    batch_body_refusal::{BatchBodyRefusal, BatchMembers},
    not_json_document::NotJsonDocument,
};
use andromeda_ngsi_ld_number::json_value::json_text::json_text;
use serde::de::{Deserialize, IgnoredAny};

/// Read `body` as the non-empty JSON array a batch operation requires,
/// holding `members`, each item read as a `T`.
///
/// # Errors
///
/// Returns the [`BatchBodyRefusal`] for a body that is not JSON, not an
/// array, or an empty array.
pub(crate) fn batch_items<'b, T: Deserialize<'b>>(body: &'b [u8], members: BatchMembers) -> Result<Vec<T>, BatchBodyRefusal> {
    let not_json = |source| BatchBodyRefusal::NotJson(NotJsonDocument(source));
    let text = json_text(body).map_err(not_json)?;
    if text.trim_ascii_start().as_bytes().first() != Some(&b'[') {
        sonic_rs::from_str::<IgnoredAny>(text).map_err(not_json)?;
        return Err(BatchBodyRefusal::NotAnArray { members });
    }
    let items: Vec<T> = sonic_rs::from_str(text).map_err(not_json)?;
    if items.is_empty() {
        return Err(BatchBodyRefusal::Empty { members });
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use crate::{
        batch_array::batch_items,
        batch_body_refusal::{BatchBodyRefusal, BatchMembers},
    };
    use sonic_rs::Value;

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
    /// of other bytes is no JSON document.
    #[test]
    fn a_body_that_is_no_utf8_is_no_json() {
        for body in [&b"[\"\xff\"]"[..], b"{\"a\":\"\xff\xfe\"}", b"[{\"id\":\"urn:a\",\"n\":\"\xff\xfe\"}]"] {
            assert!(matches!(batch_items::<Value>(body, BatchMembers::EntityIds), Err(BatchBodyRefusal::NotJson(_))));
        }
    }
}
