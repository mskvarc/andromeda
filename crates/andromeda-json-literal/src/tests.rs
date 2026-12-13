use crate::{
    JsonLiteral,
    admission::JsonLiteralError,
    json_text::quoted,
    literal_fixture::{Flattened, JsonMember, nested_json},
    piece::{JsonKind, JsonPiece},
};
use andromeda_ngsi_ld_number::json_value::{JSON_NESTING_LIMIT, json_pointer::JsonPointerSegment};
use serde::{
    Deserialize,
    de::{
        Deserializer,
        Error as DeserializeError,
        MapAccess,
        SeqAccess,
        Visitor,
        value::{BorrowedStrDeserializer, F64Deserializer, MapAccessDeserializer, SeqAccessDeserializer, StrDeserializer, U64Deserializer},
    },
};
use std::{
    fmt,
    thread,
    time::{Duration, Instant},
};

fn literal(text: &str) -> JsonLiteral {
    JsonLiteral::admit(text).expect("an admissible literal")
}

/// Admission drops whitespace and keeps the members in written order.
#[test]
fn members_keep_their_written_order() {
    pretty_assertions::assert_eq!(literal(r#"{ "b" : 1, "a" : [ 2 , true, null ] }"#).text(), r#"{"b":1,"a":[2,true,null]}"#);
    pretty_assertions::assert_eq!(
        sonic_rs::to_string(&literal(r#"{"b":1,"a":2}"#)).expect("a written literal"),
        r#"{"b":1,"a":2}"#
    );
}

/// Clause 4.6.3 keeps a number's value, not its spelling.
#[test]
fn numbers_are_canonical() {
    pretty_assertions::assert_eq!(literal(r#"{"n":1.50}"#).text(), r#"{"n":1.5}"#);
    pretty_assertions::assert_eq!(literal(r#"{"n":1e2}"#).text(), r#"{"n":100}"#);
    pretty_assertions::assert_eq!(literal("[-0, 0.100000000000000005]").text(), "[0,0.100000000000000005]");
}

/// A number the broker cannot keep exactly is refused where it stands.
#[test]
fn a_number_out_of_range_is_refused_at_its_location() {
    let Err(JsonLiteralError::Number { path, .. }) = JsonLiteral::admit(r#"{"a":[1,1e999999999999]}"#) else {
        panic!("an out-of-range number is refused");
    };
    pretty_assertions::assert_eq!(path.to_string(), "/a/1");
}

/// IETF RFC 8259 section 4 gives a repeated member name no meaning.
#[test]
fn duplicate_member_names_are_refused() {
    let Err(JsonLiteralError::DuplicateMember { path }) = JsonLiteral::admit(r#"{"x":{"a":1,"a":2}}"#) else {
        panic!("a repeated member name is refused");
    };
    pretty_assertions::assert_eq!(
        path.segments(),
        [JsonPointerSegment::Member(Box::from("x")), JsonPointerSegment::Member(Box::from("a"))]
    );
}

/// Text that is not one JSON value is refused.
#[test]
fn malformed_text_is_refused() {
    for text in ["", "{", "[1,]", "1 2", "NaN"] {
        assert!(matches!(JsonLiteral::admit(text), Err(JsonLiteralError::Syntax { .. })), "{text}");
    }
}

/// A literal may nest as deep as any JSON text the broker reads, and no
/// deeper.
#[test]
fn nesting_is_bounded_by_the_reader_limit() {
    let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    assert!(JsonLiteral::admit(&nested(JSON_NESTING_LIMIT)).is_ok());
    assert!(matches!(
        JsonLiteral::admit(&nested(JSON_NESTING_LIMIT + 1)),
        Err(JsonLiteralError::TooDeep { .. })
    ));
}

/// IETF RFC 8259 section 4: an object is unordered; arrays are ordered.
#[test]
fn equality_ignores_member_order() {
    pretty_assertions::assert_eq!(literal(r#"{"a":1,"b":{"c":[1,2],"d":"x"}}"#), literal(r#"{"b":{"d":"x","c":[1,2]},"a":1}"#));
    assert_ne!(literal("[1,2]"), literal("[2,1]"));
    assert_ne!(literal(r#"{"a":1}"#), literal(r#"{"a":1,"b":2}"#));
    assert_ne!(literal(r#"{"a":1,"b":2}"#), literal(r#"{"a":1}"#));
}

/// Objects of many members are compared member by member in the order of
/// their names, whichever order each was written in. Sorting the members of
/// two objects of 200,000 costs a fraction of a second, where searching one
/// for every member of the other written in the opposite order makes
/// 2 x 10^10 name comparisons, minutes of work: the bound sits more than an
/// order of magnitude from each.
#[test]
fn objects_of_many_members_compare_whatever_their_order() {
    const MEMBERS: usize = 200_000;
    const BOUND: Duration = Duration::from_secs(6);
    let members = (0..MEMBERS).map(|index| format!(r#""m{index}":{index}"#)).collect::<Vec<_>>();
    let forward = literal(&format!("{{{}}}", members.join(",")));
    let backward = literal(&format!("{{{}}}", members.iter().rev().cloned().collect::<Vec<_>>().join(",")));
    let changed = literal(&format!("{{{},\"m0\":1}}", members.get(1..).unwrap_or_default().join(",")));
    let started = Instant::now();
    let same = forward == backward;
    let elapsed = started.elapsed();
    assert!(same);
    assert_ne!(forward, changed);
    assert!(elapsed < BOUND, "comparing two objects of {MEMBERS} members took {elapsed:?}");
}

/// A piece of text no literal admitted may name a member twice; its
/// comparison with another piece answers alike whichever side it stands on.
#[test]
fn a_piece_naming_a_member_twice_compares_alike_from_either_side() {
    let (twice, distinct) = (JsonPiece::new(r#"{"a":1,"a":1}"#), JsonPiece::new(r#"{"a":1,"b":2}"#));
    pretty_assertions::assert_eq!((twice == distinct, distinct == twice), (false, false));
}

/// Clause 4.6.3: `1.0` and `1` are the same number; strings compare
/// unescaped.
#[test]
fn equality_compares_numbers_by_value() {
    pretty_assertions::assert_eq!(literal("1.0"), literal("1"));
    pretty_assertions::assert_eq!(literal(r#""a""#), literal(r#""a""#));
    assert_ne!(literal("1"), literal(r#""1""#));
    assert_ne!(literal("null"), literal("false"));
}

/// A member path is read level by level from the text.
#[test]
fn a_member_path_is_read_lazily() {
    let document = literal(r#"{"a":{"b":[3]}}"#);
    let found = document.piece().member_path(["a", "b"]).expect("the member");
    pretty_assertions::assert_eq!(found.text(), "[3]");
    pretty_assertions::assert_eq!(
        found.elements().map(|elements| elements.into_iter().map(JsonPiece::text).collect::<Vec<_>>()),
        Some(vec!["3"])
    );
    assert!(document.piece().member_path(["a", "c"]).is_none());
    assert!(document.piece().member_path(["a", "b", "c"]).is_none());
    pretty_assertions::assert_eq!(found.to_literal().expect("an admitted piece is admitted again"), literal("[3]"));
}

/// A name written twice is found written last, a name written with an escape
/// is found by its characters, and text that is no JSON object, even past the
/// member asked for, finds none.
#[test]
fn golden_members_found_by_name() {
    let found = |text: &'static str, name: &str| JsonPiece::new(text).member(name).map(JsonPiece::text);
    pretty_assertions::assert_eq!(
        [
            found(r#"{"a":1,"b":[2],"a":{"c":3}}"#, "a"),
            found(r#"{"a":1,"b":[2],"a":{"c":3}}"#, "b"),
            found(r#"{ "a\n\"" : "x" , "a" : 2 }"#, "a\n\""),
            found(r#"{"a":1}"#, "a"),
            found(r#"{"a":1}"#, "c"),
            found("{}", "a"),
            found(r#"[{"a":1}]"#, "a"),
            found(r#""a""#, "a"),
            found(r#"{"a":1,"b":}"#, "a"),
            found(r#"{"a":1} x"#, "a"),
            found(r#"{"a":1,"b":[1,}"#, "a"),
        ],
        [
            Some(r#"{"c":3}"#),
            Some("[2]"),
            Some(r#""x""#),
            Some("1"),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        ]
    );
    let path = |text: &'static str, names: &[&str]| JsonPiece::new(text).member_path(names.iter().copied()).map(JsonPiece::text);
    pretty_assertions::assert_eq!(
        [
            path(r#"{"a":{"b":{"c":[1]},"b":{"c":2}}}"#, &["a", "b", "c"]),
            path(r#"{"a":{"b":1}}"#, &[]),
            path(r#"{"a":{"b":1}}"#, &["a", "b", "c"]),
        ],
        [Some("2"), Some(r#"{"a":{"b":1}}"#), None]
    );
}

/// A scalar takes no level; each array or object one more than its deepest
/// content.
#[test]
fn levels_count_the_containers_of_the_deepest_branch() {
    pretty_assertions::assert_eq!(literal("1").piece().levels(), 0);
    pretty_assertions::assert_eq!(literal("[]").piece().levels(), 1);
    pretty_assertions::assert_eq!(literal(r#"{"a":[1,{"b":[]}],"c":2}"#).piece().levels(), 4);
}

#[test]
fn golden_levels_of_literals_of_every_shape() {
    let nested = nested_json(100).expect("the literal is written");
    let deepest = format!("{}1{}", "[".repeat(JSON_NESTING_LIMIT), "]".repeat(JSON_NESTING_LIMIT));
    pretty_assertions::assert_eq!(
        [
            "1",
            r#""s""#,
            "[]",
            "{}",
            "[[],[[]]]",
            r#"{"a\n":{"b":[{"c":{}}]}}"#,
            r#"[1,{"a":[[2]]},3]"#,
            nested.as_str(),
            deepest.as_str(),
        ]
        .map(|text| literal(text).piece().levels()),
        [0, 0, 1, 1, 3, 5, 4, 4, JSON_NESTING_LIMIT]
    );
}

/// Each kind reads as itself and as nothing else.
#[test]
fn a_piece_reads_as_its_kind() {
    let document = literal(r#"{"s":"t\"x","n":-2.5,"b":false,"z":null}"#);
    let member = |name: &str| document.piece().member(name).expect("the member");
    pretty_assertions::assert_eq!(member("s").as_str().as_deref(), Some("t\"x"));
    pretty_assertions::assert_eq!(member("n").as_number().map(|number| number.to_string()), Some("-2.5".to_owned()));
    pretty_assertions::assert_eq!(member("b").as_bool(), Some(false));
    pretty_assertions::assert_eq!(member("z").kind(), JsonKind::Null);
    assert!(member("s").as_number().is_none() && member("n").as_str().is_none() && member("z").as_bool().is_none());
    assert!(member("s").members().is_none() && member("s").elements().is_none());
}

/// IETF RFC 7396 with the NGSI-LD Null in place of `null`.
#[test]
fn merge_patch_follows_rfc_7396() {
    let merged = literal(r#"{"a":1,"b":{"c":2}}"#)
        .merged(&literal(r#"{"b":{"c":"urn:ngsi-ld:null","d":3}}"#))
        .expect("a merged literal");
    pretty_assertions::assert_eq!(merged.text(), r#"{"a":1,"b":{"d":3}}"#);
}

/// Clause 5.5.12 removes the member the patch set to the NGSI-LD Null and
/// leaves every other one alone, including a genuine JSON `null`, which is
/// data rather than a deletion (clause 4.5.0).
#[test]
fn a_member_set_to_the_null_sentinel_is_removed_and_the_rest_survive() {
    let stored = literal(r#"{"id":"some-id","type":"some-type","null":null,"anythingElse":"anything-else"}"#);
    let merged = stored.merged(&literal(r#"{"anythingElse":"urn:ngsi-ld:null"}"#)).expect("a merged literal");
    pretty_assertions::assert_eq!(merged.text(), r#"{"id":"some-id","type":"some-type","null":null}"#);
}

/// A member the patch names is replaced, one it omits survives, and one only
/// the patch names follows the target's members.
#[test]
fn a_named_member_is_replaced_and_an_omitted_one_survives() {
    let merged = literal(r#"{"id":"some-id","kept":1}"#)
        .merged(&literal(r#"{"added":true,"id":"another-id"}"#))
        .expect("a merged literal");
    pretty_assertions::assert_eq!(merged.text(), r#"{"id":"another-id","kept":1,"added":true}"#);
}

/// Clause 4.5.0: a JSON `null` in the patch is written as data.
#[test]
fn a_json_null_in_the_patch_is_written_as_data() {
    let merged = literal(r#"{"present":1}"#).merged(&literal(r#"{"present":null}"#)).expect("a merged literal");
    pretty_assertions::assert_eq!(merged.text(), r#"{"present":null}"#);
}

/// IETF RFC 7396 section 2 recurses into an object the target lacks, so a
/// Null nested under a new member is dropped.
#[test]
fn a_null_nested_under_a_member_the_target_lacks_is_dropped() {
    let merged = literal(r#"{"kept":1}"#)
        .merged(&literal(r#"{"added":{"a":2,"b":"urn:ngsi-ld:null"}}"#))
        .expect("a merged literal");
    pretty_assertions::assert_eq!(merged.text(), r#"{"kept":1,"added":{"a":2}}"#);
}

/// A patch that is not an object replaces the target, and a target that is
/// not an object is replaced by the patch's own object.
#[test]
fn a_non_object_on_either_side_replaces_rather_than_merges() {
    pretty_assertions::assert_eq!(
        literal("[1,2,3]").merged(&literal(r#"{"a":1}"#)).expect("a merged literal").text(),
        r#"{"a":1}"#
    );
    pretty_assertions::assert_eq!(literal(r#"{"a":1}"#).merged(&literal("[4,5]")).expect("a merged literal").text(), "[4,5]");
}

/// A literal merged into nothing loses the members set to the NGSI-LD Null,
/// at any depth of nested objects.
#[test]
fn a_settled_literal_leaves_its_deletions_out() {
    let settled = literal(r#"{"a":1,"b":"urn:ngsi-ld:null","c":{"d":"urn:ngsi-ld:null","e":null}}"#)
        .settled()
        .expect("a settled literal");
    pretty_assertions::assert_eq!(settled.text(), r#"{"a":1,"c":{"e":null}}"#);
    pretty_assertions::assert_eq!(
        literal(r#"["urn:ngsi-ld:null"]"#).settled().expect("a settled literal").text(),
        r#"["urn:ngsi-ld:null"]"#
    );
}

/// A merged literal is held without a check of its own, so its text is the
/// text admitting it gives: names written with escapes, nested objects,
/// numbers and strings carried from both sides.
#[test]
fn a_merged_literal_is_the_literal_its_text_admits() {
    let cases = [
        (
            r#"{"a\"b":1,"c":{"d":[1.5,"x\ny"],"e":"urn:ngsi-ld:null"}}"#,
            r#"{"c":{"e":{"f":2},"d":null},"g\u0007":"z"}"#,
        ),
        (r#"{"kept":1}"#, r#"{"added":{"a":2,"b":"urn:ngsi-ld:null"}}"#),
        ("[1,2]", r#"{"a":{"b":"é"}}"#),
        (r#"{"a":1}"#, r#""text""#),
    ];
    for (target, patch) in cases {
        let merged = literal(target).merged(&literal(patch)).expect("a merged literal");
        pretty_assertions::assert_eq!(merged, JsonLiteral::admit(merged.text()).expect("the merged text admits"), "{target} {patch}");
    }
}

/// A string literal is held without a check of its own, so its text is the
/// text admitting the quoted string gives.
#[test]
fn a_string_literal_is_the_literal_its_quoted_text_admits() {
    for text in ["", "plain", "a\"b\\c\n\u{1}\u{1F}é😀\u{2028}", "urn:ngsi-ld:null"] {
        let string = JsonLiteral::string(text);
        pretty_assertions::assert_eq!(string, JsonLiteral::admit(string.text()).expect("the quoted text admits"), "{text:?}");
        pretty_assertions::assert_eq!(string.text(), quoted(text));
    }
}

/// Clause 5.5.4: the Null under some member is found at any depth and
/// through arrays; a JSON `null` is data.
#[test]
fn a_sentinel_under_some_member_is_found_at_any_depth() {
    assert!(literal(r#"{"a":{"b":[{"c":"urn:ngsi-ld:null"}]}}"#).carries_null_sentinel_under_a_key());
    assert!(literal(r#"[{"c":["urn:ngsi-ld:null"]}]"#).carries_null_sentinel_under_a_key());
    assert!(!literal(r#"{"a":null}"#).carries_null_sentinel_under_a_key());
    assert!(!literal(r#"["urn:ngsi-ld:null"]"#).carries_null_sentinel_under_a_key());
}

/// The literal being the Null is the clause 4.5.24.2 deletion encoding, not
/// the nested prohibition.
#[test]
fn the_whole_value_being_the_sentinel_is_not_the_nested_prohibition() {
    let sentinel = literal(r#""urn:ngsi-ld:null""#);
    assert!(sentinel.is_null_sentinel());
    assert!(!sentinel.carries_null_sentinel_under_a_key());
    assert!(!literal("null").is_null_sentinel());
}

/// What is read back is what was admitted, and what is written is the text.
#[test]
fn a_literal_round_trips_through_serde_as_its_text() {
    let read: JsonLiteral = sonic_rs::from_str(r#" {"a" : [1.50, "x"]} "#).expect("a literal");
    pretty_assertions::assert_eq!(read.text(), r#"{"a":[1.5,"x"]}"#);
    pretty_assertions::assert_eq!(sonic_rs::to_string(&read).expect("a written literal"), read.text());
    assert!(sonic_rs::from_str::<JsonLiteral>(r#"{"a":1,"a":2}"#).is_err());
}

/// A literal read from its text keeps every number exact; one read through
/// serde's buffered content, as a flattened struct or a tagged enum reads it,
/// or from a parsed tree, is transcribed from the values the buffer holds, the
/// same literal for every number a double or a 64-bit integer holds.
#[test]
fn a_literal_is_read_from_any_deserializer() {
    let exact = r#"{"json": {"n": 0.100000000000000005, "big": 123456789012345678901234567890, "huge": 1e400}}"#;
    pretty_assertions::assert_eq!(
        sonic_rs::from_str::<JsonMember<JsonLiteral>>(exact).expect("a literal").json.text(),
        r#"{"n":0.100000000000000005,"big":123456789012345678901234567890,"huge":1e+400}"#
    );
    let text = r#"{"json": {"n": 0.5, "big": -9223372036854775808, "a": [true, null, "x"], "e": {}}}"#;
    let expected = r#"{"n":0.5,"big":-9223372036854775808,"a":[true,null,"x"],"e":{}}"#;
    pretty_assertions::assert_eq!(
        sonic_rs::from_str::<Flattened<JsonLiteral>>(text)
            .expect("a flattened literal")
            .inner
            .json
            .text(),
        expected
    );
    let tree: sonic_rs::Value = sonic_rs::from_str(text).expect("a tree");
    pretty_assertions::assert_eq!(
        sonic_rs::from_value::<JsonMember<JsonLiteral>>(&tree).expect("a literal from a tree").json,
        literal(expected)
    );
}

/// A literal is written as its text, verbatim, and read back from that text as
/// the same literal of the same text, member order and number spellings
/// kept, alone and as a field of a derived struct.
#[test]
fn a_literal_round_trips_through_the_json_reader_and_writer_alone_and_as_a_field() {
    /// A document carrying a literal among other members.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Carrier {
        /// A member before the literal.
        before: String,
        /// The literal.
        json: JsonLiteral,
        /// A member after the literal.
        after: u8,
    }
    for text in [
        r#"{"z":1,"a":[1.5,-2.5E-400,123456789012345678901234567890,1e+400],"m":{"y":null,"x":true},"s":"a\"b\\c\nd é😀"}"#,
        r#"[{},[],"",0]"#,
        r#""plain""#,
        "18446744073709551616",
    ] {
        let original = literal(text);
        pretty_assertions::assert_eq!(original.text(), text);
        let written = sonic_rs::to_string(&original).expect("a written literal");
        pretty_assertions::assert_eq!(written, text);
        let read = sonic_rs::from_slice::<JsonLiteral>(written.as_bytes()).expect("the literal reads back");
        pretty_assertions::assert_eq!(read.text(), text);
        let carried = sonic_rs::to_string(&Carrier {
            before: "b".to_owned(),
            json: original,
            after: 7,
        })
        .expect("a carrier");
        pretty_assertions::assert_eq!(carried, format!(r#"{{"before":"b","json":{text},"after":7}}"#));
        let read_back = sonic_rs::from_slice::<Carrier>(carried.as_bytes()).expect("the carrier reads back");
        pretty_assertions::assert_eq!((read_back.before.as_str(), read_back.json.text(), read_back.after), ("b", text, 7));
    }
}

/// A string written with an escape the JSON grammar does not need is admitted
/// as written, and read through the JSON reader it is written again from its
/// characters, as a transcription of the value writes it: both are the same
/// literal.
#[test]
fn a_string_read_through_the_json_reader_is_written_again_from_its_characters() {
    let text = r#"{"s":"a\/b\tc"}"#;
    let admitted = literal(text);
    pretty_assertions::assert_eq!(admitted.text(), text);
    let read = sonic_rs::from_str::<JsonLiteral>(text).expect("a literal");
    pretty_assertions::assert_eq!(read.text(), r#"{"s":"a/b\tc"}"#);
    pretty_assertions::assert_eq!(read, admitted);
}

/// The processor's own JSON type is built from the text and read back into
/// an equal literal.
#[test]
fn a_literal_round_trips_through_the_processor_json() {
    let original = literal(r#"{"b":[1,{"c":null}],"a":"x"}"#);
    let processor = original.to_processor_json().expect("processor JSON");
    pretty_assertions::assert_eq!(JsonLiteral::from_processor_json(&processor).expect("a literal"), original);
}

/// The literal is one heap string however deep it nests, so cloning and
/// dropping it needs no stack in proportion to its depth.
#[test]
fn a_deep_literal_drops_on_a_small_stack() {
    let deep = literal(&format!("{}{}", "[".repeat(JSON_NESTING_LIMIT), "]".repeat(JSON_NESTING_LIMIT)));
    let handle = thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let copy = deep.clone();
            drop(deep);
            copy.text().len()
        })
        .expect("a thread");
    pretty_assertions::assert_eq!(handle.join().expect("the thread finishes"), 2 * JSON_NESTING_LIMIT);
}

/// A value handed on by a visitor that already opened it, the way a reader
/// telling one kind of value from the others hands the rest to the type it
/// wraps.
struct HandedOn(JsonLiteral);

impl<'de> Deserialize<'de> for HandedOn {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<HandedOn, D::Error> {
        deserializer.deserialize_any(HandedOnVisitor)
    }
}

/// Hands every value on to a literal through serde's value deserializers.
struct HandedOnVisitor;

impl<'de> Visitor<'de> for HandedOnVisitor {
    type Value = HandedOn;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_f64<E: DeserializeError>(self, value: f64) -> Result<HandedOn, E> {
        JsonLiteral::deserialize(F64Deserializer::new(value)).map(HandedOn)
    }

    fn visit_u64<E: DeserializeError>(self, value: u64) -> Result<HandedOn, E> {
        JsonLiteral::deserialize(U64Deserializer::new(value)).map(HandedOn)
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<HandedOn, E> {
        JsonLiteral::deserialize(StrDeserializer::new(text)).map(HandedOn)
    }

    fn visit_borrowed_str<E: DeserializeError>(self, text: &'de str) -> Result<HandedOn, E> {
        JsonLiteral::deserialize(BorrowedStrDeserializer::new(text)).map(HandedOn)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, elements: A) -> Result<HandedOn, A::Error> {
        JsonLiteral::deserialize(SeqAccessDeserializer::new(elements)).map(HandedOn)
    }

    fn visit_map<A: MapAccess<'de>>(self, members: A) -> Result<HandedOn, A::Error> {
        JsonLiteral::deserialize(MapAccessDeserializer::new(members)).map(HandedOn)
    }
}

/// A literal handed an object or an array a visitor already opened reads
/// each member and element as written, every number exact; a string or a
/// number handed on alone is that string or that number, never JSON text.
#[test]
fn a_literal_handed_on_by_a_visitor_that_opened_it_reads_as_written() {
    let read = |text: &str| sonic_rs::from_str::<HandedOn>(text).expect("a literal").0.text().to_owned();
    pretty_assertions::assert_eq!(
        read(r#"{"street": 1.50, "n": 123456789012345678901234567890, "e": 1e400, "s": "5", "z": null, "o": {"k": [2.0]}}"#),
        r#"{"street":1.5,"n":123456789012345678901234567890,"e":1e+400,"s":"5","z":null,"o":{"k":[2]}}"#
    );
    pretty_assertions::assert_eq!(read("[1.50, 123456789012345678901234567890]"), "[1.5,123456789012345678901234567890]");
    pretty_assertions::assert_eq!(read(r#""5""#), r#""5""#);
    pretty_assertions::assert_eq!(read(r#""[1]""#), r#""[1]""#);
    pretty_assertions::assert_eq!(read(r#""tab\there""#), r#""tab\there""#);
    pretty_assertions::assert_eq!(read("21.5"), "21.5");
    pretty_assertions::assert_eq!(read("7"), "7");
    assert!(sonic_rs::from_str::<HandedOn>(r#"{"k":1,"k":2}"#).is_err());
}

/// A literal nesting as deep as the broker admits, an object chain and an
/// array chain, is admitted in a pass that needs no stack in proportion to its
/// depth.
#[test]
fn the_deepest_literal_is_admitted_on_a_small_stack() {
    let objects = format!("{}1{}", r#"{"a":"#.repeat(JSON_NESTING_LIMIT), "}".repeat(JSON_NESTING_LIMIT));
    let arrays = format!("{}{}", "[".repeat(JSON_NESTING_LIMIT), "]".repeat(JSON_NESTING_LIMIT));
    let handle = thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            [
                JsonLiteral::admit(&objects).map(|literal| literal.text().len()),
                JsonLiteral::admit(&arrays).map(|literal| literal.text().len()),
            ]
        })
        .expect("a thread");
    let [objects, arrays] = handle.join().expect("the thread finishes");
    pretty_assertions::assert_eq!(objects.ok(), Some(6 * JSON_NESTING_LIMIT + 1));
    pretty_assertions::assert_eq!(arrays.ok(), Some(2 * JSON_NESTING_LIMIT));
}

/// IETF RFC 8259 section 8.1: a JSON text is UTF-8 throughout. Bytes that are
/// not, in a string the reader passes over, in a member name or anywhere in a
/// value read as written, are refused as a syntax error.
#[test]
fn bytes_that_are_not_utf8_are_refused_wherever_they_stand() {
    for bytes in [
        &b"{\"a\":\"\xff\xfe\"}"[..],
        b"{\"\xff\":1}",
        b"[1,\"x\xc3\"]",
        b"\"\xed\xa0\x80\"",
        b"[1] \xff",
    ] {
        let refused = JsonPiece::read(bytes).expect_err("not UTF-8");
        assert!(refused.is_syntax(), "{refused}");
    }
    pretty_assertions::assert_eq!(JsonPiece::read("{\"a\":\"é\"}".as_bytes()).map(JsonPiece::text).ok(), Some("{\"a\":\"é\"}"));
}
