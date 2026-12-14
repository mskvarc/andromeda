//! A write keys a sub-attribute tree from the values it flattens, and the
//! rekey keys the stored tree from the text PostgreSQL prints for each stored
//! `jsonb` value, decoded through the structured value codec; both give the
//! same keys for a value of every family, so no stored `sub_eq_keys` changes
//! with the route that computed it.

use crate::current_attribute::{
    flatten::{flatten, flatten_instance},
    round_trip_tests::{committed, dictionary, document, ex, family, ngsi, property, with},
};
use andromeda_json_literal::{
    JsonLiteral,
    piece::{JsonKind, JsonPiece},
    raw_json::RawJson,
};
use andromeda_ngsi_ld_entity::{entity_state::EntityState, instance::Instance};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, reference::NgsiLdReference};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_postgresql_attribute_instance::{
    flatten::FlattenError,
    name_keys::{KeyNames, NameKeys},
    stored_json::StoredJson,
    stored_value::StoredValue,
    sub_attribute::{SubAttributeElement, SubAttributeRecord},
    sub_attribute_keys::{SubAttributeKeyError, stored_tree_keys},
};
use andromeda_postgresql_stored_values::{
    attribute_name_key::AttributeNameKey,
    entity_type_name_key::EntityTypeNameKey,
    resolved_names::ResolvedNames,
    sub_attribute_key::{
        key::{KeyedValue, SubAttributeKey, TextKind},
        path_hash::PathHash,
    },
};
use chrono::{DateTime, TimeZone, Utc};
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

/// The expanded IRI of an XSD datatype, leaked as [`ngsi`] is.
fn xsd(term: &str) -> &'static str {
    format!("http://www.w3.org/2001/XMLSchema#{term}").leak()
}

/// The `valueType` member naming `iri`.
fn value_type(iri: &str) -> Value {
    json!({ngsi("hasValueType"): [{"@id": iri}]})
}

/// A JSON literal holding `value`.
fn literal(value: &Value) -> Value {
    json!({"@type": "@json", "@value": value})
}

/// The text PostgreSQL prints the `jsonb` value `piece` as: a space after
/// each `:` and `,`, object keys ordered by length and then bytewise, and every
/// string escaped where IETF RFC 8785 section 3.2.2.2 escapes it, which is
/// where `jsonb` does.
fn printed(piece: JsonPiece<'_>) -> String {
    let string = |text: &str| JsonLiteral::string(text).text().to_owned();
    match piece.kind() {
        JsonKind::Object => {
            let mut members = piece.members().expect("an object");
            members.sort_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then_with(|| a.as_bytes().cmp(b.as_bytes())));
            let members: Vec<String> = members
                .into_iter()
                .map(|(name, value)| format!("{}: {}", string(&name), printed(value)))
                .collect();
            format!("{{{}}}", members.join(", "))
        }
        JsonKind::Array => {
            let elements: Vec<String> = piece.elements().expect("an array").into_iter().map(printed).collect();
            format!("[{}]", elements.join(", "))
        }
        JsonKind::String => string(&piece.as_str().expect("a string")),
        JsonKind::Null | JsonKind::Boolean | JsonKind::Number => piece.text().to_owned(),
    }
}

/// `elements` as the rekey reads them back: each structured value as
/// PostgreSQL prints it, every element through its composite record.
fn read_back(elements: Vec<SubAttributeElement>) -> Vec<SubAttributeElement> {
    elements
        .into_iter()
        .map(|mut element| {
            if let StoredValue::Object(json) = &element.members.value {
                let text = printed(JsonPiece::new(json.get()));
                element.members.value = StoredValue::Object(StoredJson::new(RawJson::validated(text).expect("printed JSON")));
            }
            SubAttributeElement::try_from(SubAttributeRecord::try_from(element).expect("the element encodes")).expect("the record decodes")
        })
        .collect()
}

/// The keys an array literal holds, in order.
fn parsed(literal: &str) -> Vec<i64> {
    literal.trim_matches(['{', '}']).split(',').map(|key| key.parse().expect("a bigint")).collect()
}

/// The top-level attribute every fixture holds its sub-attributes under.
fn top() -> AttributeName {
    ex("top").parse().expect("an attribute name")
}

/// The committed state of an Entity whose attribute `top` holds
/// `sub_attributes`.
fn state_holding(sub_attributes: &Value) -> EntityState {
    committed(&document(&json!({ex("top"): [with(property(&json!([{"@value": 1}])), sub_attributes)]})))
}

/// The instance of `top` that `state` holds.
fn top_instance(state: &EntityState) -> &Instance {
    state
        .attributes()
        .get(ex("top"))
        .and_then(|instances| instances.get(None))
        .expect("the instance")
}

/// The keys a write of `state` stages for the tree of `top`, and the keys the
/// rekey computes from that tree as PostgreSQL prints it.
fn both_routes(state: &EntityState, keys: &NameKeys, names: &KeyNames) -> (Vec<i64>, Vec<i64>) {
    let row = flatten_instance(&top(), None, top_instance(state), 0, keys).expect("the instance flattens");
    let attribute = keys.attribute(&top()).expect("the top attribute has a key");
    let written = row.sub_attributes.keys.map(|keys| parsed(keys.as_str())).expect("the tree is keyed");
    let rekeyed = stored_tree_keys(attribute, &read_back(row.sub_attributes.elements), names)
        .expect("the stored tree keys")
        .map(|keys| parsed(keys.as_str()))
        .expect("the stored tree is keyed");
    (written, rekeyed)
}

/// `keys` sorted, a tree's keys compared whatever its attribute order.
fn sorted(mut keys: Vec<i64>) -> Vec<i64> {
    keys.sort_unstable();
    keys
}

fn instant(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2024, 1, day, 0, 0, 0).single().expect("a valid instant")
}

/// Sub-attributes of every family, keyed by what each holds: a Property of
/// several values each scalar under its own datatype, a Property of one node
/// or of one literal object nothing, one of a JSON literal the scalar or
/// array scalars it holds, the targets, terms and texts of the other families
/// as Strings, a `ListProperty`'s items, escaped strings as the characters
/// they name, and members a `valueType` declares as the values it declares.
#[test]
fn golden_sub_attribute_keys_agree_between_the_write_and_the_rekey() {
    let node = json!({ex("a"): [{"@value": 1}]});
    let state = state_holding(&json!({
        ex("values"): [property(&json!([
            {"@value": 1}, {"@value": "x"}, {"@value": true}, {"@value": 2.5},
            {"@type": ngsi("DateTime"), "@value": "2024-01-01T00:00:00Z"},
            {"@value": "x", "@language": "en"},
            node
        ]))],
        ex("node"): [property(&json!([node]))],
        ex("five"): [property(&json!([literal(&json!(5))]))],
        ex("pair"): [property(&json!([literal(&json!([1, "x"]))]))],
        ex("object"): [property(&json!([literal(&json!({"a": 1}))]))],
        ex("owner"): [json!({"@type": family("Relationship"), ngsi("hasObject"): [{"@id": "urn:a"}, {"@id": "urn:b"}]})],
        ex("category"): [json!({"@type": family("VocabProperty"), ngsi("hasVocab"): [{"@id": ex("t1")}, {"@id": ex("t2")}]})],
        ex("name"): [json!({
            "@type": family("LanguageProperty"),
            ngsi("hasLanguageMap"): [{"@value": "x", "@language": "en"}, {"@value": "y", "@language": "fr"}, {"@value": "z", "@language": "fr"}]
        })],
        ex("readings"): [json!({
            "@type": family("ListProperty"),
            ngsi("hasValueList"): [{"@list": [{"@value": 1}, {"@value": 2}, {"@type": xsd("integer"), "@value": "3"}]}]
        })],
        ex("route"): [json!({
            "@type": family("ListRelationship"),
            ngsi("hasObjectList"): [{"@list": [{ngsi("hasObject"): [{"@id": "urn:a"}]}, {ngsi("hasObject"): [{"@id": "urn:b"}]}]}]
        })],
        ex("config"): [json!({"@type": family("JsonProperty"), ngsi("hasJSON"): [literal(&json!({"a": 1}))]})],
        ex("escaped"): [property(&json!([{"@value": "é"}, {"@value": "\"q\""}, {"@value": "line\nbreak"}]))],
        ex("days"): [with(
            property(&json!([{"@value": "2024-01-01T00:00:00Z"}, {"@value": "2024-01-02T00:00:00Z"}])),
            &value_type(ngsi("DateTime"))
        )],
        ex("count"): [with(property(&json!([{"@value": "4"}])), &value_type(xsd("integer")))],
        ex("flag"): [with(property(&json!([{"@value": "true"}])), &value_type(xsd("boolean")))],
    }));
    let (keys, names) = dictionary(&state);
    let (written, rekeyed) = both_routes(&state, &keys, &names);
    assert_eq!(written, rekeyed);
    let root = PathHash::ROOT.child(keys.attribute(&top()).expect("the top attribute has a key"));
    let key = |sub: &str, value: KeyedValue<'_>| {
        let name = ex(sub).parse::<AttributeName>().expect("an attribute name");
        SubAttributeKey::of(root.child(keys.attribute(&name).expect("the sub-attribute has a key")), value).get()
    };
    let number = |text: &str| text.parse::<JsonNumber>().expect("a number");
    let (one, two, three, four, five, half) = (number("1"), number("2"), number("3"), number("4"), number("5"), number("2.5"));
    let text = |text: &'static str| KeyedValue::Text(text, TextKind::String);
    let expected = vec![
        key("values", KeyedValue::Number(one.decimal())),
        key("values", text("x")),
        key("values", KeyedValue::Boolean(true)),
        key("values", KeyedValue::Number(half.decimal())),
        key("values", KeyedValue::Instant(instant(1))),
        key("values", text("x")),
        key("five", KeyedValue::Number(five.decimal())),
        key("pair", KeyedValue::Number(one.decimal())),
        key("pair", text("x")),
        key("owner", text("urn:a")),
        key("owner", text("urn:b")),
        key("category", text(ex("t1"))),
        key("category", text(ex("t2"))),
        key("name", text("x")),
        key("name", text("y")),
        key("name", text("z")),
        key("readings", KeyedValue::Number(one.decimal())),
        key("readings", KeyedValue::Number(two.decimal())),
        key("readings", KeyedValue::Number(three.decimal())),
        key("route", text("urn:a")),
        key("route", text("urn:b")),
        key("escaped", text("é")),
        key("escaped", text("\"q\"")),
        key("escaped", text("line\nbreak")),
        key("days", KeyedValue::Instant(instant(1))),
        key("days", KeyedValue::Instant(instant(2))),
        key("count", KeyedValue::Number(four.decimal())),
        key("flag", KeyedValue::Boolean(true)),
    ];
    assert_eq!(sorted(written), sorted(expected));
}

/// The tree the printed-form golden of the sub-attribute keys pins, written
/// as a client writes it: the attribute keyed 2 holding sub-attributes keyed
/// 5 to 12, the one keyed 10 inside the one keyed 5, so the write and the
/// rekey give the keys stored for that tree.
#[test]
fn the_keys_of_the_pinned_tree_are_the_keys_a_write_stages() {
    let separator = char::from_u32(0x2028).expect("a character").to_string();
    let state = state_holding(&json!({
        ex("s5"): [with(
            property(&json!([
                {"@value": 1}, {"@value": "a"}, {"@value": "q\"uote"}, {"@value": "café"},
                {"@value": "x", "@language": "en"}, {"@value": true}, {"@value": 2.5}
            ])),
            &json!({ex("s10"): [property(&json!([literal(&json!(["a", separator, 1, true, null]))]))]})
        )],
        ex("s6"): [property(&json!([{"@value": "Hallo", "@language": "de"}, {"@value": "line\nbreak", "@language": "en"}]))],
        ex("s7"): [with(
            json!({"@type": family("ListProperty"), ngsi("hasValueList"): [{"@list": [{"@value": "4"}, {"@value": "8"}]}]}),
            &value_type(xsd("integer"))
        )],
        ex("s8"): [json!({
            "@type": family("VocabProperty"),
            ngsi("hasVocab"): [{"@id": "https://example.org/v1"}, {"@id": "https://example.org/v2"}]
        })],
        ex("s9"): [json!({
            "@type": family("ListRelationship"),
            ngsi("hasObjectList"): [{"@list": [{ngsi("hasObject"): [{"@id": "urn:ngsi-ld:A:1"}]}, {ngsi("hasObject"): [{"@id": "urn:ngsi-ld:A:2"}]}]}]
        })],
        ex("s11"): [property(&json!([{"@type": ngsi("Date"), "@value": "2024-01-01"}, {"@value": "tab\tbed"}]))],
        ex("s12"): [with(
            property(&json!([{"@value": "2024-01-01T00:00:00Z"}, {"@value": "2024-01-01T00:00:00Z"}])),
            &value_type(ngsi("DateTime"))
        )],
    }));
    let attribute = |term: &str, key: i32| (ex(term).parse::<AttributeName>().expect("an attribute name"), AttributeNameKey::from(key));
    let attributes = [
        ("top", 2),
        ("s5", 5),
        ("s6", 6),
        ("s7", 7),
        ("s8", 8),
        ("s9", 9),
        ("s10", 10),
        ("s11", 11),
        ("s12", 12),
    ]
    .map(|(term, key)| attribute(term, key));
    let types =
        [(xsd("integer"), 11), (ngsi("DateTime"), 12)].map(|(iri, key)| (iri.parse::<EntityTypeName>().expect("a type name"), EntityTypeNameKey::from(key)));
    let keys = NameKeys::new(ResolvedNames::from_pairs(attributes.clone()), ResolvedNames::from_pairs(types.clone()));
    let names = KeyNames::from_pairs(
        attributes.map(|(name, key)| (key, name)),
        types.map(|(name, key)| (key, NgsiLdReference::from(&name))),
    );
    let (written, rekeyed) = both_routes(&state, &keys, &names);
    assert_eq!(written, rekeyed);
    assert_eq!(
        sorted(written),
        sorted(vec![
            8_957_010_725_744_374_232,
            -4_372_680_632_310_412_795,
            6_754_865_174_806_853_518,
            -6_604_328_503_461_504_582,
            -6_175_804_486_847_394_145,
            2_545_754_936_756_788_258,
            -2_598_419_683_882_780_401,
            -9_190_964_149_064_343_374,
            8_168_357_767_828_192_508,
            8_831_385_314_930_087_254,
            3_745_628_651_205_553_497,
            -6_520_538_605_160_557_821,
            -8_724_134_601_488_251_899,
            -5_850_796_654_694_629_266,
            -5_435_960_479_841_092_493,
            2_193_274_994_565_641_107,
            -3_194_796_795_577_353_953,
            -8_108_963_995_040_516_134,
            -6_316_645_780_726_734_505,
            3_720_505_535_387_038_332,
            3_454_180_714_188_634_549,
            6_439_292_193_932_226_635,
            6_439_292_193_932_226_635,
        ])
    );
}

/// A string a `valueType` declares as a time value it is not is no value of
/// its declared datatype on either route.
#[test]
fn a_member_its_value_type_does_not_name_is_refused_on_both_routes() {
    let state = state_holding(&json!({
        ex("days"): [with(property(&json!([{"@value": "2024-01-01T00:00:00Z"}, {"@value": "x"}])), &value_type(ngsi("DateTime")))]
    }));
    let (keys, names) = dictionary(&state);
    let written = flatten_instance(&top(), None, top_instance(&state), 0, &keys);
    assert!(
        matches!(written, Err(FlattenError::SubAttributeKeys(SubAttributeKeyError::Declared(_)))),
        "{written:?}"
    );
    let row = flatten(state.attributes(), &keys).expect("the state flattens").remove(0);
    let attribute = keys.attribute(&top()).expect("the top attribute has a key");
    let rekeyed = stored_tree_keys(attribute, &read_back(row.sub_attributes), &names);
    assert!(matches!(rekeyed, Err(SubAttributeKeyError::Declared(_))), "{rekeyed:?}");
}
