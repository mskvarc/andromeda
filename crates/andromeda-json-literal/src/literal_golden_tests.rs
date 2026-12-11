//! Pins the canonical text a literal holds, by each way a literal is made.

use crate::JsonLiteral;
use pretty_assertions::assert_eq;

/// The text of the literal admitted from `text`, read through serde, and
/// written through `admit_value`, each or `refused`.
fn observed(text: &str) -> [String; 4] {
    let shown = |made: Result<JsonLiteral, String>| made.map_or_else(|refusal| format!("refused: {refusal}"), |literal| literal.text().to_owned());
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
            [
                r#""a\"b\\c\/d\n\t\r\b\f\u00e9\u0001\u001f é😀 \ud83d\ude00""#,
                r#""a\"b\\c/d\n\t\r\b\fé\u0001\u001f é😀 😀""#,
                r#""a\"b\\c\/d\n\t\r\b\f\u00e9\u0001\u001f é😀 \ud83d\ude00""#,
                r#""a\"b\\c\/d\n\t\r\b\f\u00e9\u0001\u001f é😀 \ud83d\ude00""#,
            ],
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
