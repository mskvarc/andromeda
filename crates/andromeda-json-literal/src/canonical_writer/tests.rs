use crate::{
    JsonLiteral,
    admission::{JsonLiteralError, UnwritableValue},
    literal_fixture::nested_json,
};
use andromeda_ngsi_ld_number::{JsonNumberError, json_value::READER_NESTING_LIMIT, spelled_number::SpelledNumber};
use serde::{
    Serialize,
    Serializer,
    ser::{Error as SerializeError, SerializeMap, SerializeSeq},
};
use serde_json::{Value, json, value::RawValue};
use std::collections::BTreeMap;

/// The literal the text `serde_json` writes for `value` is admitted as.
fn through_text<V: Serialize + ?Sized>(value: &V) -> Result<JsonLiteral, JsonLiteralError> {
    JsonLiteral::admit(&serde_json::to_string(value).expect("the value writes as text"))
}

/// Assert the writer admits `value` as the very text admitting its written
/// text gives.
fn written_as_through_text<V: Serialize + ?Sized>(value: &V) {
    let written = JsonLiteral::admit_value(value).expect("the value is admitted");
    let through = through_text(value).expect("the text is admitted");
    pretty_assertions::assert_eq!(written.text(), through.text());
}

/// The refusal and its path, as text, of admitting `value` by the writer.
fn refusal<V: Serialize + ?Sized>(value: &V) -> JsonLiteralError {
    JsonLiteral::admit_value(value).expect_err("the value is refused")
}

/// The path a located refusal names.
fn path_of(refusal: &JsonLiteralError) -> String {
    match refusal {
        JsonLiteralError::DuplicateMember { path } | JsonLiteralError::Number { path, .. } | JsonLiteralError::TooDeep { path } => path.to_string(),
        other @ (JsonLiteralError::Syntax { .. } | JsonLiteralError::ProcessorText { .. } | JsonLiteralError::Unwritable { .. }) => {
            panic!("no located refusal: {other}")
        }
    }
}

/// An arbitrary-precision number token spelled `spelling`.
const fn token(spelling: &str) -> SpelledNumber<'_> {
    SpelledNumber(spelling)
}

/// Members handed over in the order listed, whatever their names.
struct Members<'a>(Vec<(&'a str, Value)>);

impl Serialize for Members<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut object = serializer.serialize_map(Some(self.0.len()))?;
        for (name, value) in &self.0 {
            object.serialize_entry(name, value)?;
        }
        object.end()
    }
}

/// Arrays nested as many levels deep as it holds.
struct Nested(usize);

impl Serialize for Nested {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut array = serializer.serialize_seq(None)?;
        if self.0 > 1 {
            array.serialize_element(&Nested(self.0 - 1))?;
        }
        array.end()
    }
}

/// Clause 4.6.3 keeps a number's mathematical value, not its spelling.
#[test]
fn every_scalar_is_written_as_its_admitted_text() {
    written_as_through_text(&());
    written_as_through_text(&true);
    written_as_through_text(&false);
    written_as_through_text(&0);
    written_as_through_text(&u64::MAX);
    written_as_through_text(&i64::MIN);
    written_as_through_text(&u128::MAX);
    for double in [
        0.1,
        1e21,
        -180.0,
        2.5e-7,
        5e-324,
        f64::MAX,
        -0.0,
        179.845_135_6,
        13.0,
        -911_454_917_282_943.2,
        175_217_630_291_502.13,
    ] {
        written_as_through_text(&double);
    }
    written_as_through_text(&0.1_f32);
    for spelling in [
        "-0",
        "1.0",
        "1e2",
        "-2.5e-400",
        "18446744073709551616",
        "1.50",
        "0.100000000000000005",
        "1E+3",
        "120",
    ] {
        written_as_through_text(&token(spelling));
    }
    pretty_assertions::assert_eq!(JsonLiteral::admit_value(&token("1e2")).expect("a number").text(), "100");
    pretty_assertions::assert_eq!(JsonLiteral::admit_value(&token("-2.5e-400")).expect("a number").text(), "-2.5E-400");
}

/// IETF RFC 8259 section 7: the quotation mark, the reverse solidus and the
/// control characters are escaped, and nothing else.
#[test]
fn every_string_is_quoted_as_its_admitted_text() {
    let controls: String = (0_u8..0x20).map(char::from).collect();
    let long = "a\u{01}\u{08}\"\\\u{1F}é\n\u{2028}😀".repeat(20);
    for text in ["", "plain", controls.as_str(), "\"\\", "\u{7F}", "é", "\u{2028}\u{2029}", "😀", long.as_str()] {
        written_as_through_text(text);
    }
    written_as_through_text(&'c');
}

#[test]
fn containers_keep_the_members_in_the_order_handed_over() {
    written_as_through_text(&json!([]));
    written_as_through_text(&json!({}));
    let nested: Value = serde_json::from_str(&nested_json(100).expect("the fixture")).expect("the fixture is JSON");
    written_as_through_text(&nested);
    let unordered = Members(vec![("b", json!(1)), ("a", json!([2, {"d": null, "c": "x"}]))]);
    pretty_assertions::assert_eq!(
        JsonLiteral::admit_value(&unordered).expect("an object").text(),
        r#"{"b":1,"a":[2,{"c":"x","d":null}]}"#
    );
    written_as_through_text(&unordered);
}

/// IETF RFC 8259 section 4 gives a repeated member name no meaning.
#[test]
fn a_repeated_member_name_is_refused_where_it_stands() {
    let flat = Members(vec![("a", json!(1)), ("b", json!(2)), ("a", json!(3))]);
    let refused = refusal(&flat);
    assert!(matches!(refused, JsonLiteralError::DuplicateMember { .. }), "{refused}");
    pretty_assertions::assert_eq!(path_of(&refused), "/a");
    pretty_assertions::assert_eq!(path_of(&through_text(&flat).expect_err("refused as text")), "/a");

    let repeated_late = Members(vec![("a", json!(1)), ("c", json!(2)), ("b", json!(3)), ("c", json!(4))]);
    pretty_assertions::assert_eq!(path_of(&refusal(&repeated_late)), "/c");

    let inner = Members(vec![("k", json!(1)), ("k", json!(2))]);
    let deep = vec![BTreeMap::from([("x", vec![inner])])];
    let refused = refusal(&deep);
    assert!(matches!(refused, JsonLiteralError::DuplicateMember { .. }), "{refused}");
    pretty_assertions::assert_eq!(path_of(&refused), "/0/x/0/k");
    pretty_assertions::assert_eq!(path_of(&through_text(&deep).expect_err("refused as text")), "/0/x/0/k");
}

#[test]
fn a_name_reused_after_its_object_closed_is_no_repetition() {
    let sibling = Members(vec![("a", json!({"a": {"a": 1}})), ("b", json!({"a": 2}))]);
    written_as_through_text(&sibling);
}

/// A literal nests as deep as any JSON text the broker reads, and no deeper.
#[test]
fn nesting_is_bounded_by_the_reader_limit() {
    written_as_through_text(&Nested(READER_NESTING_LIMIT));
    let refused = refusal(&Nested(READER_NESTING_LIMIT + 1));
    assert!(matches!(refused, JsonLiteralError::TooDeep { .. }), "{refused}");
    pretty_assertions::assert_eq!(
        path_of(&refused),
        path_of(&through_text(&Nested(READER_NESTING_LIMIT + 1)).expect_err("refused as text"))
    );
}

/// Clause 4.6.3 holds numbers to the range PostgreSQL `NUMERIC` stores.
#[test]
fn a_number_outside_the_range_is_refused_where_it_stands() {
    for spelling in ["1e200000", "1e-16384"] {
        let value = BTreeMap::from([("n", vec![token("1"), token(spelling)])]);
        let refused = refusal(&value);
        assert!(matches!(refused, JsonLiteralError::Number { .. }), "{refused}");
        pretty_assertions::assert_eq!(path_of(&refused), "/n/1");
        pretty_assertions::assert_eq!(path_of(&through_text(&value).expect_err("refused as text")), "/n/1");
    }
    written_as_through_text(&token("1e-16383"));
    written_as_through_text(&token(&"9".repeat(131_072)));
}

/// No JSON number spells a NaN or an infinity, so the writer refuses one
/// where `serde_json` would write `null`.
#[test]
fn a_double_no_json_number_spells_is_refused() {
    for double in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let refused = refusal(&BTreeMap::from([("n", double)]));
        assert!(
            matches!(
                refused,
                JsonLiteralError::Number {
                    source: JsonNumberError::NotFinite { .. },
                    ..
                }
            ),
            "{refused}"
        );
        pretty_assertions::assert_eq!(path_of(&refused), "/n");
    }
}

#[test]
fn an_embedded_raw_value_is_written_in_its_canonical_spelling() {
    let raw = RawValue::from_string(r#" {"b" : 1.0, "a" : [ 1e2 ]} "#.to_owned()).expect("JSON");
    let literal = JsonLiteral::admit_value(&vec![raw]).expect("an array");
    pretty_assertions::assert_eq!(literal.text(), r#"[{"b":1,"a":[100]}]"#);
    let held = JsonLiteral::admit(r#"{"z": 1.50}"#).expect("a literal");
    pretty_assertions::assert_eq!(
        JsonLiteral::admit_value(&BTreeMap::from([("m", &held)])).expect("an object").text(),
        r#"{"m":{"z":1.5}}"#
    );
}

#[test]
fn a_repetition_inside_an_embedded_raw_value_is_refused_below_its_place() {
    let raw = RawValue::from_string(r#"{"x":{"k":1,"k":2}}"#.to_owned()).expect("JSON");
    let refused = refusal(&BTreeMap::from([("m", vec![raw])]));
    assert!(matches!(refused, JsonLiteralError::DuplicateMember { .. }), "{refused}");
    pretty_assertions::assert_eq!(path_of(&refused), "/m/0/x/k");
}

/// The shapes serde hands over are written as `serde_json` writes them.
#[test]
fn every_serde_shape_is_written_as_serde_json_writes_it() {
    #[derive(Serialize)]
    enum Shape {
        Unit,
        Newtype(i32),
        Tuple(i32, i32),
        Struct { a: i32 },
    }
    /// Bytes handed over as bytes.
    struct Bytes;
    impl Serialize for Bytes {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_bytes(&[1, 2])
        }
    }
    let shapes = (
        Shape::Unit,
        Shape::Newtype(1),
        Shape::Tuple(1, 2),
        Shape::Struct { a: 1 },
        None::<i32>,
        Some(3),
        Bytes,
        BTreeMap::from([(7, 1)]),
    );
    let written = JsonLiteral::admit_value(&shapes).expect("the shapes are admitted");
    pretty_assertions::assert_eq!(
        written.text(),
        r#"["Unit",{"Newtype":1},{"Tuple":[1,2]},{"Struct":{"a":1}},null,3,[1,2],{"7":1}]"#
    );
    written_as_through_text(&shapes);
}

/// A member named by a value other than a string is named as `serde_json`
/// quotes it.
#[test]
fn a_member_named_by_a_number_or_an_option_is_named_as_serde_json_names_it() {
    /// One member named by `name`.
    struct Named<N>(N);
    impl<N: Serialize> Serialize for Named<N> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut object = serializer.serialize_map(Some(1))?;
            object.serialize_entry(&self.0, &1)?;
            object.end()
        }
    }
    written_as_through_text(&Named(1.5_f64));
    written_as_through_text(&Named(0.1_f32));
    written_as_through_text(&Named(Some("k")));
    written_as_through_text(&Named(true));
    pretty_assertions::assert_eq!(JsonLiteral::admit_value(&Named(1.5_f64)).expect("an object").text(), r#"{"1.5":1}"#);
    assert!(serde_json::to_string(&Named(f64::NAN)).is_err());
    assert!(matches!(
        refusal(&Named(f64::NAN)),
        JsonLiteralError::Unwritable {
            source: UnwritableValue::NameNotFinite
        }
    ));
    assert!(serde_json::to_string(&Named(f32::INFINITY)).is_err());
    assert!(matches!(
        refusal(&Named(f32::INFINITY)),
        JsonLiteralError::Unwritable {
            source: UnwritableValue::NameNotFinite
        }
    ));
    assert!(serde_json::to_string(&Named(None::<&str>)).is_err());
    assert!(matches!(
        refusal(&Named(None::<&str>)),
        JsonLiteralError::Unwritable {
            source: UnwritableValue::NameNotString
        }
    ));
}

#[test]
fn a_value_with_no_json_form_is_unwritable() {
    /// A value whose serialization fails.
    struct Failing;
    impl Serialize for Failing {
        fn serialize<S: Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
            Err(SerializeError::custom("no form"))
        }
    }
    assert!(matches!(
        refusal(&vec![Failing]),
        JsonLiteralError::Unwritable {
            source: UnwritableValue::Serialization { .. }
        }
    ));
    assert!(matches!(
        refusal(&BTreeMap::from([(vec![1], 1)])),
        JsonLiteralError::Unwritable {
            source: UnwritableValue::NameNotString
        }
    ));
}

#[test]
fn the_first_refusal_is_the_one_reported() {
    let value = Members(vec![
        ("a", json!(1)),
        ("a", json!(2)),
        ("b", Value::Number("1e200000".parse().expect("a JSON number"))),
    ]);
    let refused = refusal(&value);
    assert!(matches!(refused, JsonLiteralError::DuplicateMember { .. }), "{refused}");
    pretty_assertions::assert_eq!(path_of(&refused), "/a");
}
