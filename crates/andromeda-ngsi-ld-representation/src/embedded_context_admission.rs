//! Finding a user `@context` embedded below the top level of an NGSI-LD
//! document.
//!
//! ETSI GS CIM 009 v1.9.1 clause 5.5.7 states that the user `@context` shall
//! not "be embedded into NGSI-LD Attributes, i.e. there cannot be parts of the
//! user @context other than at the top level of the NGSI-LD document", and that
//! "parts of user @context that are not following the two points above should
//! result in an error of type `BadRequestData`, because JSON-LD Scoped Contexts
//! and nested embedded @context could be used to modify terms defined in the
//! Core @context or to reshape NGSI-LD Elements during the expansion of terms".
//!
//! The rule holds for every NGSI-LD document a client sends (an Entity, a
//! Subscription, a Context Source Registration, a Query, an Entity Map or
//! Snapshot update), so it is decided once, on the request text, in the walk
//! that admits it, which builds nothing: the members of the root object, or of
//! each element of a root array (a batch, whose elements are each a document
//! with a top level of their own), may carry `@context`; any object deeper down
//! that carries one is the finding. Which operations refuse the finding is the
//! user `@context` admission's decision, not this module's.
//!
//! The one exemption is a native JSON literal. Clause 5.5.7 closes with "note
//! that the `JsonProperty` is designed to hold native JSON values which are by
//! definition not available for expansion and compaction via an @context.
//! Therefore, the given short-hand name is always used for accessing JSON keys
//! within a `JsonProperty` json element": the processor never expands inside
//! one, so a key spelled `@context` there is data.

use andromeda_ngsi_ld_number::json_value::{
    json_pointer::{JsonPointer, PathSegment},
    text_observer::{JsonValueKind, MemberValue, TextLocation, TextObserver},
};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use serde_json::value::RawValue;
use thiserror::Error;

/// The compacted members the NGSI-LD Core `@context` coerces to
/// `@type: "@json"`, whose content is a native JSON literal rather than
/// JSON-LD.
///
/// Clause 5.5.7 gives the Core `@context` absolute precedence and states that
/// it "is protected and cannot be overridden", so a user `@context` cannot
/// redefine one of these into a member the processor would traverse. What
/// stands under one of them is therefore data in every request, whatever
/// contexts it carries.
const NATIVE_JSON_MEMBERS: &[&str] = &[
    compact_properties::CONTEXT_SOURCE_EXTRAS,
    compact_properties::JSON,
    compact_properties::PREVIOUS_JSON,
    compact_properties::PROBLEM_DETAILS,
];

/// A user `@context` standing below the top level of an NGSI-LD document
/// (clause 5.5.7).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("an @context is embedded at {path}, but a user @context is admitted only at the top level of an NGSI-LD document")]
pub struct EmbeddedContext {
    /// Where the object that carries the embedded `@context` stands, from the
    /// document's top level down.
    pub path: JsonPointer,
}

/// Whether a member's content is a native JSON literal the JSON-LD processor
/// never expands (clause 5.5.7, closing note).
#[must_use]
pub fn is_native_json_member(member: &str) -> bool {
    NATIVE_JSON_MEMBERS.contains(&member)
}

/// Whether the object at `object` stands at a document's top level: the root,
/// or an element of a root array.
#[must_use]
pub fn at_document_top_level(object: TextLocation<'_, '_>) -> bool {
    let mut steps = object.segments();
    matches!((steps.next(), steps.next()), (None, _) | (Some(PathSegment::Index(_)), None))
}

/// The search for the first `@context` embedded below the top level of a
/// document, in document order, run in the walk that admits its text.
#[derive(Debug, Default)]
pub struct EmbeddedContextSearch {
    /// The first embedded `@context` met.
    found: Option<EmbeddedContext>,
}

impl EmbeddedContextSearch {
    /// Look at the member `name` of the object at `object`: a `@context` there
    /// is the finding unless the object stands at a document's top level or
    /// inside a native JSON literal, or an earlier finding stands.
    pub fn member(&mut self, object: TextLocation<'_, '_>, name: &str) {
        if name == keyword::CONTEXT && self.found.is_none() && !at_document_top_level(object) && !within_native_json(object) {
            self.found = Some(EmbeddedContext { path: object.pointer() });
        }
    }

    /// The first embedded `@context` the walk met.
    #[must_use]
    pub fn found(self) -> Option<EmbeddedContext> {
        self.found
    }
}

impl<'de> TextObserver<'de> for EmbeddedContextSearch {
    fn value(&mut self, _location: TextLocation<'_, 'de>, _kind: JsonValueKind) {}

    fn member(&mut self, object: TextLocation<'_, 'de>, name: &str) -> MemberValue {
        EmbeddedContextSearch::member(self, object, name);
        MemberValue::Walked
    }

    fn captured(&mut self, _object: TextLocation<'_, 'de>, _name: &str, _value: &'de RawValue) {}
}

/// Whether the object at `object` stands inside the value of a native JSON
/// member, at any depth.
fn within_native_json(object: TextLocation<'_, '_>) -> bool {
    object
        .segments()
        .any(|step| matches!(step, PathSegment::Member(name) if is_native_json_member(name)))
}

#[cfg(test)]
mod tests {
    use crate::embedded_context_admission::{EmbeddedContext, EmbeddedContextSearch};
    use andromeda_ngsi_ld_number::json_value::text_admission::{JsonTextRefusal, admit_observed_json_text};
    use serde_json::{Value, json};

    /// The first embedded `@context` the walk admitting `text` meets.
    fn search(text: &[u8]) -> Result<Option<EmbeddedContext>, JsonTextRefusal> {
        let mut search = EmbeddedContextSearch::default();
        admit_observed_json_text(text, &mut search)?;
        Ok(search.found())
    }

    /// Where the first embedded `@context` of `document` stands, if any.
    fn finding(document: &Value) -> Option<String> {
        search(document.to_string().as_bytes())
            .expect("an admitted text")
            .map(|found| found.path.to_string())
    }

    #[test]
    fn a_context_at_the_root_object_is_admitted() {
        assert_eq!(finding(&json!({"@context": {"a": "https://example.org/a"}, "id": "urn:ngsi-ld:T:1"})), None);
    }

    #[test]
    fn a_context_embedded_in_an_entity_is_found_where_it_stands() {
        for (document, path) in [
            (json!({"speed": {"type": "Property", "value": 1, "@context": {}}}), "/speed"),
            (
                json!({"speed": {"type": "Property", "value": 1, "accuracy": {"type": "Property", "value": 0.1, "@context": {}}}}),
                "/speed/accuracy",
            ),
            (json!({"speed": {"type": "Property", "value": {"@context": {}, "n": 1}}}), "/speed/value"),
            (
                json!({"location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2], "@context": {}}}}),
                "/location/value",
            ),
            (
                json!({"label": {"type": "LanguageProperty", "languageMap": {"en": "a", "@context": {}}}}),
                "/label/languageMap",
            ),
            (
                json!({"speed": [{"type": "Property", "value": 1}, {"type": "Property", "value": 2, "@context": {}}]}),
                "/speed/1",
            ),
        ] {
            assert_eq!(finding(&document).as_deref(), Some(path), "{document}");
        }
    }

    /// The elements of a root array are each a document with a top level of
    /// their own.
    #[test]
    fn a_batch_element_carries_its_own_context_and_a_nested_one_is_found() {
        let batch = json!([
            {"@context": "https://example.org/a", "id": "urn:ngsi-ld:T:1"},
            {"@context": "https://example.org/a", "id": "urn:ngsi-ld:T:2", "speed": {"type": "Property", "value": 1, "@context": {}}}
        ]);
        assert_eq!(finding(&batch).as_deref(), Some("/1/speed"));
    }

    #[test]
    fn a_context_embedded_in_a_subscription_or_registration_is_found() {
        assert_eq!(
            finding(&json!({"type": "Subscription", "entities": [{"type": "Device", "@context": {"Device": "https://example.org/Device"}}]})).as_deref(),
            Some("/entities/0")
        );
        assert_eq!(
            finding(&json!({"type": "ContextSourceRegistration", "information": [{"entities": [{"type": "Device", "@context": {}}]}]})).as_deref(),
            Some("/information/0/entities/0")
        );
    }

    /// Clause 5.5.7, closing note: native JSON is data at any depth.
    #[test]
    fn a_context_key_inside_native_json_is_data() {
        for member in ["json", "previousJson", "contextSourceExtras", "problemDetails"] {
            let document = json!({"config": {"type": "JsonProperty", member: {"deep": {"@context": "https://example.org/x"}}}});
            assert_eq!(finding(&document), None, "{member}");
        }
        assert_eq!(
            finding(&json!({"speed": {"type": "Property", "value": {"json": {"@context": {}}}}})),
            None,
            "a json member inside a value is native JSON"
        );
    }

    /// An arbitrary-precision number reaches the walk as the reader's own
    /// object, which is no object of the document.
    #[test]
    fn an_arbitrary_precision_number_is_not_an_object() {
        let text = br#"{"speed": {"type": "Property", "value": 0.100000000000000005, "n": [18446744073709551616]}}"#;
        assert_eq!(search(text).expect("an admitted text"), None);
    }

    #[test]
    fn a_payload_that_is_no_object_has_no_finding() {
        for document in [json!(null), json!(7), json!("text"), json!(["urn:ngsi-ld:T:1"])] {
            assert_eq!(finding(&document), None, "{document}");
        }
    }

    #[test]
    fn the_first_finding_in_document_order_wins() {
        let document = json!({"a": {"type": "Property", "value": 1, "@context": {}}, "b": {"type": "Property", "value": 1, "@context": {}}});
        assert_eq!(finding(&document).as_deref(), Some("/a"));
    }

    #[test]
    fn a_text_that_is_not_json_is_refused() {
        assert!(matches!(search(b"[1,"), Err(JsonTextRefusal::Syntax(_))));
    }
}
