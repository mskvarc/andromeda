//! What the walk admitting a request body's text learns of it before it is
//! decoded.
//!
//! A body is read once before its typed decode: the walk that admits its text
//! (its values counted against the request limit, its numbers, strings and
//! member names checked) also captures the members at its top level the
//! clause 6.3.5 and 5.5.4 rules ask about, as written, and looks for a user
//! `@context` embedded below it (clause 5.5.7). The captured members are read
//! into the [`BodyEnvelope`] once the walk has admitted the text, so a
//! `@context` the admission refuses is refused for what it holds before it is
//! read as a literal. Each item of a batch body is read so too, by a reading
//! of its own in the one walk over the batch, which hands over the proof of
//! each item it admitted.

use crate::{
    body_envelope::{BodyEnvelope, ObjectEnvelope},
    request_json_value_limit::RequestJsonValueLimit,
    top_level_member::{IdMember, TopLevelMember},
};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_ngsi_ld_number::json_value::{
    json_pointer::PathSegment,
    text_admission::{JsonTextRefusal, LimitedTextRefusal, admit_json_text_within, admit_observed_json_text},
    text_observer::{JsonValueKind, MemberValue, TextLocation, TextObserver},
};
use andromeda_ngsi_ld_representation::{
    compact_node::context_reading::ContextReading,
    embedded_context_admission::{EmbeddedContext, EmbeddedContextSearch, at_document_top_level},
};
use serde::de::Error as DeserializeError;

/// The walk reached no value: a text the admission refuses for its syntax.
pub(crate) const NO_VALUE: &str = "the request body holds no JSON value";

/// The members at the top of one object of a body, as written.
#[derive(Debug, Default)]
struct WrittenMembers<'t> {
    /// The `@context` member, the text of its value.
    context: Option<&'t str>,
    /// The `id` member, spelled `id` or `@id`, the text of its value.
    id: Option<&'t str>,
}

impl WrittenMembers<'_> {
    /// The members read as the rules ask about them.
    ///
    /// # Errors
    ///
    /// Returns the reader's failure for a `@context` that is no admissible
    /// literal, which a text the admission accepted never holds.
    fn read(self) -> Result<ObjectEnvelope, sonic_rs::Error> {
        let context = self
            .context
            .map(|written| JsonLiteral::admit_raw(JsonPiece::new(written)).map_err(sonic_rs::Error::custom))
            .transpose()?;
        let id = self.id.and_then(|written| IdMember::written(JsonPiece::new(written)).0);
        Ok(ObjectEnvelope::new(context, id))
    }
}

/// What a body holds at its top level, as written.
#[derive(Debug)]
enum WrittenTopLevel<'t> {
    /// An object, and its members the rules ask about.
    Object(WrittenMembers<'t>),
    /// An array, and for each item that is an object, its members the rules
    /// ask about.
    Array(Vec<Option<WrittenMembers<'t>>>),
    /// `null`.
    Null,
    /// A string, a number or a boolean.
    Scalar,
}

impl WrittenTopLevel<'_> {
    /// The top level of a body whose root is a value of `kind`.
    fn of(kind: JsonValueKind) -> WrittenTopLevel<'static> {
        match kind {
            JsonValueKind::Object => WrittenTopLevel::Object(WrittenMembers::default()),
            JsonValueKind::Array => WrittenTopLevel::Array(Vec::new()),
            JsonValueKind::Null => WrittenTopLevel::Null,
            JsonValueKind::Boolean | JsonValueKind::Number | JsonValueKind::String => WrittenTopLevel::Scalar,
        }
    }
}

/// The walk over a text accepted it: handed out only by the walks of
/// [`BodyText`] and of the batch whose items they read, and taken by the
/// payload that holds the text.
#[derive(Debug)]
pub(crate) struct TextAdmitted {
    /// Keeps the proof from being made anywhere but here.
    _accepted: (),
}

impl TextAdmitted {
    /// The proof of a batch item, from the `outcome` the walk over its batch
    /// told of it.
    ///
    /// # Errors
    ///
    /// Returns the first refusal inside the item, which the walk located
    /// within it.
    pub(crate) fn of_item(outcome: Result<(), JsonTextRefusal>) -> Result<TextAdmitted, JsonTextRefusal> {
        outcome.map(|()| TextAdmitted { _accepted: () })
    }
}

/// What one walk over a body's text learned of it.
#[derive(Debug, Default)]
pub(crate) struct BodyText<'t> {
    /// The body's top level, once the walk reached its root.
    top_level: Option<WrittenTopLevel<'t>>,
    /// The search for a `@context` embedded below the top level.
    embedded: EmbeddedContextSearch,
}

impl<'t> BodyText<'t> {
    /// Admit the body `text`, its values counted against `limit` when the
    /// stack published one, and read what the body rules ask of it in the same
    /// pass.
    pub(crate) fn admit(text: &'t [u8], limit: Option<RequestJsonValueLimit>) -> (BodyText<'t>, Result<TextAdmitted, LimitedTextRefusal>) {
        let mut read = BodyText::default();
        let admitted = match limit {
            Some(limit) => admit_json_text_within(text, limit.limit(), &mut read),
            None => admit_observed_json_text(text, &mut read).map_err(LimitedTextRefusal::Refused),
        };
        (read, admitted.map(|()| TextAdmitted { _accepted: () }))
    }

    /// Admit `text` as one document read alone, as [`BodyText::admit`] reads
    /// a body, its values not counted.
    pub(crate) fn admit_item(text: &'t [u8]) -> (BodyText<'t>, Result<TextAdmitted, JsonTextRefusal>) {
        let mut read = BodyText::default();
        let admitted = admit_observed_json_text(text, &mut read);
        (read, admitted.map(|()| TextAdmitted { _accepted: () }))
    }

    /// The body's top level and the first `@context` embedded below it.
    ///
    /// # Errors
    ///
    /// Returns the reader's failure for a text whose root the walk never
    /// reached, or whose top-level `@context` is no admissible literal, which
    /// a text the admission accepted never is.
    pub(crate) fn into_parts(self) -> Result<(BodyEnvelope, Option<EmbeddedContext>), sonic_rs::Error> {
        let envelope = match self.top_level.ok_or_else(|| sonic_rs::Error::custom(NO_VALUE))? {
            WrittenTopLevel::Object(members) => BodyEnvelope::Object(members.read()?),
            WrittenTopLevel::Array(items) => BodyEnvelope::Array(
                items
                    .into_iter()
                    .map(|item| item.map(WrittenMembers::read).transpose())
                    .collect::<Result<_, _>>()?,
            ),
            WrittenTopLevel::Null => BodyEnvelope::Null,
            WrittenTopLevel::Scalar => BodyEnvelope::Scalar,
        };
        Ok((envelope, self.embedded.found()))
    }

    /// The members of the object at the top of a document at `object`, the
    /// root or an item of a root array.
    fn members_at(&mut self, object: TextLocation<'_, '_>) -> Option<&mut WrittenMembers<'t>> {
        let mut steps = object.segments();
        match (self.top_level.as_mut()?, steps.next(), steps.next()) {
            (WrittenTopLevel::Object(members), None, _) => Some(members),
            (WrittenTopLevel::Array(items), Some(PathSegment::Index(_)), None) => items.last_mut()?.as_mut(),
            (WrittenTopLevel::Object(_) | WrittenTopLevel::Array(_) | WrittenTopLevel::Null | WrittenTopLevel::Scalar, _, _) => None,
        }
    }
}

impl<'t> TextObserver<'t> for BodyText<'t> {
    fn value(&mut self, location: TextLocation<'_, 't>, kind: JsonValueKind) {
        let mut steps = location.segments();
        match (steps.next(), steps.next(), self.top_level.as_mut()) {
            (None, _, _) => self.top_level = Some(WrittenTopLevel::of(kind)),
            (Some(PathSegment::Index(_)), None, Some(WrittenTopLevel::Array(items))) => {
                items.push((kind == JsonValueKind::Object).then(WrittenMembers::default));
            }
            (Some(PathSegment::Index(_) | PathSegment::Member(_)), _, _) => {}
        }
    }

    fn member(&mut self, object: TextLocation<'_, 't>, name: &str) -> MemberValue {
        self.embedded.member(object, name);
        if !at_document_top_level(object) {
            return MemberValue::Walked;
        }
        match TopLevelMember::of(name, ContextReading::keyword_spellings()) {
            TopLevelMember::Context | TopLevelMember::Id => MemberValue::Captured,
            TopLevelMember::Other => MemberValue::Walked,
        }
    }

    fn captured(&mut self, object: TextLocation<'_, 't>, name: &str, value: &'t str) {
        let Some(members) = self.members_at(object) else {
            return;
        };
        // A member written twice counts as written last, as a parsed tree keeps
        // it; the admission refuses the text for the repeat in any case.
        match TopLevelMember::of(name, ContextReading::keyword_spellings()) {
            TopLevelMember::Context => members.context = Some(value),
            TopLevelMember::Id => members.id = Some(value),
            TopLevelMember::Other => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::{body_envelope::BodyEnvelope, body_text::BodyText};
    use andromeda_ngsi_ld_number::json_value::text_admission::{JsonTextRefusal, LimitedTextRefusal};
    use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;

    /// Bodies of every shape a top level can take, with and without the
    /// members the body rules ask about.
    pub(crate) const TOP_LEVEL_TEXTS: [&str; 14] = [
        r#"{"id":"urn:ngsi-ld:T:1","n":{"value":[1,2,3]},"@context":["https://example.org/a"]}"#,
        r#"{"@id":"urn:ngsi-ld:T:1","@context":"x"}"#,
        r#"{"id":5,"@context":"x"}"#,
        r#"{"id":{"a":[1,{"b":null}]},"@context":"x"}"#,
        r#"{"eid":"urn:ngsi-ld:T:1","@context":{"eid":"@id"}}"#,
        r#"[{"@context":"https://example.org/a","id":"urn:ngsi-ld:T:1"},{"@context":"https://example.org/b"},7,null,{}]"#,
        r#"{"@context":[null,{},"x"]}"#,
        r#"{"@context":42}"#,
        "[]",
        "null",
        "\"text\"",
        "0.5",
        r#"{"$number":"5"}"#,
        "{}",
    ];

    /// The envelope one walk reads of `text`, and the location of the first
    /// embedded `@context`.
    fn walked(text: &str) -> (BodyEnvelope, Option<String>) {
        let (read, admitted) = BodyText::admit(text.as_bytes(), None);
        admitted.expect("an admitted text");
        let (envelope, embedded) = read.into_parts().expect("a read top level");
        (envelope, embedded.map(|found| found.path.to_string()))
    }

    /// The walk reads the top level exactly as the envelope's own scan does.
    #[test]
    fn the_walk_reads_the_top_level_as_the_envelope_scan_does() {
        for text in TOP_LEVEL_TEXTS {
            let scanned = BodyEnvelope::read_under(text, ContextReading::keyword_spellings()).expect("valid JSON");
            pretty_assertions::assert_eq!(format!("{:?}", walked(text).0), format!("{scanned:?}"), "{text}");
        }
    }

    /// Clause 5.5.7: the walk finds the embedded `@context` the body carries,
    /// below the top level of the body or of each item of a root array.
    #[test]
    fn the_walk_finds_the_first_embedded_context() {
        for (text, found) in [
            (r#"{"@context":"x","speed":{"type":"Property","value":1,"@context":{}}}"#, Some("/speed")),
            (r#"{"@context":{"t":{"@id":"https://example.org/t","@context":{}}}}"#, Some("/@context/t")),
            (r#"[{"@context":"x"},{"@context":"x","n":{"@context":{}}}]"#, Some("/1/n")),
            (r#"{"c":{"type":"JsonProperty","json":{"@context":{}}}}"#, None),
            (r#"{"@context":"x","id":"urn:ngsi-ld:T:1"}"#, None),
        ] {
            pretty_assertions::assert_eq!(walked(text).1.as_deref(), found, "{text}");
        }
    }

    /// A refusal the walk records leaves the top level read whole, so a batch
    /// item refused for its text still names the `id` it carries.
    #[test]
    fn a_refused_text_still_reads_its_top_level() {
        let (read, admitted) = BodyText::admit_item(br#"{"n":{"value":"\u0000"},"id":"urn:ngsi-ld:T:1"}"#);
        assert!(matches!(admitted, Err(JsonTextRefusal::Unholdable { .. })), "{admitted:?}");
        let (envelope, _) = read.into_parts().expect("a read top level");
        assert!(
            matches!(&envelope, BodyEnvelope::Object(object) if object.id() == Some("urn:ngsi-ld:T:1")),
            "{envelope:?}"
        );
    }

    /// A text that is no JSON value leaves nothing to read.
    #[test]
    fn a_text_that_is_no_json_reads_no_top_level() {
        let (read, admitted) = BodyText::admit(b"", None);
        assert!(matches!(admitted, Err(LimitedTextRefusal::Refused(JsonTextRefusal::Syntax(_)))));
        assert!(read.into_parts().is_err());
    }
}
