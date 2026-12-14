//! Pins the canonical text a literal holds, by each way a literal is made.

use crate::{
    JsonLiteral,
    admission::JsonLiteralError,
    literal_fixture::{Flattened, JsonMember},
    raw_json::RawJson,
};
use andromeda_ngsi_ld_number::{json_value::JSON_NESTING_LIMIT, spelled_number::SpelledNumber};
use jstrict::{Value, parse::parse_str_value};
use pretty_assertions::assert_eq;
use serde::{Serialize, Serializer};
use std::collections::BTreeMap;

/// The text of the literal `made`, or `refused` with the refusal.
fn shown(made: Result<JsonLiteral, String>) -> String {
    made.map_or_else(|refusal| format!("refused: {refusal}"), |literal| literal.text().to_owned())
}

/// The text of the literal admitted from `text`, read through serde, and
/// written through `admit_value`, each or `refused`.
fn observed(text: &str) -> [String; 4] {
    let admitted = JsonLiteral::admit(text);
    [
        shown(admitted.as_ref().map(Clone::clone).map_err(ToString::to_string)),
        shown(sonic_rs::from_str::<JsonLiteral>(text).map_err(|error| error.to_string())),
        shown(
            admitted
                .as_ref()
                .map_err(ToString::to_string)
                .and_then(|literal| JsonLiteral::admit_value(literal).map_err(|error| error.to_string())),
        ),
        admitted.map_or_else(
            |_| String::from("refused"),
            |literal| sonic_rs::to_string(&literal).expect("a literal serializes"),
        ),
    ]
}

#[test]
fn golden_json_literal_number_spellings() {
    assert_eq!(
        ["0", "-0", "1.50", "1E3", "1e-7", "123456789012345678901234567890", "1e400"].map(observed),
        [
            ["0"; 4],
            ["0"; 4],
            ["1.5"; 4],
            ["1000"; 4],
            ["1E-7"; 4],
            ["123456789012345678901234567890"; 4],
            ["1e+400"; 4],
        ]
    );
}

#[test]
fn golden_json_literal_numbers_in_another_spelling_than_their_canonical_one() {
    assert_eq!(
        ["1.0", "1e0", "-0.0", "0.50", "100", "0.001", "0.00001", "1E-7", "-2.5e-400", "15E+299"].map(observed),
        [
            ["1"; 4],
            ["1"; 4],
            ["0"; 4],
            ["0.5"; 4],
            ["100"; 4],
            ["0.001"; 4],
            ["0.00001"; 4],
            ["1E-7"; 4],
            ["-2.5E-400"; 4],
            ["15e+299"; 4],
        ]
    );
}

/// The supported range keeps at most 131,072 digits before the decimal point
/// and 16,383 after it, so the last token on each side of a bound is kept as
/// written and the next one is refused.
#[test]
fn golden_json_literal_numbers_at_the_edges_of_the_range() {
    let integral = "9".repeat(131_072);
    let fractional = format!("0.{}", "1".repeat(16_383));
    let negative_fractional = format!("-1.{}", "1".repeat(16_383));
    let with_trailing_zeros = format!("{fractional}000");
    assert_eq!(
        [integral.as_str(), fractional.as_str(), negative_fractional.as_str(), "1e-16383"].map(observed),
        [
            [integral.as_str(); 4].map(str::to_owned),
            [fractional.as_str(); 4].map(str::to_owned),
            [negative_fractional.as_str(); 4].map(str::to_owned),
            ["1E-16383"; 4].map(str::to_owned),
        ]
    );
    assert_eq!(observed(&with_trailing_zeros), [fractional.as_str(); 4].map(str::to_owned));
    for past in [
        format!("{integral}9"),
        format!("{fractional}1"),
        String::from("1e131072"),
        String::from("1e-16384"),
    ] {
        assert!(observed(&past).iter().all(|text| text.starts_with("refused")), "{past}");
    }
}

#[test]
fn golden_json_literal_strings_and_escapes() {
    assert_eq!(
        [
            r#""plain""#,
            r#""a\"b\\c\/d\n\t\r\b\f\u00e9\u0001\u001f é😀 \ud83d\ude00""#,
            r#"{"b\n\"k":1,"\u00e9":2}"#,
        ]
        .map(observed),
        [
            [r#""plain""#; 4],
            [r#""a\"b\\c/d\n\t\r\b\fé\u0001\u001f é😀 😀""#; 4],
            [r#"{"b\n\"k":1,"é":2}"#; 4],
        ]
    );
}

#[test]
fn golden_json_literal_member_order_nesting_and_empties() {
    assert_eq!(
        [
            r#" { "b" : 1 , "a" : [ 1.0 , 2E1 , -0.0 ] , "c" : { "z" : null , "y" : true , "x" : false } } "#,
            "[[[[[[[[[[1.0]]]]]]]]]]",
            r#"{"a":{"b":{"c":{"d":{"e":{"f":{"g":{"h":{"i":{"j":[1E1,{"k":0.10}]}}}}}}}}}}"#,
            "{}",
            "[]",
            r#"{"a":{},"b":[],"c":[{}],"d":[[]]}"#,
        ]
        .map(observed),
        [
            [r#"{"b":1,"a":[1,20,0],"c":{"z":null,"y":true,"x":false}}"#; 4],
            ["[[[[[[[[[[1]]]]]]]]]]"; 4],
            [r#"{"a":{"b":{"c":{"d":{"e":{"f":{"g":{"h":{"i":{"j":[10,{"k":0.1}]}}}}}}}}}}"#; 4],
            ["{}"; 4],
            ["[]"; 4],
            [r#"{"a":{},"b":[],"c":[{}],"d":[[]]}"#; 4],
        ]
    );
}

/// The text of the literal `text` stands for, read through serde's buffer for
/// a flattened struct and from a parsed tree, both of which deliver it value
/// by value, each or `refused`.
fn delivered(text: &str) -> [String; 2] {
    let document = format!(r#"{{"json":{text}}}"#);
    let tree: sonic_rs::Value = sonic_rs::from_str(&document).expect("a tree");
    [
        shown(
            sonic_rs::from_str::<Flattened<JsonLiteral>>(&document)
                .map(|outer| outer.inner.json)
                .map_err(|error| error.to_string()),
        ),
        shown(
            sonic_rs::from_value::<JsonMember<JsonLiteral>>(&tree)
                .map(|member| member.json)
                .map_err(|error| error.to_string()),
        ),
    ]
}

#[test]
fn golden_json_literal_scalars_delivered_value_by_value() {
    assert_eq!(
        [
            "0",
            "-1",
            "18446744073709551615",
            "-9223372036854775808",
            "0.1",
            "-0.0",
            "1.5",
            "1e-7",
            "123.456",
            "1.5e300",
            "5e-324",
            "1.7976931348623157e308",
            "2.5E-10",
            "true",
            "null",
        ]
        .map(delivered),
        [
            ["0"; 2],
            ["-1"; 2],
            ["18446744073709551615"; 2],
            ["-9223372036854775808"; 2],
            ["0.1"; 2],
            ["0"; 2],
            ["1.5"; 2],
            ["1E-7"; 2],
            ["123.456"; 2],
            ["15e+299"; 2],
            ["5E-324"; 2],
            ["17976931348623157e+292"; 2],
            ["2.5E-10"; 2],
            ["true"; 2],
            ["null"; 2],
        ]
    );
}

#[test]
fn golden_json_literal_strings_and_names_delivered_value_by_value() {
    assert_eq!(
        [
            r#""a\"b\\c\/d\n\t\r\b\fé\u0001\u001f é😀 😀 ""#,
            r#"{"b\n\"k":1,"é":[2,{"\u0000":"x"}],"plain":{}}"#,
            r#"[{"a":1,"a\/b":2},[],"",{"z":[0.25,-3]}]"#,
        ]
        .map(delivered),
        [
            ["\"a\\\"b\\\\c/d\\n\\t\\r\\b\\fé\\u0001\\u001f é😀 😀\u{2028}\""; 2],
            [r#"{"b\n\"k":1,"é":[2,{"\u0000":"x"}],"plain":{}}"#; 2],
            [r#"[{"a":1,"a/b":2},[],"",{"z":[0.25,-3]}]"#; 2],
        ]
    );
}

/// Objects of more than eight members, nested and side by side, each keep
/// their own names: a name of a closed object is no repeat in the object
/// around it or in the next one.
#[test]
fn golden_json_literal_repeats_across_nested_and_neighbouring_objects_of_many_members() {
    let names = |prefix: &str| (0..10).map(|index| format!(r#""{prefix}{index}":{index}"#)).collect::<Vec<_>>().join(",");
    let (a, b) = (names("a"), names("b"));
    let refused = [
        format!(r#"{{{a},"in":{{{b}}},"b0":1}}"#),
        format!(r#"{{{a},"in":{{{b}}},"a3":1}}"#),
        format!(r#"{{{a},"in":{{{b},"b9":0}}}}"#),
        format!("[{{{a}}},{{{a}}}]"),
        format!(r#"[{{{a}}},{{{a},"a1":0}}]"#),
        format!(r#"{{{a},"in":[{{{b}}},{{{b}}}],"in2":{{{b}}},"b1":0}}"#),
        format!(r#"{{{a},"a\t":1,"in":{{{b}}},"a\u0009":2}}"#),
        format!(r#"{{"x":{{{a}}},"y":{{{a},"y":{{{b},"a0":{{{a},"a2":5}}}}}}}}"#),
    ]
    .map(|text| JsonLiteral::admit(&text).err().map(|refusal| refusal.to_string()));
    let named_twice = |path: &str| {
        Some(format!(
            "the member at {path} is named twice in its object, and IETF RFC 8259 gives a repeated member name no meaning"
        ))
    };
    assert_eq!(
        refused,
        [
            None,
            named_twice("/a3"),
            named_twice("/in/b9"),
            None,
            named_twice("/1/a1"),
            None,
            named_twice("/a\t"),
            named_twice("/y/y/a0/a2"),
        ]
    );
}

/// Every way a text fails admission, with the refusal it gets: a text that is
/// no JSON is refused for its syntax wherever a repeated name, a number out of
/// range or a nesting too deep stands before the fault.
#[test]
fn golden_json_literal_refusals() {
    let deep = |tail: &str| format!("{}1{}{tail}", "[".repeat(200), "]".repeat(200));
    let cases = [
        String::new(),
        String::from("  "),
        String::from("1 2"),
        String::from(r#"{"a":1,}"#),
        String::from("[1,]"),
        String::from(r#"{"a":[1,2}"#),
        String::from(r#"{"a":1,"a":2}"#),
        String::from(r#"{"a":1,"a":2,"#),
        String::from(r#"{"a":1,"a":2} x"#),
        String::from("[1e-16384]"),
        String::from("[1e-16384,x]"),
        deep(""),
        deep(" x"),
        String::from(r#"  "\ud800"  "#),
        String::from("\"a\tb\""),
        String::from("\u{a0}1"),
        String::from(r#"{"a" 1}"#),
        String::from(r#"[{"b":[1,{"c":1,"c":2}]},"#),
    ];
    let refused = cases.map(|text| JsonLiteral::admit(&text).err().map(|refusal| refusal.to_string()));
    let syntax = |fault: &str| Some(format!("the text is not one well-formed JSON value: {fault}"));
    let named_twice = |path: &str| {
        Some(format!(
            "the member at {path} is named twice in its object, and IETF RFC 8259 gives a repeated member name no meaning"
        ))
    };
    assert_eq!(
        refused,
        [
            syntax("EOF while parsing at line 1 column 1"),
            syntax("EOF while parsing at line 1 column 2"),
            syntax("JSON has non-whitespace trailing characters after the value at line 1 column 3"),
            syntax("expected this character to be '\"' or '}' at line 1 column 8"),
            syntax("invalid JSON value at line 1 column 4"),
            syntax("expected this character to be either a ',' or a ']' while parsing at line 1 column 9"),
            named_twice("/a"),
            syntax("EOF while parsing at line 1 column 13"),
            syntax("JSON has non-whitespace trailing characters after the value at line 1 column 15"),
            Some(String::from(
                "the JSON number at /0 is refused: the number needs more than 16383 digits after the decimal point; Andromeda stores numbers of at most 131072 digits before and 16383 digits after it"
            )),
            syntax("invalid JSON value at line 1 column 11"),
            Some(format!(
                "the value at {} nests deeper than the 127 levels a JSON text may have",
                "/0".repeat(127)
            )),
            syntax("JSON has non-whitespace trailing characters after the value at line 1 column 403"),
            syntax("invalid surrogate Unicode code point at line 1 column 7"),
            syntax("control character found while parsing a string at line 1 column 3"),
            syntax("invalid JSON value at line 1 column 1"),
            syntax("expected this character to be a ':' while parsing at line 1 column 6"),
            syntax("EOF while parsing at line 1 column 25"),
        ]
    );
}

/// A JSON-LD processor value handed over to a serializer as it holds it: the
/// members of each object in their order, each number by its spelling.
struct InHeldOrder<'a>(&'a Value);

impl Serialize for InHeldOrder<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Null => serializer.serialize_unit(),
            Value::Boolean(flag) => serializer.serialize_bool(*flag),
            Value::Number(number) => SpelledNumber(number.as_str()).serialize(serializer),
            Value::String(text) => serializer.serialize_str(text),
            Value::Array(items) => serializer.collect_seq(items.iter().map(InHeldOrder)),
            Value::Object(object) => serializer.collect_map(object.entries().iter().map(|entry| (entry.key.as_str(), InHeldOrder(&entry.value)))),
        }
    }
}

/// The text of the literal admitted from `text`, admitted from the JSON-LD
/// processor's value of `text`, and written through `admit_value` from that
/// value member by member in its order, each or `refused`.
fn made_from_the_processor_value(text: &str) -> [String; 3] {
    let value = parse_str_value(text).expect("JSON");
    [
        shown(JsonLiteral::admit(text).map_err(|refusal| refusal.to_string())),
        shown(JsonLiteral::from_processor_json(&value).map_err(|refusal| refusal.to_string())),
        shown(JsonLiteral::admit_value(&InHeldOrder(&value)).map_err(|refusal| refusal.to_string())),
    ]
}

/// The members `n00` to `n11` in an order that is not that of their names,
/// each naming the number of its place, written with the fraction
/// `fraction`.
fn scrambled(fraction: &str) -> String {
    (0..12)
        .map(|step| format!(r#""n{:02}":{}{fraction}"#, step * 7 % 12, step))
        .collect::<Vec<_>>()
        .join(",")
}

/// An object of more than eight members written out of name order keeps them
/// in that order, at the root and nested in arrays and objects, and a name an
/// inner object shares with its outer one is no repeat.
#[test]
fn golden_json_literal_objects_of_many_members_out_of_name_order() {
    let (written, admitted) = (scrambled(".50"), scrambled(".5"));
    let cases = [
        format!("{{{written}}}"),
        format!(r#"[{{"a":{{{written}}},"b":[{{{written}}}]}}]"#),
        format!(r#"{{"z":1,"n07":[0,{{"x":{{"y":{{{written}}}}}}}],"n00":{{{written}}},"n02":2}}"#),
        format!(r#"{{{written},"in":{{{written}}},"m":[{{{written}}},{{{written}}}]}}"#),
    ];
    let expected = [
        format!("{{{admitted}}}"),
        format!(r#"[{{"a":{{{admitted}}},"b":[{{{admitted}}}]}}]"#),
        format!(r#"{{"z":1,"n07":[0,{{"x":{{"y":{{{admitted}}}}}}}],"n00":{{{admitted}}},"n02":2}}"#),
        format!(r#"{{{admitted},"in":{{{admitted}}},"m":[{{{admitted}}},{{{admitted}}}]}}"#),
    ];
    assert_eq!(
        cases.map(|text| made_from_the_processor_value(&text)),
        expected.map(|text| [text.clone(), text.clone(), text])
    );
}

/// IETF RFC 8259 section 4 gives a repeated member name no meaning: a name
/// repeated in an object of more than eight members written out of name
/// order is refused where it stands, whether it repeats one of the first
/// eight names or a later one, and however deep the object stands.
#[test]
fn golden_json_literal_repeats_in_objects_of_many_members_out_of_name_order() {
    let written = scrambled("");
    let cases = [
        format!(r#"{{{written},"n00":0}}"#),
        format!(r#"{{{written},"n10":0}}"#),
        format!(r#"[0,{{"a":[{{"x":{{{written},"n05":0}}}}]}}]"#),
        format!(r#"{{"n01":1,"n03":3,"in":{{{written}}},"n03":0}}"#),
        format!(r#"{{"a":{{{written}}},"b":[[{{"c":{{{written},"n11":1}}}}]]}}"#),
        format!(r#"{{{written},"in":{{{written}}},"n04":0}}"#),
    ];
    let named_twice = |path: &str| {
        let refusal = format!("refused: the member at {path} is named twice in its object, and IETF RFC 8259 gives a repeated member name no meaning");
        [refusal.clone(), refusal.clone(), refusal]
    };
    assert_eq!(
        cases.map(|text| made_from_the_processor_value(&text)),
        [
            named_twice("/n00"),
            named_twice("/n10"),
            named_twice("/1/a/0/x/n05"),
            named_twice("/n03"),
            named_twice("/b/0/0/c/n11"),
            named_twice("/n04")
        ]
    );
}

/// Clause 4.6.3 keeps a number's mathematical value, not its spelling.
#[test]
fn golden_json_literal_numbers_respelled_from_the_processor_value() {
    let text = r#"[1.0,1e0,-0.0,0.50,1E3,1E+2,1e-7,-2.5e-400,15E+299,10000000000000000,0.000001,{"a":[120.00,1e400]}]"#;
    let admitted = r#"[1,1,0,0.5,1000,100,1E-7,-2.5E-400,15e+299,1e+16,0.000001,{"a":[120,1e+400]}]"#;
    assert_eq!(made_from_the_processor_value(text), [admitted; 3].map(str::to_owned));
}

/// A refusal deep inside arrays and objects names the path to the refused
/// value, the same however the literal is made.
#[test]
fn golden_json_literal_refusals_deep_inside_arrays_and_objects() {
    let deep = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let cases = [
        String::from(r#"[0,{"a":[1,2,{"b":[3,{"c":1e-16384}]}]}]"#),
        String::from(r#"[[{"k":1}],[{"x":[{"k":1,"j":2,"k":3}]}]]"#),
        format!(r#"{{"a":[{{"b":{}}}]}}"#, deep(JSON_NESTING_LIMIT - 3)),
        format!(r#"{{"a":[{{"b":{}}}]}}"#, deep(JSON_NESTING_LIMIT - 2)),
        format!(r#"[{{"a":1,"b":[0,0,{}]}}]"#, deep(JSON_NESTING_LIMIT - 2)),
    ];
    let refused = |refusal: &str| {
        let refusal = format!("refused: {refusal}");
        [refusal.clone(), refusal.clone(), refusal]
    };
    assert_eq!(
        cases.map(|text| made_from_the_processor_value(&text)),
        [
            refused(
                "the JSON number at /1/a/2/b/1/c is refused: the number needs more than 16383 digits after the decimal point; Andromeda stores numbers of at most 131072 digits before and 16383 digits after it"
            ),
            refused("the member at /1/0/x/0/k is named twice in its object, and IETF RFC 8259 gives a repeated member name no meaning"),
            {
                let admitted = format!(r#"{{"a":[{{"b":{}}}]}}"#, deep(JSON_NESTING_LIMIT - 3));
                [admitted.clone(), admitted.clone(), admitted]
            },
            refused(&format!(
                "the value at /a/0/b{} nests deeper than the 127 levels a JSON text may have",
                "/0".repeat(JSON_NESTING_LIMIT - 3)
            )),
            refused(&format!(
                "the value at /0/b/2{} nests deeper than the 127 levels a JSON text may have",
                "/0".repeat(JSON_NESTING_LIMIT - 3)
            )),
        ]
    );
}

/// The text of the literal each route that reads JSON text makes of `text`:
/// admission, the JSON reader, serde's buffer for a flattened struct,
/// `admit_value` handed the text as a raw value, and the JSON-LD processor's
/// value of it; each or `refused`.
fn made_from_text(text: &str) -> [String; 5] {
    [
        shown(JsonLiteral::admit(text).map_err(|refusal| refusal.to_string())),
        shown(sonic_rs::from_str::<JsonLiteral>(text).map_err(|error| error.to_string())),
        shown(
            sonic_rs::from_str::<Flattened<JsonLiteral>>(&format!(r#"{{"json":{text}}}"#))
                .map(|outer| outer.inner.json)
                .map_err(|error| error.to_string()),
        ),
        shown(JsonLiteral::admit_value(&RawJson::trusted(text)).map_err(|refusal| refusal.to_string())),
        shown(
            parse_str_value(text)
                .map_err(|error| error.to_string())
                .and_then(|value| JsonLiteral::from_processor_json(&value).map_err(|refusal| refusal.to_string())),
        ),
    ]
}

/// The JSON `\u` escape of the UTF-16 code unit `unit`, its hex digits in
/// lowercase.
fn escape(unit: u16) -> String {
    format!("\\u{unit:04x}")
}

/// The JSON `\u` escape of the UTF-16 code unit `unit`, its hex digits in
/// uppercase.
fn escape_in_uppercase(unit: u16) -> String {
    format!("\\u{unit:04X}")
}

/// The spellings JSON allows of `character` inside a string: escaped with
/// lowercase and with uppercase hex digits, one escape per UTF-16 code unit,
/// and written as itself unless the grammar reserves it.
fn spellings(character: char) -> Vec<String> {
    let mut units = [0; 2];
    let units = character.encode_utf16(&mut units);
    let lowercase: String = units.iter().map(|unit| escape(*unit)).collect();
    let uppercase: String = units.iter().map(|unit| escape_in_uppercase(*unit)).collect();
    let mut spelled = vec![lowercase, uppercase];
    if character >= ' ' && character != '"' && character != '\\' {
        spelled.push(character.to_string());
    }
    spelled
}

/// IETF RFC 8785 section 3.2.2.2 spells a string one way, whatever escapes
/// its text used: every ASCII character, and beyond it a letter, the two
/// separators JavaScript reads as line ends, the byte order mark and a
/// character outside the Basic Multilingual Plane, alone and between two
/// letters, as a string value and as a member name. Every route that makes a
/// literal gives the text an implementation of that section gives.
#[test]
fn golden_json_literal_strings_are_spelled_as_rfc_8785_spells_them() {
    let characters = (0x00_u8..=0x7F)
        .map(char::from)
        .chain(['\u{E9}', '\u{2028}', '\u{2029}', '\u{FEFF}', '\u{1F600}']);
    for character in characters {
        for (before, after) in [("", ""), ("a", "b")] {
            let string = format!("{before}{character}{after}");
            let canonical = serde_json_canonicalizer::to_string(&string).expect("the string is spelled");
            let named = format!("{{{canonical}:1}}");
            assert_eq!(JsonLiteral::string(&string).text(), canonical, "{string:?}");
            assert_eq!(
                shown(JsonLiteral::admit_value(&string).map_err(|refusal| refusal.to_string())),
                canonical,
                "{string:?}"
            );
            let members = BTreeMap::from([(string.as_str(), 1)]);
            assert_eq!(
                shown(JsonLiteral::admit_value(&members).map_err(|refusal| refusal.to_string())),
                named,
                "{string:?}"
            );
            for spelled in spellings(character) {
                let value = format!("\"{before}{spelled}{after}\"");
                assert_eq!(made_from_text(&value), [canonical.as_str(); 5].map(str::to_owned), "{value}");
                let name = format!("{{{value}:1}}");
                assert_eq!(made_from_text(&name), [named.as_str(); 5].map(str::to_owned), "{name}");
            }
        }
    }
}

/// A lone surrogate is no character (IETF RFC 8259 section 8.2 leaves its
/// meaning unpredictable), so a text escaping one is refused for its syntax
/// by every route that reads text, as a value and as a member name: by
/// admission, by the JSON reader with the refusal admission gives, and by
/// serde's buffer with the reader's own syntax error.
#[test]
fn a_lone_surrogate_is_refused_on_every_route() {
    let [high, low, letter] = [0xD800, 0xDC00, 0x0041].map(escape);
    let strings = [
        format!("\"{high}\""),
        format!("\"{low}\""),
        format!("\"x{high}y\""),
        format!("\"{high}{letter}\""),
    ];
    for text in strings.iter().flat_map(|string| [string.clone(), format!("{{{string}:1}}")]) {
        let Err(JsonLiteralError::Syntax { source }) = JsonLiteral::admit(&text) else {
            panic!("{text} is admitted or refused for another fault than its syntax");
        };
        assert!(source.is_syntax(), "{text}");
        let read = sonic_rs::from_str::<JsonLiteral>(&text).expect_err("refused");
        assert_eq!(read.to_string(), JsonLiteralError::Syntax { source }.to_string(), "{text}");
        let Err(buffered) = sonic_rs::from_str::<Flattened<JsonLiteral>>(&format!(r#"{{"json":{text}}}"#)) else {
            panic!("{text} is read through serde's buffer");
        };
        assert!(buffered.is_syntax(), "{text}");
    }
}
