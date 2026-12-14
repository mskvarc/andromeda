//! The one walk over the body of an Entity batch operation.
//!
//! Clauses 5.6.7 to 5.6.9 and 5.6.20 take a non-empty JSON array of entities,
//! and clause 5.6.7.4 judges each one after the clause 5.5.4 validation of the
//! whole payload. The body is read once before any item is decoded, by the
//! walk a single body is admitted in: it counts the values of the whole body
//! against the request limit, holds its nesting to the reader's limit from
//! the root of the body, and reads each item as a body of its own, its
//! top-level members and an embedded `@context` included, with the first
//! refusal inside it kept for that item and located within it. A body over
//! the limit is therefore too large (clause 6.3.2) whatever its items hold,
//! unless its text stops being JSON before the limit is reached.
//!
//! Each item is a slice of the body, escapes and all, so a batch hands its
//! items on without copying them.

use crate::{
    batch_body_refusal::{BatchBodyRefusal, BatchMembers},
    body_text::{BodyText, NO_VALUE, TextAdmitted},
    json_value_budget::RequestJsonValueBudgetExceeded,
    not_json_document::NotJsonDocument,
    request_json_value_limit::RequestJsonValueLimit,
};
use andromeda_ngsi_ld_number::json_value::{
    text_admission::{ItemsTextRefusal, JsonTextRefusal, admit_json_items_within},
    text_observer::{ItemsObserver, JsonValueKind},
};
use serde::de::Error as DeserializeError;

/// What the one walk over an Entity batch body read of it.
#[derive(Debug, Default)]
pub(crate) struct BatchText<'t> {
    /// The kind of the body's root, once the walk reached it.
    root: Option<JsonValueKind>,
    /// The items of a root array, in document order.
    items: Vec<BatchTextItem<'t>>,
}

/// One item of an Entity batch body, as the walk over the body read it.
#[derive(Debug)]
pub(crate) struct BatchTextItem<'t> {
    /// The item as written, without the whitespace around it: a slice of the
    /// body.
    pub(crate) text: &'t str,
    /// What the walk read of the item's top level and below it.
    pub(crate) read: BodyText<'t>,
    /// The proof that the walk admitted the item's text, or the first refusal
    /// inside the item, located within it.
    pub(crate) admitted: Result<TextAdmitted, JsonTextRefusal>,
}

impl<'t> BatchText<'t> {
    /// Read `body` as the non-empty array of entities a batch operation
    /// takes, its values counted against `limit` when the stack published
    /// one, in one walk over it.
    ///
    /// # Errors
    ///
    /// Returns [`BatchBodyRefusal::TooManyValues`] for a body holding more
    /// values than `limit` admits, [`BatchBodyRefusal::NotJson`] with the
    /// reader's error for a body that is no JSON document or nests past the
    /// reader's limit, [`BatchBodyRefusal::NotAnArray`] for a root that is no
    /// array and [`BatchBodyRefusal::Empty`] for an array without items.
    pub(crate) fn read(body: &'t [u8], limit: Option<RequestJsonValueLimit>) -> Result<Vec<BatchTextItem<'t>>, BatchBodyRefusal> {
        let mut read = BatchText::default();
        admit_json_items_within(body, limit.map(RequestJsonValueLimit::limit), &mut read).map_err(|refusal| match refusal {
            ItemsTextRefusal::OverLimit(exceeded) => BatchBodyRefusal::TooManyValues(RequestJsonValueBudgetExceeded::from(exceeded.limit)),
            ItemsTextRefusal::Syntax(source) => BatchBodyRefusal::NotJson(NotJsonDocument(source)),
        })?;
        let members = BatchMembers::Entities;
        match read.root {
            Some(JsonValueKind::Array) if read.items.is_empty() => Err(BatchBodyRefusal::Empty { members }),
            Some(JsonValueKind::Array) => Ok(read.items),
            Some(JsonValueKind::Null | JsonValueKind::Boolean | JsonValueKind::Number | JsonValueKind::String | JsonValueKind::Object) => {
                Err(BatchBodyRefusal::NotAnArray { members })
            }
            None => Err(BatchBodyRefusal::NotJson(NotJsonDocument(sonic_rs::Error::custom(NO_VALUE)))),
        }
    }
}

impl<'t> ItemsObserver<'t> for BatchText<'t> {
    type Item = BodyText<'t>;

    fn root(&mut self, kind: JsonValueKind) {
        self.root = Some(kind);
    }

    fn item(&mut self) -> BodyText<'t> {
        BodyText::default()
    }

    fn closed(&mut self, read: BodyText<'t>, text: &'t str, outcome: Result<(), JsonTextRefusal>) {
        self.items.push(BatchTextItem {
            text,
            read,
            admitted: TextAdmitted::of_item(outcome),
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        batch_body_refusal::BatchBodyRefusal,
        batch_text::{BatchText, BatchTextItem},
        body_text::{BodyText, TextAdmitted, tests::TOP_LEVEL_TEXTS},
        request_json_value_limit::RequestJsonValueLimit,
    };
    use andromeda_ngsi_ld_number::json_value::{text_admission::JsonTextRefusal, value_census::JsonValueLimit};
    use std::num::NonZeroUsize;

    /// What one item reading holds.
    #[derive(Debug, PartialEq, Eq)]
    struct ItemReading {
        /// The item as written.
        text: String,
        /// Its top level.
        envelope: String,
        /// The location of the `@context` it embedded below its top level.
        embedded: Option<String>,
        /// Its refusal, rendered.
        admitted: Result<(), String>,
    }

    impl ItemReading {
        /// The reading `read` of the item `text`, which the admission gave
        /// `admitted`.
        fn of(text: &str, read: BodyText<'_>, admitted: Result<TextAdmitted, JsonTextRefusal>) -> ItemReading {
            let (envelope, embedded) = read.into_parts().expect("a read top level");
            ItemReading {
                text: text.to_owned(),
                envelope: format!("{envelope:?}"),
                embedded: embedded.map(|found| found.path.to_string()),
                admitted: admitted.map(|_| ()).map_err(|refused| refused.to_string()),
            }
        }
    }

    /// The readings of the items of `body`.
    fn items(body: &str) -> Vec<ItemReading> {
        BatchText::read(body.as_bytes(), None)
            .expect("an array of items")
            .into_iter()
            .map(|BatchTextItem { text, read, admitted }| ItemReading::of(text, read, admitted))
            .collect()
    }

    /// The reading a walk over `text` alone gives.
    fn alone(text: &str) -> ItemReading {
        let (read, admitted) = BodyText::admit_item(text.as_bytes());
        ItemReading::of(text, read, admitted)
    }

    /// Each item of a batch reads, at its top level and below it, as the item
    /// read alone does.
    #[test]
    fn each_item_reads_as_body_text_reads_it_alone() {
        let body = format!("[{}]", TOP_LEVEL_TEXTS.join(" ,\n "));
        pretty_assertions::assert_eq!(items(&body), TOP_LEVEL_TEXTS.map(alone));
    }

    /// Clause 5.5.7: an item's own top-level `@context` is no embedded one,
    /// and a deeper one is located from the item's own top level.
    #[test]
    fn the_embedded_context_of_each_item_is_located_within_it() {
        let found: Vec<Option<String>> = items(r#"[{"@context":"x"},{"@context":"x","n":{"@context":{}}}]"#)
            .into_iter()
            .map(|reading| reading.embedded)
            .collect();
        pretty_assertions::assert_eq!(found, [None, Some("/n".to_owned())]);
    }

    /// Each item is a slice of the body, escapes and all.
    #[test]
    fn every_item_is_a_slice_of_the_body() {
        // The reverse solidus of the unicode escape is a format argument, so no tool rewrites the escape into the character it names.
        let escaped = format!(r#""{}u00e9""#, '\\');
        let body = format!(r#"[{{"id":"a"}}, 7, null, {escaped}]"#);
        let read = BatchText::read(body.as_bytes(), None).expect("an array");
        pretty_assertions::assert_eq!(
            read.iter().map(|item| item.text).collect::<Vec<_>>(),
            [r#"{"id":"a"}"#, "7", "null", escaped.as_str()]
        );
        for item in read {
            let start = item.text.as_ptr() as usize - body.as_ptr() as usize;
            assert!(start + item.text.len() <= body.len(), "{}", item.text);
        }
    }

    /// A published limit of `values`.
    fn limit(values: usize) -> Option<RequestJsonValueLimit> {
        NonZeroUsize::new(values).map(|values| RequestJsonValueLimit::new(JsonValueLimit::new(values)))
    }

    /// RFC 8259 sections 2 and 8.1: a body that is no JSON text, UTF-8
    /// included, is no JSON document, and a JSON document that is no array of
    /// items is refused for what it is.
    #[test]
    fn a_body_that_is_no_non_empty_array_is_refused_for_what_it_is() {
        for body in [&b"[]"[..], b" [ ] "] {
            assert!(matches!(BatchText::read(body, None), Err(BatchBodyRefusal::Empty { .. })), "{body:?}");
        }
        for body in [&br#"{"a":[1e-16384]}"#[..], b"7", b"\"x\"", b"null", b" 1e400", b"-0"] {
            assert!(matches!(BatchText::read(body, None), Err(BatchBodyRefusal::NotAnArray { .. })), "{body:?}");
        }
        for body in [
            &b"[1,"[..],
            b"[1] x",
            b"{",
            b"",
            b"7 x",
            b"[\"\xff\"]",
            b"[{\"id\":\"urn:a\",\"n\":\"\xff\xfe\"}]",
        ] {
            assert!(matches!(BatchText::read(body, None), Err(BatchBodyRefusal::NotJson(_))), "{body:?}");
        }
        assert!(matches!(BatchText::read(b"[1,2,3]", limit(3)), Err(BatchBodyRefusal::TooManyValues(_))));
        assert!(BatchText::read(b"[1,2]", limit(3)).is_ok());
    }
}
