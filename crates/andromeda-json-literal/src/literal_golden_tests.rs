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
