//! Pins the RFC 8785 bytes of a stored `@context` document and the identifier they derive.

use crate::{canonical_document::CanonicalContextDocument, insertion_policy::ContentIdentity};
use andromeda_json_literal::JsonLiteral;
use pretty_assertions::assert_eq;

fn observed(text: &str) -> [String; 2] {
    let document = JsonLiteral::admit(text).expect("valid JSON");
    let canonical = String::from_utf8(CanonicalContextDocument::of(&document).expect("a canonical form").as_bytes().to_vec()).expect("UTF-8");
    let identifier = match ContentIdentity::of(&document).expect("an identity") {
        ContentIdentity::Derived { identifier, .. } => identifier.to_string(),
        ContentIdentity::Unshareable => String::from("unshareable"),
    };
    [canonical, identifier]
}

#[test]
fn golden_canonical_context_numbers_written_in_five_spellings() {
    assert_eq!(
        observed(r#"{"@context":{"a":1,"b":1.0,"c":1E2,"d":1e-7,"e":0.1}}"#),
        [
            r#"{"@context":{"a":1,"b":1,"c":100,"d":1e-7,"e":0.1}}"#,
            "urn:ngsi-ld:JsonLdContext:709a307c-ac38-551b-9de4-175864c285cc"
        ]
    );
}

#[test]
fn golden_canonical_context_strings_with_escapes_and_non_ascii() {
    assert_eq!(
        observed(r#"{"@context":{"s":"é\n\"😀\ud83d\ude00","t":"\u00e9\t\\/"}}"#),
        [
            r#"{"@context":{"s":"é\n\"😀😀","t":"é\t\\/"}}"#,
            "urn:ngsi-ld:JsonLdContext:69c36c11-e651-50b3-b5a7-d7967be397e6"
        ]
    );
}

#[test]
fn golden_canonical_context_members_in_non_sorted_order() {
    assert_eq!(
        observed(r#"{"@context":{"z":"https://e.org/z","a":"https://e.org/a","m":{"y":1,"b":2,"É":3,"aa":4}}}"#),
        [
            r#"{"@context":{"a":"https://e.org/a","m":{"aa":4,"b":2,"y":1,"É":3},"z":"https://e.org/z"}}"#,
            "urn:ngsi-ld:JsonLdContext:8eccc89b-fa6e-5586-880a-70b94661a3e2"
        ]
    );
}

#[test]
fn golden_canonical_context_nested_arrays_and_objects() {
    assert_eq!(
        observed(r#"{"@context":[{"a":[[1,2],[3,[4,{"k":null}]]],"t":true,"f":false,"o":{"p":{"q":[]}},"e":{}}]}"#),
        [
            r#"{"@context":[{"a":[[1,2],[3,[4,{"k":null}]]],"e":{},"f":false,"o":{"p":{"q":[]}},"t":true}]}"#,
            "urn:ngsi-ld:JsonLdContext:d9db58ac-8220-50ef-b353-5da661a1c80d"
        ]
    );
}

#[test]
fn golden_canonical_context_array_of_two_contexts() {
    assert_eq!(
        observed(r#"["https://e.org/a.jsonld",{"x":"https://e.org/x"}]"#),
        [
            r#"["https://e.org/a.jsonld",{"x":"https://e.org/x"}]"#,
            "urn:ngsi-ld:JsonLdContext:0a65fb93-9796-5c4e-bd0f-e31b455c89b3"
        ]
    );
}
