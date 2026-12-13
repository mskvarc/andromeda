//! What a request body holds at its top level, read without building the
//! body.
//!
//! The clause 6.3.5 rules on a body's `@context` (an `application/json`
//! body must not carry one, an `application/ld+json` body must) and the
//! clause 5.5.4 rules on its shape are decided on the members at the top of
//! the body alone. They are read from the text straight away, every other
//! member skipped unread, so a body carrying a geometry of a million positions
//! is never built into a JSON tree to find out whether it names a context. No
//! JSON tree is built at all: the envelope is the minimal typed reading the
//! extractors need (an empty array, the presence, shape and value of the
//! `@context`, and a string `id`). Before a context is admitted the `id` is
//! found under the clause 4.4 keyword spellings, by the walk that admits the
//! text ([`crate::body_text`]); once one is, under the terms it defines for
//! `id`, by a scan of its own.

use crate::top_level_member::{IdMember, TopLevelMember, TopLevelMemberSeed};
use andromeda_json_literal::{
    JsonLiteral,
    piece::{JsonKind, JsonPiece},
};
use andromeda_ngsi_ld_number::json_value::reader_tokens::deserialize_raw_value;
use andromeda_ngsi_ld_representation::{aliased_deserializer::contained_members::ContainedMembers, compact_node::context_reading::ContextReading};
use serde::de::{DeserializeSeed, Deserializer, Error as DeserializeError, IgnoredAny, MapAccess, SeqAccess, Visitor};
use sonic_rs::Deserializer as JsonReader;
use std::fmt;
use thiserror::Error;

/// Why the `@context` of an `application/ld+json` body cannot be read.
#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum BodyContextError {
    /// Clause 6.3.5: an `application/ld+json` body names its context in its
    /// `@context` member, and this one has none.
    #[error("application/ld+json body must contain @context")]
    Missing,
    /// JSON-LD applies a top-level node's `@context` to that node alone, so the
    /// members of an array body read as one request must name one and the same
    /// context; a batch operation, whose items are separate entities, is read
    /// item by item instead.
    #[error("every member of an application/ld+json array body must carry the same @context")]
    Divergent,
}

/// The top-level members of a JSON object the request rules ask about.
#[derive(Debug, Default)]
pub(crate) struct ObjectEnvelope {
    /// The `@context` member, as written.
    context: Option<JsonLiteral>,
    /// The `id` member, when it is a string.
    id: Option<String>,
}

impl ObjectEnvelope {
    /// The members the rules ask about, `context` and `id` as read.
    pub(crate) const fn new(context: Option<JsonLiteral>, id: Option<String>) -> ObjectEnvelope {
        ObjectEnvelope { context, id }
    }

    /// The `@context` member, as written.
    pub(crate) const fn context(&self) -> Option<&JsonLiteral> {
        self.context.as_ref()
    }

    /// Take the `@context` member, as written.
    pub(crate) fn into_context(self) -> Option<JsonLiteral> {
        self.context
    }

    /// The `id` member, when it is a string.
    pub(crate) fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

/// What a request body is at its top level.
#[derive(Debug)]
pub(crate) enum BodyEnvelope {
    /// An object, and the members of it the rules ask about.
    Object(ObjectEnvelope),
    /// An array, and for each item that is an object, the members of it the
    /// rules ask about.
    Array(Vec<Option<ObjectEnvelope>>),
    /// `null`.
    Null,
    /// A string, a number or a boolean.
    Scalar,
}

impl BodyEnvelope {
    /// Read the top level of the JSON text `text`.
    ///
    /// # Errors
    ///
    /// Returns the streaming reader's failure for a text that is not one JSON
    /// value, trailing content included.
    pub(crate) fn read(text: &str) -> Result<BodyEnvelope, sonic_rs::Error> {
        BodyEnvelope::read_under(text, ContextReading::keyword_spellings())
    }

    /// Read the top level of the JSON text `text`, finding the `id` of an
    /// object under every term `reading` reads as `id`, wherever its
    /// containers put it.
    ///
    /// # Errors
    ///
    /// As [`BodyEnvelope::read`].
    pub(crate) fn read_under(text: &str, reading: ContextReading<'_>) -> Result<BodyEnvelope, sonic_rs::Error> {
        // A scalar is only validated: its first byte names it, and a number
        // read as a double would refuse one spelled past the double range.
        let scalar = match text.trim_ascii_start().as_bytes().first() {
            Some(b'{' | b'[') => None,
            Some(b'n') => Some(BodyEnvelope::Null),
            Some(_) | None => Some(BodyEnvelope::Scalar),
        };
        if let Some(scalar) = scalar {
            sonic_rs::from_str::<IgnoredAny>(text)?;
            return Ok(scalar);
        }
        let mut reader = JsonReader::from_str(text);
        let envelope = EnvelopeSeed(reading).deserialize(&mut reader)?;
        reader.end()?;
        Ok(envelope)
    }

    /// Whether the body is an array without items.
    pub(crate) const fn is_empty_array(&self) -> bool {
        matches!(self, BodyEnvelope::Array(items) if items.is_empty())
    }

    /// Whether the body, or one of its items, carries a top-level `@context`.
    pub(crate) fn has_context(&self) -> bool {
        self.contexts().next().is_some()
    }

    /// Whether every top-level `@context` the body carries has one of the
    /// shapes JSON-LD 1.1 section 3.1 gives it: an IRI string, a context
    /// definition object, or an array of those (and `null`, which resets).
    /// Clause 5.5.4: any other shape is data that is not syntactically correct
    /// according to the API data type definitions.
    pub(crate) fn contexts_are_well_formed(&self) -> bool {
        let is_entry = |kind: JsonKind| matches!(kind, JsonKind::Null | JsonKind::String | JsonKind::Object);
        self.contexts().all(|context| match context.piece().kind() {
            JsonKind::Null | JsonKind::String | JsonKind::Object => true,
            JsonKind::Array => context.piece().elements().unwrap_or_default().into_iter().all(|item| is_entry(item.kind())),
            JsonKind::Boolean | JsonKind::Number => false,
        })
    }

    /// The `@context` an `application/ld+json` body names, as written.
    ///
    /// An object names its own; an array names the one every member carries.
    ///
    /// # Errors
    ///
    /// Returns [`BodyContextError::Missing`] for a body naming none and
    /// [`BodyContextError::Divergent`] for an array whose members name
    /// different ones.
    pub(crate) fn into_body_context(self) -> Result<JsonLiteral, BodyContextError> {
        match self {
            BodyEnvelope::Object(object) => object.into_context().ok_or(BodyContextError::Missing),
            BodyEnvelope::Array(items) => {
                let mut contexts = items.into_iter().map(|item| item.and_then(ObjectEnvelope::into_context));
                let first = contexts.next().flatten().ok_or(BodyContextError::Missing)?;
                if contexts.all(|context| context.as_ref() == Some(&first)) {
                    Ok(first)
                } else {
                    Err(BodyContextError::Divergent)
                }
            }
            BodyEnvelope::Null | BodyEnvelope::Scalar => Err(BodyContextError::Missing),
        }
    }

    /// Every top-level `@context` the body carries.
    fn contexts(&self) -> impl Iterator<Item = &JsonLiteral> {
        let (own, items) = match self {
            BodyEnvelope::Object(object) => (object.context(), &[][..]),
            BodyEnvelope::Array(items) => (None, items.as_slice()),
            BodyEnvelope::Null | BodyEnvelope::Scalar => (None, &[][..]),
        };
        own.into_iter().chain(items.iter().flatten().filter_map(ObjectEnvelope::context))
    }
}

/// Reads the top level of a body, finding an `id` under the terms its reading
/// holds.
#[derive(Clone, Copy, Debug)]
struct EnvelopeSeed<'a>(ContextReading<'a>);

impl<'de> DeserializeSeed<'de> for EnvelopeSeed<'_> {
    type Value = BodyEnvelope;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<BodyEnvelope, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for EnvelopeSeed<'_> {
    type Value = BodyEnvelope;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E: DeserializeError>(self, _value: bool) -> Result<BodyEnvelope, E> {
        Ok(BodyEnvelope::Scalar)
    }

    fn visit_i64<E: DeserializeError>(self, _value: i64) -> Result<BodyEnvelope, E> {
        Ok(BodyEnvelope::Scalar)
    }

    fn visit_u64<E: DeserializeError>(self, _value: u64) -> Result<BodyEnvelope, E> {
        Ok(BodyEnvelope::Scalar)
    }

    fn visit_f64<E: DeserializeError>(self, _value: f64) -> Result<BodyEnvelope, E> {
        Ok(BodyEnvelope::Scalar)
    }

    fn visit_str<E: DeserializeError>(self, _value: &str) -> Result<BodyEnvelope, E> {
        Ok(BodyEnvelope::Scalar)
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<BodyEnvelope, E> {
        Ok(BodyEnvelope::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<BodyEnvelope, A::Error> {
        let mut read = Vec::new();
        while let Some(item) = items.next_element_seed(ItemSeed(self.0))? {
            read.push(item);
        }
        Ok(BodyEnvelope::Array(read))
    }

    fn visit_map<A: MapAccess<'de>>(self, members: A) -> Result<BodyEnvelope, A::Error> {
        read_object(members, self.0).map(BodyEnvelope::Object)
    }
}

/// Reads one item of an array body: the members the rules ask about when it
/// is an object, nothing otherwise. The item is taken as written and told
/// apart by its first character, so a scalar is only validated and a number
/// spelled past the double range is valid JSON like any other.
#[derive(Clone, Copy, Debug)]
struct ItemSeed<'a>(ContextReading<'a>);

impl<'de> DeserializeSeed<'de> for ItemSeed<'_> {
    type Value = Option<ObjectEnvelope>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<ObjectEnvelope>, D::Error> {
        deserialize_raw_value(deserializer, self)
    }
}

impl Visitor<'_> for ItemSeed<'_> {
    type Value = Option<ObjectEnvelope>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value as written")
    }

    fn visit_str<E: DeserializeError>(self, written: &str) -> Result<Option<ObjectEnvelope>, E> {
        match JsonPiece::new(written).kind() {
            // Only an object item is read for its members: the items of an
            // array item are asked about by no rule, and reading them would
            // nest one reader in another for every level of the array.
            JsonKind::Object => match BodyEnvelope::read_under(written, self.0).map_err(E::custom)? {
                BodyEnvelope::Object(object) => Ok(Some(object)),
                BodyEnvelope::Array(_) | BodyEnvelope::Null | BodyEnvelope::Scalar => Ok(None),
            },
            JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Array => Ok(None),
        }
    }
}

/// Read the members of an object the rules ask about, the `id` under every
/// term `reading` reads as `id`, every other member skipped unread; a member
/// written twice counts as written last, as a parsed tree keeps it.
fn read_object<'de, A: MapAccess<'de>>(members: A, reading: ContextReading<'_>) -> Result<ObjectEnvelope, A::Error> {
    match reading.undone_containers() {
        None => read_members(members, reading),
        Some(_) => read_members(ContainedMembers::new(members, reading), reading),
    }
}

/// Read the `members` of an object as [`read_object`] does.
fn read_members<'de, A: MapAccess<'de>>(mut members: A, reading: ContextReading<'_>) -> Result<ObjectEnvelope, A::Error> {
    let mut envelope = ObjectEnvelope::default();
    while let Some(member) = members.next_key_seed(TopLevelMemberSeed(reading))? {
        match member {
            TopLevelMember::Context => envelope.context = Some(members.next_value()?),
            TopLevelMember::Id => envelope.id = members.next_value::<IdMember>()?.0,
            TopLevelMember::Other => {
                members.next_value::<IgnoredAny>()?;
            }
        }
    }
    Ok(envelope)
}

#[cfg(test)]
mod tests {
    use crate::body_envelope::{BodyContextError, BodyEnvelope, ObjectEnvelope};
    use andromeda_json_literal::JsonLiteral;
    use andromeda_ngsi_ld_representation::{
        compact_node::context_reading::ContextReading,
        container_terms::{ContainerTerms, TermContainer},
        core_term_aliases::CoreTermAliases,
    };
    use sonic_rs::json;
    use std::fmt::Write;

    fn literal(value: &sonic_rs::Value) -> JsonLiteral {
        JsonLiteral::admit(&value.to_string()).expect("an admissible context")
    }

    fn envelope(text: &str) -> BodyEnvelope {
        BodyEnvelope::read(text).expect("valid JSON")
    }

    #[test]
    fn an_object_names_its_own_context_and_id() {
        let read = envelope(r#"{"id":"urn:ngsi-ld:T:1","n":{"value":[1,2,3]},"@context":["https://example.org/a"]}"#);
        assert!(read.has_context());
        let BodyEnvelope::Object(object) = &read else {
            panic!("an object");
        };
        pretty_assertions::assert_eq!(object.id(), Some("urn:ngsi-ld:T:1"));
        pretty_assertions::assert_eq!(read.into_body_context(), Ok(literal(&json!(["https://example.org/a"]))));
    }

    /// Clause 4.4: an item spelling its `id` as `@id` names it all the same.
    #[test]
    fn a_batch_item_id_spelled_at_id_is_read_as_its_id() {
        let read = envelope(r#"{"@id":"urn:ngsi-ld:T:1","@context":"x"}"#);
        let BodyEnvelope::Object(object) = &read else {
            panic!("an object");
        };
        pretty_assertions::assert_eq!(object.id(), Some("urn:ngsi-ld:T:1"));
    }

    /// Clause 4.4 and JSON-LD 1.1 section 4.1.3: a term the context defines
    /// for `@id` names the `id`, which the keyword spellings alone do not find.
    #[test]
    fn an_id_written_under_a_context_alias_is_found_only_under_that_alias() {
        let text = r#"{"eid":"urn:ngsi-ld:T:1","@context":{"eid":"@id"}}"#;
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("eid", "id");
        for (read, expected) in [
            (BodyEnvelope::read(text), None),
            (
                BodyEnvelope::read_under(text, ContextReading::new(&aliases, &ContainerTerms::none())),
                Some("urn:ngsi-ld:T:1"),
            ),
        ] {
            let BodyEnvelope::Object(object) = read.expect("valid JSON") else {
                panic!("an object");
            };
            pretty_assertions::assert_eq!(object.id(), expected);
            assert!(object.context().is_some());
        }
    }

    /// Clause 5.5.7 and JSON-LD 1.1 section 4.6: the members under an alias of
    /// `@nest` belong to the object holding it, `id` among them.
    #[test]
    fn an_id_written_under_a_nest_alias_is_found_as_the_id_of_the_object() {
        let text = r#"{"n":{"id":"urn:ngsi-ld:T:1"},"@context":{"n":"@nest"}}"#;
        let mut containers = ContainerTerms::none();
        containers.contain("n", TermContainer::Nest);
        let aliases = CoreTermAliases::keyword_spellings();
        for (read, expected) in [
            (BodyEnvelope::read(text), None),
            (
                BodyEnvelope::read_under(text, ContextReading::new(aliases, &containers)),
                Some("urn:ngsi-ld:T:1"),
            ),
        ] {
            let BodyEnvelope::Object(object) = read.expect("valid JSON") else {
                panic!("an object");
            };
            pretty_assertions::assert_eq!(object.id(), expected);
            assert!(object.context().is_some());
        }
    }

    #[test]
    fn an_id_that_is_no_string_is_read_to_its_end_and_is_no_identifier() {
        for text in [
            r#"{"id":5,"@context":"x"}"#,
            r#"{"id":{"a":[1,{"b":null}]},"@context":"x"}"#,
            r#"{"id":[1,2],"@context":"x"}"#,
            r#"{"id":null,"@context":"x"}"#,
        ] {
            let read = envelope(text);
            let BodyEnvelope::Object(object) = &read else {
                panic!("an object: {text}");
            };
            pretty_assertions::assert_eq!(object.id(), None, "{text}");
            assert!(read.has_context(), "{text}");
        }
    }

    #[test]
    fn an_array_names_the_context_every_member_carries() {
        let shared = envelope(r#"[{"@context":"https://example.org/a"},{"@context":"https://example.org/a"}]"#);
        pretty_assertions::assert_eq!(shared.into_body_context(), Ok(literal(&json!("https://example.org/a"))));
        let divergent = envelope(r#"[{"@context":"https://example.org/a"},{"@context":"https://example.org/b"}]"#);
        pretty_assertions::assert_eq!(divergent.into_body_context(), Err(BodyContextError::Divergent));
        let partial = envelope(r#"[{"@context":"https://example.org/a"},7]"#);
        pretty_assertions::assert_eq!(partial.into_body_context(), Err(BodyContextError::Divergent));
        let missing = envelope(r#"[7,{"@context":"https://example.org/a"}]"#);
        pretty_assertions::assert_eq!(missing.into_body_context(), Err(BodyContextError::Missing));
    }

    #[test]
    fn a_context_of_the_wrong_shape_is_not_well_formed() {
        for text in [
            r#"{"@context":42}"#,
            r#"{"@context":true}"#,
            r#"{"@context":[1,"https://example.org/ctx"]}"#,
            r#"[{"@context":7}]"#,
        ] {
            assert!(!envelope(text).contexts_are_well_formed(), "{text}");
        }
        for text in [r#"{"@context":null}"#, r#"{"@context":[null,{},"x"]}"#, "{}", "[1]"] {
            assert!(envelope(text).contexts_are_well_formed(), "{text}");
        }
    }

    /// RFC 8259 section 6 sets no range on a number, so an item or an `id`
    /// spelled past the double range is valid JSON, and the body is read.
    #[test]
    fn a_number_past_the_double_range_is_read_as_any_other_value() {
        for text in ["[1e400]", "[-1e400,[1e400],{\"n\":1e400}]", r#"{"id":1e400,"@context":"x","n":[1e400]}"#] {
            let read = envelope(text);
            assert!(read.contexts_are_well_formed(), "{text}");
        }
        let read = envelope(r#"[{"id":"urn:ngsi-ld:T:1","@context":"https://example.org/a"},1e400,{"id":1e400}]"#);
        let BodyEnvelope::Array(items) = &read else {
            panic!("an array");
        };
        let ids: Vec<Option<Option<&str>>> = items.iter().map(|item| item.as_ref().map(ObjectEnvelope::id)).collect();
        pretty_assertions::assert_eq!(ids, [Some(Some("urn:ngsi-ld:T:1")), None, Some(None)]);
        pretty_assertions::assert_eq!(read.into_body_context(), Err(BodyContextError::Divergent));
    }

    #[test]
    fn the_last_context_written_is_the_one_read() {
        pretty_assertions::assert_eq!(envelope(r#"{"@context":"a","@context":"b"}"#).into_body_context(), Ok(literal(&json!("b"))));
    }

    #[test]
    fn the_shape_of_the_body_is_told_apart() {
        assert!(envelope("[]").is_empty_array());
        assert!(!envelope("[1]").is_empty_array());
        assert!(matches!(envelope("null"), BodyEnvelope::Null));
        assert!(matches!(envelope("\"text\""), BodyEnvelope::Scalar));
    }

    /// The `@context` text and the `id` an object read under `reading`
    /// carries; a `~u` in `text` stands for the start of a `\u` escape.
    fn object_members(text: &str, reading: ContextReading<'_>) -> (Option<String>, Option<String>) {
        match BodyEnvelope::read_under(&text.replace("~u", "\\u"), reading).expect("valid JSON") {
            BodyEnvelope::Object(object) => (object.context().map(|context| context.text().to_owned()), object.id().map(str::to_owned)),
            BodyEnvelope::Array(_) | BodyEnvelope::Null | BodyEnvelope::Scalar => panic!("an object: {text}"),
        }
    }

    #[test]
    fn golden_an_object_reads_its_context_text_and_id_through_escapes_duplicates_aliases_and_nests() {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("eid", "id");
        let mut containers = ContainerTerms::none();
        containers.contain("n", TermContainer::Nest);
        let keywords = ContextReading::keyword_spellings();
        let eid_reading = ContextReading::new(&aliases, &containers);
        let cases = [
            (r#"{"~u0069d":"urn:ngsi-ld:T:1","~u0040context":"x"}"#, keywords),
            (r#"{"id":"urn:ngsi-ld:T:1","id":"urn:ngsi-ld:T:2","@context":[ "a" , {"b":"c"} ]}"#, keywords),
            (r#"{"@id":"urn:ngsi-ld:T:3","eid":"urn:ngsi-ld:T:4"}"#, keywords),
            (r#"{"@id":"urn:ngsi-ld:T:3","eid":"urn:ngsi-ld:T:4"}"#, eid_reading),
            (r#"{"n":{"e~u0069d":"urn:ngsi-ld:T:5"},"@context":{"n":"@nest"}}"#, eid_reading),
            (r#"{"a":1,"b":[{"id":"urn:ngsi-ld:T:6"}],"c":{"@context":"y"}}"#, keywords),
        ];
        let expected = [
            (Some(r#""x""#), Some("urn:ngsi-ld:T:1")),
            (Some(r#"["a",{"b":"c"}]"#), Some("urn:ngsi-ld:T:2")),
            (None, Some("urn:ngsi-ld:T:3")),
            (None, Some("urn:ngsi-ld:T:4")),
            (Some(r#"{"n":"@nest"}"#), Some("urn:ngsi-ld:T:5")),
            (None, None),
        ];
        pretty_assertions::assert_eq!(
            cases.map(|(text, reading)| object_members(text, reading)),
            expected.map(|(context, id)| (context.map(str::to_owned), id.map(str::to_owned)))
        );
    }

    /// The allocations of reading the envelope of an object of `members`
    /// members other than the `id` and the `@context`, a second time.
    fn envelope_allocations(members: usize) -> u64 {
        let mut text = String::from(r#"{"id":"urn:ngsi-ld:T:1","#);
        for index in 0..members {
            write!(text, r#""member{index}":{{"type":"Property","value":{index}}},"#).expect("a string is written");
        }
        text.push_str(r#""@context":"x"}"#);
        let read = || BodyEnvelope::read(&text).expect("valid JSON");
        drop(read());
        let mut envelope = None;
        let counted = allocation_counter::measure(|| envelope = Some(read()));
        assert!(matches!(envelope, Some(BodyEnvelope::Object(_))));
        counted.count_total
    }

    /// Allocations reading the envelope of an object of 100 and of 200
    /// members: the `@context` literal and the `id` string, and none for a
    /// member name.
    const ENVELOPE_ALLOCATIONS: [u64; 2] = [2, 2];

    #[test]
    fn reading_an_envelope_of_n_and_2n_members_makes_the_pinned_allocations() {
        pretty_assertions::assert_eq!([envelope_allocations(100), envelope_allocations(200)], ENVELOPE_ALLOCATIONS);
    }
}
