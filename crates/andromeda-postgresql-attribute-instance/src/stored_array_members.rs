//! The scalar members of a stored array value, the values a clause 4.9 `q`
//! equality on it matches.
//!
//! A value that is not one scalar is stored as the JSON of the structured
//! value codec. When that JSON is an array (several values, a LanguageProperty
//! map, several Relationship objects) an equality matches a value the array
//! includes, so each member that is a number, a string or a boolean is one
//! value, and so is the `@value` of a member value node when it is one of
//! those. A string member is declared by the instance's `valueType` when it
//! has one, which declares every primitive member of its value (clause
//! 4.5.2), and by its own `@type` otherwise. One declared as a clause 4.6.3
//! time value, an XSD number or an `xsd:boolean` is that value; a declared
//! number beyond the decimals equals no operand and holds none. Every other
//! member (`null`, an array, a node without such a `@value`) and a value that
//! is not an array hold none.
//!
//! A JSON literal, the value object `{"@type": "@json", "@value": ...}`, holds
//! the JSON its client wrote, which is opaque data no datatype declares
//! (JSON-LD 1.1 expansion algorithm step 13.6, clause 4.5.24.2): a string it
//! holds is a String whatever the `valueType` beside it. A Property holding
//! one JSON literal alone is stored as its value object, whose values are the
//! scalar it holds or each scalar of the array it holds.
//!
//! The members are read from the stored text: a member's JSON type is fixed by
//! its first byte, a number is read at arbitrary precision so it keys as the
//! exact decimal it is, and a string is lent where the text holds it, copied
//! only when it is written with an escape.

use crate::stored_json::StoredJson;
use andromeda_json_literal::piece::{JsonPiece, JsonString};
use andromeda_ngsi_ld_lexicon::{
    datatype::{declaration::LiteralDeclaration, declared_value::DeclaredValue, primitive_literal::PrimitiveLiteral, recognised::DatatypeError},
    reference::NgsiLdReference,
    time::value::TimeValue,
};
use andromeda_ngsi_ld_number::{JsonNumber, JsonNumberError, declared_number::DeclaredNumber, json_value::json_error_text::JsonErrorText};
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::Deserialize;
use sonic_rs::LazyValue;
use std::borrow::Cow;
use thiserror::Error;

/// One scalar member of a stored array, its string borrowed from the stored
/// text.
#[derive(Debug, PartialEq)]
pub enum ArrayMember<'a> {
    /// A number, at its exact value.
    Number(JsonNumber),
    /// A string its datatype gives no other data type, unescaped: lent by the
    /// stored text unless it is written with an escape.
    Text(Cow<'a, str>),
    /// A boolean.
    Boolean(bool),
    /// A value node declared as a time value.
    Time(TimeValue),
}

/// A member node, of which `@value` and `@type` are read.
#[derive(Deserialize)]
struct ValueNode<'a> {
    /// The node's `@value`, absent on a node that has none.
    #[serde(rename = "@value", borrow)]
    value: Option<LazyValue<'a>>,
    /// The node's `@type`: one datatype IRI on a value node, an array of type
    /// IRIs on a node object; absent on a node that declares none.
    #[serde(rename = "@type", borrow)]
    declared: Option<LazyValue<'a>>,
}

impl ValueNode<'_> {
    /// The datatype IRI the node declares; none on a node declaring none and
    /// on a node object, whose `@type` is an array of type IRIs.
    fn datatype(&self) -> Result<Option<&str>, StoredArrayMemberError> {
        match &self.declared {
            Some(declared) if declared.as_raw_str().starts_with('"') => Ok(Some(sonic_rs::from_str(declared.as_raw_str())?)),
            Some(_) | None => Ok(None),
        }
    }
}

/// A stored array whose members do not read back.
#[derive(Debug, Error)]
pub enum StoredArrayMemberError {
    /// The stored text is not the JSON its codec writes.
    #[error("a stored array value does not read as JSON: {}", JsonErrorText::new(.0))]
    Json(#[from] sonic_rs::Error),
    /// A member number has no exact decimal value.
    #[error("a stored array member is not a storable number: {0}")]
    Number(#[from] JsonNumberError),
    /// A member is no value of the datatype it is declared as.
    #[error("a stored array member is no value of its declared datatype: {0}")]
    Declared(#[from] DatatypeError),
}

/// The scalar members of `json`, a value beside the `valueType`
/// `value_type`, in stored order; none when it is not an array.
///
/// # Errors
///
/// Returns [`StoredArrayMemberError`] when the stored text does not read back
/// as the JSON its codec writes, or a member is no value of the datatype it is
/// declared as.
pub fn stored_array_members<'a>(json: &'a StoredJson, value_type: Option<&NgsiLdReference>) -> Result<Vec<ArrayMember<'a>>, StoredArrayMemberError> {
    let text = json.get();
    if !text.starts_with('[') {
        return Ok(Vec::new());
    }
    JsonPiece::new(text)
        .array_elements()?
        .into_iter()
        .filter_map(|member| array_member(member.text(), value_type).transpose())
        .collect()
}

/// The scalar values `json`, the stored value of a Property holding one JSON
/// literal, holds: the scalar the literal holds, or each scalar of the array
/// it holds; none when `json` is no JSON literal.
///
/// # Errors
///
/// Returns [`StoredArrayMemberError`] when the stored text does not read back
/// as the JSON its codec writes.
pub fn stored_literal_members(json: &StoredJson) -> Result<Vec<ArrayMember<'_>>, StoredArrayMemberError> {
    let text = json.get();
    if !text.starts_with('{') {
        return Ok(Vec::new());
    }
    let node = sonic_rs::from_str::<ValueNode<'_>>(text)?;
    let (Some(keyword::JSON), Some(held)) = (node.datatype()?, node.value.as_ref()) else {
        return Ok(Vec::new());
    };
    let held = held.as_raw_cow();
    if !held.starts_with('[') {
        return Ok(scalar(held)?.into_iter().collect());
    }
    elements(held)?.into_iter().filter_map(|element| scalar(element).transpose()).collect()
}

/// The text of each element of the array `array` spans, lent where `array`
/// is.
fn elements(array: Cow<'_, str>) -> Result<Vec<Cow<'_, str>>, StoredArrayMemberError> {
    Ok(match array {
        Cow::Borrowed(array) => JsonPiece::new(array)
            .array_elements()?
            .into_iter()
            .map(|element| Cow::Borrowed(element.text()))
            .collect(),
        Cow::Owned(array) => JsonPiece::new(&array)
            .array_elements()?
            .into_iter()
            .map(|element| Cow::Owned(element.text().to_owned()))
            .collect(),
    })
}

/// The value `member` holds: itself when it is a scalar, its `@value` when it
/// is a node whose `@value` is one, read as the value `value_type` or its own
/// `@type` declares, and as itself when the node is a JSON literal.
fn array_member<'a>(member: &'a str, value_type: Option<&NgsiLdReference>) -> Result<Option<ArrayMember<'a>>, StoredArrayMemberError> {
    if !member.starts_with('{') {
        return scalar(Cow::Borrowed(member))?
            .map(|held| declared(held, None, value_type))
            .transpose()
            .map(Option::flatten);
    }
    let node = sonic_rs::from_str::<ValueNode<'a>>(member)?;
    let own_datatype = node.datatype()?;
    let held = |value: &LazyValue<'a>| scalar(value.as_raw_cow());
    if own_datatype == Some(keyword::JSON) {
        return node.value.as_ref().map(held).transpose().map(Option::flatten);
    }
    let datatype = own_datatype.and_then(|datatype| datatype.parse::<NgsiLdReference>().ok());
    node.value
        .as_ref()
        .map(held)
        .transpose()?
        .flatten()
        .map(|held| declared(held, datatype.as_ref(), value_type))
        .transpose()
        .map(Option::flatten)
}

/// The member `held` is under its own `datatype` and the `value_type` beside
/// it: a string they declare as another data type is that value, and every
/// other member is itself.
fn declared<'a>(
    held: ArrayMember<'a>,
    datatype: Option<&NgsiLdReference>,
    value_type: Option<&NgsiLdReference>,
) -> Result<Option<ArrayMember<'a>>, StoredArrayMemberError> {
    let ArrayMember::Text(text) = held else {
        return Ok(Some(held));
    };
    Ok(
        match DeclaredValue::of(LiteralDeclaration::new(datatype, value_type), PrimitiveLiteral::String(&text)).transpose()? {
            None => Some(ArrayMember::Text(text)),
            Some(DeclaredValue::Time(value)) => Some(ArrayMember::Time(value)),
            Some(DeclaredValue::Number {
                number: DeclaredNumber::Finite(number),
                ..
            }) => Some(ArrayMember::Number(number)),
            Some(DeclaredValue::Number {
                number: DeclaredNumber::NonFinite(_),
                ..
            }) => None,
            Some(DeclaredValue::Boolean(flag)) => Some(ArrayMember::Boolean(flag)),
        },
    )
}

/// The value the JSON text `text` is when it is a number, a string or a
/// boolean, a string lent where `text` is unless it is written with an escape.
///
/// The text is JSON its codec wrote, which never opens with whitespace, so its
/// first byte names its type.
fn scalar(text: Cow<'_, str>) -> Result<Option<ArrayMember<'_>>, StoredArrayMemberError> {
    match text.as_bytes().first() {
        Some(b'"') => Ok(Some(ArrayMember::Text(match text {
            Cow::Borrowed(text) => sonic_rs::from_str::<JsonString<'_>>(text)?.0,
            Cow::Owned(text) => Cow::Owned(sonic_rs::from_str::<String>(&text)?),
        }))),
        Some(b't' | b'f') => Ok(Some(ArrayMember::Boolean(sonic_rs::from_str(&text)?))),
        Some(b'-' | b'0'..=b'9') => Ok(Some(ArrayMember::Number(text.parse()?))),
        Some(_) | None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        stored_array_members::{ArrayMember, stored_array_members, stored_literal_members},
        stored_json::StoredJson,
    };
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_lexicon::time::value::TimeValueForm;
    use andromeda_ngsi_ld_number::JsonNumber;
    use pretty_assertions::{assert_eq, assert_ne};
    use std::borrow::Cow;

    fn stored(text: &str) -> StoredJson {
        StoredJson::new(RawJson::validated(text.to_owned()).expect("JSON"))
    }

    /// `member`, its string owned.
    fn owned(member: ArrayMember<'_>) -> ArrayMember<'static> {
        match member {
            ArrayMember::Text(text) => ArrayMember::Text(Cow::Owned(text.into_owned())),
            ArrayMember::Number(number) => ArrayMember::Number(number),
            ArrayMember::Boolean(flag) => ArrayMember::Boolean(flag),
            ArrayMember::Time(value) => ArrayMember::Time(value),
        }
    }

    fn members(text: &str) -> Vec<ArrayMember<'static>> {
        stored_array_members(&stored(text), None)
            .expect("the members read")
            .into_iter()
            .map(owned)
            .collect()
    }

    fn number(text: &str) -> ArrayMember<'static> {
        ArrayMember::Number(text.parse::<JsonNumber>().expect("a number"))
    }

    #[test]
    fn each_scalar_member_and_scalar_value_node_is_a_value() {
        assert_eq!(
            members(r#"[1,"a",true,{"@value":2},{"@value":"b","@language":"en"},{"@id":"urn:x"},null,[3],{"k":1},{"@value":{"k":1}}]"#),
            vec![
                number("1"),
                ArrayMember::Text("a".into()),
                ArrayMember::Boolean(true),
                number("2"),
                ArrayMember::Text("b".into()),
            ]
        );
    }

    /// Annex C.6: a value node's `@type` declares its datatype.
    #[test]
    fn a_value_node_typed_as_a_time_value_is_that_time_value() {
        let read = members(
            r#"[{"@value":"12:00:00.500Z","@type":"https://uri.etsi.org/ngsi-ld/Time"},{"@value":"2024-01-01","@type":"https://uri.etsi.org/ngsi-ld/Date"},"2024-01-01"]"#,
        );
        assert_eq!(
            read,
            vec![
                ArrayMember::Time(TimeValueForm::Time.parse("12:00:00.500Z").expect("a Time")),
                ArrayMember::Time(TimeValueForm::Date.parse("2024-01-01").expect("a Date")),
                ArrayMember::Text("2024-01-01".into()),
            ]
        );
    }

    #[test]
    fn a_value_that_is_not_an_array_holds_no_member() {
        assert_eq!(members(r#"{"k":[1,2]}"#), Vec::new());
    }

    #[test]
    fn spaced_json_reads_the_same_members() {
        assert_eq!(
            members(r#"[ 1 , "a" , { "@value" : false } ]"#),
            vec![number("1"), ArrayMember::Text("a".into()), ArrayMember::Boolean(false)]
        );
    }

    /// A number is read at its exact value, past what a double holds.
    #[test]
    fn a_member_number_is_read_exactly() {
        assert_eq!(members("[1.00]"), vec![number("1")]);
        assert_eq!(members("[0.1000000000000000000001]"), vec![number("0.1000000000000000000001")]);
        assert_ne!(members("[0.1000000000000000000001]"), vec![number("0.1")]);
    }

    /// A JSON literal is opaque data no datatype declares, so a string it
    /// holds stays a String under a `valueType` declaring a time value, and
    /// an array it holds is no member of the Property's array.
    #[test]
    fn a_json_literal_member_is_the_json_it_holds_whatever_the_value_type() {
        let date_time = "https://uri.etsi.org/ngsi-ld/DateTime".parse().expect("a reference");
        let stored = stored(r#"[{"@value":"2024-01-01T00:00:00Z","@type":"@json"},{"@value":[1],"@type":"@json"},{"@value":5,"@type":"@json"}]"#);
        let read = stored_array_members(&stored, Some(&date_time)).expect("the members read");
        assert_eq!(read, vec![ArrayMember::Text("2024-01-01T00:00:00Z".into()), number("5")]);
    }

    /// A Property holding one JSON literal holds the scalar it holds, or each
    /// scalar of the array it holds; a nested array, an object and any other
    /// stored value hold none.
    #[test]
    fn a_json_literal_holds_its_scalar_or_the_scalars_of_its_array() {
        let literal = |text: &str| {
            stored_literal_members(&stored(text))
                .expect("the members read")
                .into_iter()
                .map(owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(literal(r#"{"@value":5,"@type":"@json"}"#), vec![number("5")]);
        assert_eq!(literal(r#"{"@type":"@json","@value":"a"}"#), vec![ArrayMember::Text("a".into())]);
        assert_eq!(
            literal(r#"{"@value":[1,[2],{"a":3},true],"@type":"@json"}"#),
            vec![number("1"), ArrayMember::Boolean(true)]
        );
        assert_eq!(literal(r#"{"@value":{"@value":5},"@type":"@json"}"#), Vec::new());
        assert_eq!(literal(r#"{"@value":5}"#), Vec::new());
        assert_eq!(literal("[5]"), Vec::new());
    }

    /// The stored form of one structured value is its expanded node object,
    /// whose `@type` is an array of type IRIs: it holds no JSON literal, and
    /// as an array member no scalar.
    #[test]
    fn a_typed_node_object_holds_no_value() {
        let node = r#"{"@id":"urn:ngsi-ld:N:1","@type":["https://example.org/T"],"https://example.org/a":[{"@value":"x"}]}"#;
        assert_eq!(stored_literal_members(&stored(node)).expect("the node reads"), Vec::new());
        assert_eq!(members(r#"[{"@type":["https://example.org/T"]}]"#), Vec::new());
        assert_eq!(members(&format!("[{node},2]")), vec![number("2")]);
    }

    #[test]
    fn an_escaped_string_reads_as_its_text() {
        // The reverse solidus of the unicode escape is a format argument, so no tool rewrites the escape into the character it names.
        let text = format!(r#"["a\"b{}u00e9"]"#, '\\');
        assert_eq!(members(&text), vec![ArrayMember::Text("a\"b\u{e9}".into())]);
    }
}
