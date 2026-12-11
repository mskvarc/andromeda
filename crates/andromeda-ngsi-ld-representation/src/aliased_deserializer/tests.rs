use crate::{
    aliased_deserializer::{AliasedDeserializer, typed_member_capture::TypedMemberCapture},
    compact_node::context_reading::ContextReading,
    container_terms::{ContainerTerms, TermContainer},
    core_term_aliases::CoreTermAliases,
};
use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
use andromeda_ngsi_ld_number::{JsonNumber, json_value::json_error_text::JsonErrorText};
use serde::{
    Deserialize,
    de::{DeserializeOwned, DeserializeSeed, Deserializer, Error as DeserializeError, MapAccess, SeqAccess, Visitor},
};
use std::{collections::BTreeMap, fmt, marker::PhantomData, str::FromStr};

/// The keyword spellings, with `kind` aliasing `type`, `v` aliasing `value`
/// and `Prop` aliasing the `Property` class.
fn aliases() -> CoreTermAliases {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("kind", "type");
    aliases.alias("v", "value");
    aliases.alias("Prop", "Property");
    aliases
}

/// The containers a `@set` alias of `type`, an `@index` map under `speed`, a
/// `@set` term that reaches no core term and a `@nest` alias give.
fn containers() -> ContainerTerms {
    let mut containers = ContainerTerms::none();
    containers.contain("kinds", TermContainer::Set);
    containers.contain("speed", TermContainer::Map);
    containers.contain("tags", TermContainer::Set);
    containers.contain("n", TermContainer::Nest);
    containers
}

/// `text` decoded as a `T` through [`aliases`] and no container.
fn read<T: DeserializeOwned>(text: &str) -> T {
    let aliases = aliases();
    let mut reader = sonic_rs::Deserializer::from_str(text);
    T::deserialize(AliasedDeserializer::new(&mut reader, ContextReading::new(&aliases, &ContainerTerms::none()))).expect("the fixture decodes")
}

/// `text` decoded as a `T` through [`aliases`] and [`containers`].
fn read_contained<T: DeserializeOwned>(text: &str) -> Result<T, sonic_rs::Error> {
    let mut aliases = aliases();
    aliases.alias("kinds", "type");
    let containers = containers();
    let mut reader = sonic_rs::Deserializer::from_str(text);
    T::deserialize(AliasedDeserializer::new(&mut reader, ContextReading::new(&aliases, &containers)))
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    value: u8,
}

#[test]
fn keys_are_read_under_their_core_terms() {
    pretty_assertions::assert_eq!(
        read::<Node>(r#"{"@id": "urn:ngsi-ld:T:1", "kind": "Prop", "v": 1}"#),
        Node {
            id: "urn:ngsi-ld:T:1".to_owned(),
            kind: "Property".to_owned(),
            value: 1,
        }
    );
}

/// Only a string of a `type` member names a class; the same string anywhere
/// else is data.
#[test]
fn nested_objects_are_renamed_at_every_depth() {
    let read = read::<BTreeMap<String, BTreeMap<String, Vec<String>>>>(r#"{"outer": {"kind": ["Prop", "Vehicle"], "v": ["Prop"]}}"#);
    let outer = read.get("outer").expect("the outer member");
    pretty_assertions::assert_eq!(outer.get("type"), Some(&vec!["Property".to_owned(), "Vehicle".to_owned()]));
    pretty_assertions::assert_eq!(outer.get("value"), Some(&vec!["Prop".to_owned()]));
}

#[derive(Debug, Deserialize)]
struct Raw {
    value: RawJson,
}

#[test]
fn a_raw_value_is_captured_unrenamed() {
    pretty_assertions::assert_eq!(read::<Raw>(r#"{"v": {"kind": "Prop"}}"#).value.text(), r#"{"kind": "Prop"}"#);
}

#[derive(Debug, Deserialize)]
struct Exact {
    value: JsonNumber,
}

#[test]
fn an_exact_number_is_read_through_the_aliases_as_written() {
    pretty_assertions::assert_eq!(
        read::<Exact>(r#"{"v": 123456789012345678901234567890}"#).value,
        JsonNumber::from_str("123456789012345678901234567890").expect("a number")
    );
}

#[derive(Debug, Deserialize)]
struct Literal {
    value: JsonLiteral,
    #[serde(default)]
    maybe: Option<JsonLiteral>,
}

#[test]
fn a_json_literal_member_keeps_its_aliased_keys() {
    let read = read::<Literal>(r#"{"v": {"kind": "Prop"}, "maybe": ["v", {"@id": 1}]}"#);
    pretty_assertions::assert_eq!(read.value, JsonLiteral::admit(r#"{"kind": "Prop"}"#).expect("a literal"));
    pretty_assertions::assert_eq!(read.maybe, Some(JsonLiteral::admit(r#"["v", {"@id": 1}]"#).expect("a literal")));
}

/// `text` decoded as a `T` through [`aliases`], or the reader's refusal.
fn attempt<T: DeserializeOwned>(text: &str) -> Result<T, sonic_rs::Error> {
    let aliases = aliases();
    let mut reader = sonic_rs::Deserializer::from_str(text);
    T::deserialize(AliasedDeserializer::new(&mut reader, ContextReading::new(&aliases, &ContainerTerms::none())))
}

/// Any JSON value, `null` included, read through every level and dropped,
/// as a resource reading a value of no type of its own reads it.
#[derive(Debug)]
struct AnyValue;

impl<'de> Deserialize<'de> for AnyValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<AnyValue, D::Error> {
        deserializer.deserialize_any(AnyValueVisitor)
    }
}

/// Reads any JSON value.
struct AnyValueVisitor;

impl<'de> Visitor<'de> for AnyValueVisitor {
    type Value = AnyValue;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E: DeserializeError>(self, _value: bool) -> Result<AnyValue, E> {
        Ok(AnyValue)
    }

    fn visit_i64<E: DeserializeError>(self, _value: i64) -> Result<AnyValue, E> {
        Ok(AnyValue)
    }

    fn visit_u64<E: DeserializeError>(self, _value: u64) -> Result<AnyValue, E> {
        Ok(AnyValue)
    }

    fn visit_f64<E: DeserializeError>(self, _value: f64) -> Result<AnyValue, E> {
        Ok(AnyValue)
    }

    fn visit_str<E: DeserializeError>(self, _value: &str) -> Result<AnyValue, E> {
        Ok(AnyValue)
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<AnyValue, E> {
        Ok(AnyValue)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut elements: A) -> Result<AnyValue, A::Error> {
        while elements.next_element::<AnyValue>()?.is_some() {}
        Ok(AnyValue)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<AnyValue, A::Error> {
        while members.next_entry::<String, AnyValue>()?.is_some() {}
        Ok(AnyValue)
    }
}

/// A resource whose one member reads as a unit.
#[derive(Debug, Deserialize)]
struct UnitMember {
    #[serde(rename = "value")]
    _value: (),
}

/// Clause 5.2.1: no member admits a JSON `null`, whether the type reads it as
/// an optional value, as a unit or as any JSON value, at any depth.
#[test]
fn a_json_null_is_refused_at_every_depth() {
    for text in [r#"{"value": null}"#, r#"{"outer": {"value": null}}"#, r#"{"outer": [1, null]}"#] {
        let refusal = attempt::<AnyValue>(text).expect_err("a JSON null is no value");
        assert!(
            JsonErrorText::without_position(&refusal).to_string().starts_with("invalid type: null"),
            "{text}: {refusal}"
        );
    }
    assert!(attempt::<BTreeMap<String, Option<u8>>>(r#"{"value": null}"#).is_err());
    assert!(attempt::<UnitMember>(r#"{"value": null}"#).is_err());
    pretty_assertions::assert_eq!(
        attempt::<BTreeMap<String, Option<u8>>>(r#"{"value": 1}"#).ok(),
        Some(BTreeMap::from([("value".to_owned(), Some(1))]))
    );
}

/// A member the resource does not read is skipped whatever it holds.
#[test]
fn a_member_the_resource_skips_is_not_read() {
    #[derive(Debug, Deserialize)]
    struct Skipping {
        #[serde(rename = "value")]
        _value: u8,
    }

    for text in [r#"{"value": 1, "status": null}"#, r#"{"value": 1, "status": {"a": [null, "x"]}}"#] {
        assert!(attempt::<Skipping>(text).is_ok(), "{text}");
    }
}

/// What a body captures as JSON of its own is data, a `null` in it included.
#[test]
fn a_json_null_inside_a_captured_literal_is_data() {
    let read = read::<Literal>(r#"{"v": {"a": null}, "maybe": [null]}"#);
    pretty_assertions::assert_eq!(read.value, JsonLiteral::admit(r#"{"a": null}"#).expect("a literal"));
    pretty_assertions::assert_eq!(read.maybe, Some(JsonLiteral::admit("[null]").expect("a literal")));
}

/// A member name a number decodes from is read as written.
#[test]
fn numeric_member_names_and_numbers_are_read_as_written() {
    pretty_assertions::assert_eq!(read::<BTreeMap<u32, f64>>(r#"{"1": 2.5}"#), BTreeMap::from([(1, 2.5)]));
}

/// A node whose members a context with containers writes in the shape
/// compaction gives them.
#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Contained {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    speed: Option<Speed>,
    #[serde(default)]
    tags: Option<String>,
    #[serde(default)]
    brand: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Speed {
    value: u8,
}

#[test]
fn an_array_of_one_under_a_set_alias_of_type_is_read_as_the_type() {
    let read = read_contained::<Contained>(r#"{"id": "urn:x", "kinds": ["Prop"]}"#).expect("the node decodes");
    pretty_assertions::assert_eq!(read.kind, "Property");
}

#[test]
fn an_array_of_one_under_a_set_term_that_reaches_no_core_term_is_its_element() {
    let read = read_contained::<Contained>(r#"{"id": "urn:x", "type": "Vehicle", "tags": ["fast"]}"#).expect("the node decodes");
    pretty_assertions::assert_eq!(read.tags.as_deref(), Some("fast"));
}

#[test]
fn an_array_of_several_under_a_set_term_is_read_as_written() {
    assert!(read_contained::<Contained>(r#"{"id": "urn:x", "type": "Vehicle", "tags": ["a", "b"]}"#).is_err());
    pretty_assertions::assert_eq!(
        read_contained::<BTreeMap<String, Vec<String>>>(r#"{"tags": ["a", "b"]}"#)
            .expect("the map decodes")
            .get("tags"),
        Some(&vec!["a".to_owned(), "b".to_owned()])
    );
}

#[test]
fn an_object_of_one_key_under_a_map_container_is_the_value_under_it() {
    let read = read_contained::<Contained>(r#"{"id": "urn:x", "type": "Vehicle", "speed": {"@none": {"value": 5}}}"#).expect("the node decodes");
    pretty_assertions::assert_eq!(read.speed, Some(Speed { value: 5 }));
}

/// A node whose `speed` instances are read as an array.
#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Instances {
    speed: Vec<Speed>,
}

#[test]
fn an_object_of_two_keys_under_a_map_container_is_the_array_of_its_values() {
    let read = read_contained::<Instances>(r#"{"speed": {"a": {"value": 1}, "b": {"value": 2}}}"#).expect("the node decodes");
    pretty_assertions::assert_eq!(read.speed, vec![Speed { value: 1 }, Speed { value: 2 }]);
}

#[test]
fn a_map_key_holding_an_array_gives_its_elements_their_places_in_the_array() {
    let read = read_contained::<Instances>(r#"{"speed": {"a": [{"value": 1}, {"value": 2}], "b": {"value": 3}}}"#).expect("the node decodes");
    pretty_assertions::assert_eq!(read.speed, vec![Speed { value: 1 }, Speed { value: 2 }, Speed { value: 3 }]);
}

#[test]
fn an_object_of_one_key_under_a_map_container_holding_an_array_is_that_array() {
    let read = read_contained::<Instances>(r#"{"speed": {"a": [{"value": 1}, {"value": 2}]}}"#).expect("the node decodes");
    pretty_assertions::assert_eq!(read.speed, vec![Speed { value: 1 }, Speed { value: 2 }]);
}

#[test]
fn the_members_under_a_nest_alias_belong_to_the_object_holding_it() {
    let read = read_contained::<Contained>(r#"{"id": "urn:x", "n": {"type": "Vehicle", "brand": "a", "n": {"model": "b"}}}"#).expect("the node decodes");
    pretty_assertions::assert_eq!(
        (read.kind.as_str(), read.brand.as_deref(), read.model.as_deref()),
        ("Vehicle", Some("a"), Some("b"))
    );
}

#[test]
fn a_nest_alias_holding_no_object_is_read_as_written() {
    pretty_assertions::assert_eq!(
        read_contained::<BTreeMap<String, String>>(r#"{"n": "x"}"#).expect("the map decodes"),
        BTreeMap::from([("n".to_owned(), "x".to_owned())])
    );
}

#[test]
fn a_container_is_undone_at_every_depth_of_a_nest() {
    let read = read_contained::<Contained>(r#"{"id": "urn:x", "n": {"kinds": ["Prop"], "speed": {"@none": {"value": 7}}}}"#).expect("the node decodes");
    pretty_assertions::assert_eq!((read.kind.as_str(), read.speed), ("Property", Some(Speed { value: 7 })));
}

#[test]
fn a_value_captured_as_json_is_not_reshaped_inside() {
    let read = read_contained::<Literal>(r#"{"v": {"tags": ["a"]}, "maybe": ["x"]}"#).expect("the literal decodes");
    pretty_assertions::assert_eq!(read.value, JsonLiteral::admit(r#"{"tags": ["a"]}"#).expect("a literal"));
}

#[test]
fn a_json_null_under_a_container_term_is_refused() {
    assert!(read_contained::<Contained>(r#"{"id": "urn:x", "type": "Vehicle", "tags": [null]}"#).is_err());
}

/// A body whose `geometry` member is captured as a typed member, each of its
/// members held under the name the reading gives it with the JSON it holds.
#[derive(Debug, Deserialize)]
struct CapturedMember {
    #[serde(deserialize_with = "typed_member")]
    geometry: BTreeMap<String, JsonLiteral>,
}

/// The members of a typed member, by the names the reading gives them.
fn typed_member<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, JsonLiteral>, D::Error> {
    TypedMemberCapture::new(PhantomData).deserialize(deserializer)
}

/// The members of the captured member of `body`, their JSON as text.
fn captured(body: &CapturedMember) -> Vec<(&str, &str)> {
    body.geometry.iter().map(|(name, value)| (name.as_str(), value.text())).collect()
}

/// A typed member is read as a typed member of a compact node is: the
/// keyword spelling `@type` reaches its decoding as written, an alias of a
/// core term is read with its container undone, and a term that stands for
/// no core term keeps the shape its container gave it (IETF RFC 7946 section
/// 6.1: a foreign member is data).
#[test]
fn a_captured_typed_member_is_read_through_the_typed_member_reading_of_the_body() {
    let read = read_contained::<CapturedMember>(r#"{"geometry": {"@type": "Point", "kinds": ["Vehicle"], "tags": ["a"]}}"#).expect("the body decodes");
    pretty_assertions::assert_eq!(captured(&read), vec![("@type", r#""Point""#), ("tags", r#"["a"]"#), ("type", r#""Vehicle""#)]);
}

/// A reading that applies no term of its own hands the typed member over as
/// written, as a deserializer that reads no context does.
#[test]
fn a_captured_typed_member_under_the_keyword_spellings_alone_is_read_as_written() {
    let text = r#"{"geometry": {"@type": "Point", "@id": "urn:x", "tags": ["a"]}}"#;
    let mut reader = sonic_rs::Deserializer::from_str(text);
    let keyword_spellings = CapturedMember::deserialize(AliasedDeserializer::new(&mut reader, ContextReading::keyword_spellings())).expect("the body decodes");
    let without_context = sonic_rs::from_str::<CapturedMember>(text).expect("the body decodes");
    let written = vec![("@id", r#""urn:x""#), ("@type", r#""Point""#), ("tags", r#"["a"]"#)];
    pretty_assertions::assert_eq!(captured(&keyword_spellings), written);
    pretty_assertions::assert_eq!(captured(&without_context), written);
}
