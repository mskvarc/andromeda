use crate::json_value::{
    JSON_NESTING_LIMIT,
    json_tokens::{JsonToken, JsonTokens, TokenText},
};
use serde::de::IgnoredAny;
use sonic_rs::error::Category;

/// Every token of `text` rendered, or the refusal's category.
fn tokens(text: &str) -> Result<Vec<String>, Category> {
    let mut reader = JsonTokens::new(text.as_bytes());
    let mut read = Vec::new();
    while let Some(token) = reader.next_token().map_err(|error| error.classify())? {
        read.push(match token {
            JsonToken::Null => "null".to_owned(),
            JsonToken::Boolean(value) => format!("{value}"),
            JsonToken::Number(spelling) => format!("number {spelling}"),
            JsonToken::String(TokenText::Borrowed(text)) => format!("string {text}"),
            JsonToken::String(TokenText::Unescaped(text)) => format!("string* {text}"),
            JsonToken::MemberName(TokenText::Borrowed(name)) => format!("name {name}"),
            JsonToken::MemberName(TokenText::Unescaped(name)) => format!("name* {name}"),
            JsonToken::ArrayStart => "[".to_owned(),
            JsonToken::ArrayEnd => "]".to_owned(),
            JsonToken::ObjectStart => "{".to_owned(),
            JsonToken::ObjectEnd => "}".to_owned(),
        });
    }
    Ok(read)
}

#[test]
fn every_token_is_read_in_document_order() {
    pretty_assertions::assert_eq!(
        tokens(r#" {"a" : [1, true, null, "x"], "b": {}, "c": [] } "#),
        Ok([
            "{", "name a", "[", "number 1", "true", "null", "string x", "]", "name b", "{", "}", "name c", "[", "]", "}"
        ]
        .map(str::to_owned)
        .to_vec())
    );
}

#[test]
fn a_number_is_read_as_it_is_spelled() {
    for spelling in [
        "0",
        "-0",
        "1.50",
        "1E-7",
        "1e400",
        "-2.5E-400",
        "15E+299",
        "18446744073709551616",
        "123456789012345678901234567890",
    ] {
        pretty_assertions::assert_eq!(tokens(spelling), Ok(vec![format!("number {spelling}")]), "{spelling}");
    }
}

#[test]
fn a_text_written_with_an_escape_is_unescaped_and_one_without_is_borrowed() {
    pretty_assertions::assert_eq!(
        tokens(r#"{"a\"b":"c\/d","d":"e"}"#),
        Ok(["{", "name* a\"b", "string* c/d", "name d", "string e", "}"].map(str::to_owned).to_vec())
    );
}

#[test]
fn a_scalar_document_is_one_token() {
    for (text, token) in [("42", "number 42"), ("\"x\"", "string x"), ("true", "true"), ("null", "null")] {
        pretty_assertions::assert_eq!(tokens(text), Ok(vec![token.to_owned()]), "{text}");
    }
}

#[test]
fn malformed_text_is_a_syntax_or_eof_error() {
    for text in [
        "",
        "[1,",
        "[1,]",
        "{\"a\"}",
        "{\"a\":1,}",
        "{,}",
        "[1 2]",
        "nul",
        "01",
        "1.",
        "[1] x",
        "\"a",
        "{\"a\" 1}",
        "\u{feff}1",
        "\"a\u{1}\"",
    ] {
        let refused = tokens(text).expect_err(text);
        assert!(matches!(refused, Category::Syntax | Category::Eof), "{text}: {refused:?}");
    }
}

#[test]
fn invalid_utf8_inside_a_string_is_refused() {
    let mut reader = JsonTokens::new(b"[\"a\xffb\"]");
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::ArrayStart))));
    assert!(reader.next_token().is_err());
}

/// IETF RFC 8259 section 8.1: bytes that are not UTF-8, in a string value, a
/// member name, a number or after the value, are a syntax error wherever they
/// stand.
#[test]
fn bytes_that_are_not_utf8_are_a_syntax_error_wherever_they_stand() {
    for bytes in [
        &b"{\"a\":\"\xff\xfe\"}"[..],
        b"{\"\xff\":1}",
        b"[1\xff]",
        b"[\"x\xc3\"]",
        b"\"\xed\xa0\x80\"",
        b"[1] \xff",
        b"\xff",
    ] {
        let mut reader = JsonTokens::new(bytes);
        let refused = loop {
            match reader.next_token() {
                Ok(Some(_)) => {}
                Ok(None) => panic!("{bytes:?} was read whole"),
                Err(refused) => break refused,
            }
        };
        assert!(refused.is_syntax(), "{bytes:?}: {refused}");
    }
}

#[test]
fn the_deepest_nesting_the_broker_admits_is_read_and_one_more_is_refused() {
    let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let deepest = tokens(&nested(JSON_NESTING_LIMIT)).expect("the deepest admitted nesting");
    pretty_assertions::assert_eq!(deepest.len(), 2 * JSON_NESTING_LIMIT);
    pretty_assertions::assert_eq!(tokens(&nested(JSON_NESTING_LIMIT + 1)), Err(Category::Syntax));
    let objects = |depth: usize| format!("{}1{}", r#"{"a":"#.repeat(depth), "}".repeat(depth));
    assert!(tokens(&objects(JSON_NESTING_LIMIT)).is_ok());
    pretty_assertions::assert_eq!(tokens(&objects(JSON_NESTING_LIMIT + 1)), Err(Category::Syntax));
}

#[test]
fn the_refusal_of_a_container_past_the_limit_is_positioned_where_it_opens() {
    let text = "[".repeat(JSON_NESTING_LIMIT + 1);
    let mut reader = JsonTokens::new(text.as_bytes());
    let refused = loop {
        match reader.next_token() {
            Ok(Some(_)) => {}
            Ok(None) => panic!("read past the limit"),
            Err(refused) => break refused,
        }
    };
    pretty_assertions::assert_eq!((refused.line(), refused.column()), (1, JSON_NESTING_LIMIT + 1));
    assert!(reader.refused_nesting());
    let mut malformed = JsonTokens::new(b"[1,]");
    while malformed.next_token().is_ok_and(|token| token.is_some()) {}
    assert!(!malformed.refused_nesting());
}

#[test]
fn a_value_is_written_as_the_text_from_its_start_to_its_last_token() {
    let text = br#"{"c" : [ "x", {"t": 1E2} ] , "n": -0}"#;
    let mut reader = JsonTokens::new(text);
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::ObjectStart))));
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::MemberName(_)))));
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::ArrayStart))));
    let start = reader.value_start();
    while reader.depth() > 1 {
        reader.next_token().expect("a token");
    }
    pretty_assertions::assert_eq!(reader.written_since(start).ok(), Some(r#"[ "x", {"t": 1E2} ]"#));
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::MemberName(_)))));
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::Number("-0")))));
    pretty_assertions::assert_eq!(reader.written_since(reader.value_start()).ok(), Some("-0"));
}

/// A reader of text that is UTF-8 already reads it as the reader of its bytes
/// does, and hands over the same spans.
#[test]
fn a_reader_of_text_reads_as_a_reader_of_its_bytes() {
    let text = r#"{"c" : [ "x\ty", {"t": 1E2} ] , "n": -0, "é": "ü"}"#;
    let mut of_text = JsonTokens::of_text(text);
    let mut of_bytes = JsonTokens::new(text.as_bytes());
    loop {
        let read = of_text.next_token().expect("a token").map(|token| format!("{token:?}"));
        pretty_assertions::assert_eq!(read, of_bytes.next_token().expect("a token").map(|token| format!("{token:?}")));
        pretty_assertions::assert_eq!(
            of_text.written_since(of_text.value_start()).ok(),
            of_bytes.written_since(of_bytes.value_start()).ok()
        );
        if read.is_none() {
            break;
        }
    }
}

#[test]
fn the_reader_answers_nothing_after_the_end() {
    let mut reader = JsonTokens::new(b"1 ");
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::Number("1")))));
    assert!(matches!(reader.next_token(), Ok(None)));
    assert!(matches!(reader.next_token(), Ok(None)));
}

#[test]
fn a_whole_value_is_read_past_and_given_as_written() {
    let mut reader = JsonTokens::new(br#"{"a" : [1, {"b": "c"}] , "d": true}"#);
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::ObjectStart))));
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::MemberName(_)))));
    pretty_assertions::assert_eq!(reader.written_value().ok(), Some(r#"[1, {"b": "c"}]"#));
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::MemberName(_)))));
    pretty_assertions::assert_eq!(reader.written_value().ok(), Some("true"));
    assert!(matches!(reader.next_token(), Ok(Some(JsonToken::ObjectEnd))));
    assert!(reader.written_value().is_err());
}

/// The reader accepts exactly the texts sonic-rs's own validating reader
/// accepts, within the broker's nesting; a string escape naming a lone
/// surrogate, which a reader passing over the string lets through, is refused
/// as decoding the string refuses it.
#[test]
fn the_reader_accepts_exactly_what_the_json_reader_accepts() {
    for text in [
        r#""😀""#,
        r#""\u00""#,
        r#""é""#,
        "[1.e5]",
        "[-01]",
        "[1e+]",
        "[1E+2,-0.0e-0]",
        r#"{"a":1,"a":2}"#,
        r#""\/""#,
        "[ ]",
        "{ }",
        r#"  "x"  "#,
        "[1]   ",
        "nulll",
        "truee",
        "[true false]",
        r#"{"a":[}"#,
        r#"{"a"::1}"#,
        "[1,,2]",
        "[[[]]]]",
        r#"{"a":{"b":[1,{"c":null}]}}"#,
        r#""a"b"#,
        "-",
        "--1",
        "[0x10]",
        "[.5]",
        "[Infinity]",
        "[NaN]",
        "{1:2}",
        r#"{"a":1 "b":2}"#,
        "\"\t\"",
        "\"\u{7f}\"",
        "\"\u{2028}\"",
    ] {
        pretty_assertions::assert_eq!(tokens(text).is_ok(), sonic_rs::from_str::<IgnoredAny>(text).is_ok(), "{text}");
    }
    let lone = r#"["\ud800"]"#;
    assert!(sonic_rs::from_str::<Vec<String>>(lone).is_err());
    assert!(tokens(lone).is_err());
}
