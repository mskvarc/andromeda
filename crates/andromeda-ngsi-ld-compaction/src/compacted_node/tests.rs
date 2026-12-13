use crate::{
    compacted::{Compacted, CompactedObject},
    compacted_key::CompactedKey,
};
use andromeda_json_literal::{
    JsonLiteral,
    admission::JsonLiteralError,
    piece::{JsonKind, JsonPiece},
};
use andromeda_ngsi_ld_geometry::{form::GeometryForm, position::Position, written_geometry::WrittenGeometry};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::date_time::NgsiLdDateTime, uri::Uri};
use andromeda_ngsi_ld_model::attribute::{language_property::LanguageMap, object_list::RelationshipObjectList, one_or_many::OneOrMany};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_representation::compact_node::CompactNode;
use cefact_units::UnitCode;
use jsonld_syntax::NumberBuf;
use serde::{
    Deserialize,
    Deserializer,
    de::{DeserializeOwned, Visitor},
};
use sonic_rs::{Number, Value, json};
use std::{fmt, ptr, sync::Arc};

/// The compacted tree `piece` stands for, numbers in the spelling they hold.
fn tree(piece: JsonPiece<'_>) -> Compacted<'static> {
    match piece.kind() {
        JsonKind::Null => Compacted::Null,
        JsonKind::Boolean => Compacted::Boolean(piece.as_bool().expect("a boolean")),
        JsonKind::Number => Compacted::Number(piece.text().trim().parse::<NumberBuf>().expect("a number")),
        JsonKind::String => Compacted::String(Arc::from(piece.as_str().expect("a string").as_ref())),
        JsonKind::Array => Compacted::Array(piece.elements().expect("an array").into_iter().map(tree).collect()),
        JsonKind::Object => Compacted::Object(CompactedObject::of_written(
            piece
                .members()
                .expect("an object")
                .into_iter()
                .map(|(name, member)| (CompactedKey::unchecked(&name), tree(member)))
                .collect(),
        )),
    }
}

/// The tree of the JSON text `text`, numbers spelled as written.
fn parsed(text: &str) -> Compacted<'static> {
    tree(JsonPiece::read(text.as_bytes()).expect("JSON"))
}

/// The literal the text of `node` is admitted as, the node written out and
/// admitted back.
fn literal_through_text(node: &Compacted<'_>) -> Result<JsonLiteral, JsonLiteralError> {
    JsonLiteral::admit(&sonic_rs::to_string(node).expect("the node writes"))
}

/// The `T` the text of `node` decodes as.
fn decoded_through_text<T: DeserializeOwned>(node: &Compacted<'_>) -> Result<T, sonic_rs::Error> {
    sonic_rs::from_str(&sonic_rs::to_string(node).expect("the node writes"))
}

/// The literal `node` is admitted as straight from the tree.
fn literal(node: &Compacted<'_>) -> JsonLiteral {
    node.literal().expect("the node is admitted")
}

/// The `T` `node` decodes as straight from the tree.
fn decoded<T: DeserializeOwned>(node: &Compacted<'_>) -> Result<T, sonic_rs::Error> {
    node.decoded::<T>()
}

/// A Point at `longitude`, `latitude`.
fn point(longitude: f64, latitude: f64) -> GeometryForm {
    GeometryForm::Point(Position::try_new(longitude, latitude, None).expect("a position"))
}

/// A string that decodes only when it is handed over borrowed, as a UN/CEFACT
/// unit code does.
#[derive(Debug, PartialEq)]
struct BorrowedOnly(String);

impl<'de> Deserialize<'de> for BorrowedOnly {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<BorrowedOnly, D::Error> {
        /// Takes a borrowed string alone.
        struct Borrowed;
        impl<'de> Visitor<'de> for Borrowed {
            type Value = BorrowedOnly;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a borrowed string")
            }

            fn visit_borrowed_str<E>(self, text: &'de str) -> Result<BorrowedOnly, E> {
                Ok(BorrowedOnly(text.to_owned()))
            }
        }
        deserializer.deserialize_str(Borrowed)
    }
}

#[derive(Debug, Deserialize, PartialEq)]
enum Shape {
    Unit,
    Newtype(u8),
    Struct { a: u8 },
}

#[test]
fn every_literal_is_the_one_its_text_is_admitted_as() {
    let geometry = point(13.5, 52.0);
    let nodes = [
        parsed("null"),
        parsed("true"),
        parsed("5"),
        parsed("1.50"),
        parsed("1e2"),
        parsed("-0"),
        parsed(r#""tab\there \"quoted\" \u0007 é  ""#),
        parsed(r#"[1, "a", [true, null], {"b": 2.0}]"#),
        parsed(r#"{"z": {"y": [1.25e3, -4]}, "a": "x\\y"}"#),
        Compacted::Geometry(&geometry),
    ];
    for node in &nodes {
        pretty_assertions::assert_eq!(literal(node).text(), literal_through_text(node).expect("admitted").text());
    }
    pretty_assertions::assert_eq!(literal(&Compacted::Geometry(&geometry)).text(), r#"{"type":"Point","coordinates":[13.5,52]}"#);
}

/// Clause 4.6.3 keeps a number's value; each number node decodes as its text
/// does, by the JSON reader.
#[test]
fn a_number_decodes_as_its_text_does() {
    for spelling in ["5", "-7", "1.50", "1e2", "18446744073709551616", "0.100000000000000005"] {
        let node = parsed(spelling);
        pretty_assertions::assert_eq!(decoded::<Number>(&node).ok(), decoded_through_text::<Number>(&node).ok());
        pretty_assertions::assert_eq!(decoded::<JsonNumber>(&node).ok(), decoded_through_text::<JsonNumber>(&node).ok());
        pretty_assertions::assert_eq!(decoded::<f64>(&node).ok(), decoded_through_text::<f64>(&node).ok());
        pretty_assertions::assert_eq!(decoded::<u64>(&node).ok(), decoded_through_text::<u64>(&node).ok());
        pretty_assertions::assert_eq!(decoded::<i8>(&node).ok(), decoded_through_text::<i8>(&node).ok());
    }
}

#[test]
fn a_typed_member_decodes_from_the_tree_as_its_text_does() {
    let identifier = parsed(r#""urn:ngsi-ld:Vehicle:1""#);
    pretty_assertions::assert_eq!(decoded::<Identifier>(&identifier).ok(), decoded_through_text::<Identifier>(&identifier).ok());
    assert!(decoded::<Identifier>(&identifier).is_ok());

    let borrowed = parsed(r#""CEL""#);
    pretty_assertions::assert_eq!(decoded::<BorrowedOnly>(&borrowed).ok(), decoded_through_text::<BorrowedOnly>(&borrowed).ok());
    pretty_assertions::assert_eq!(decoded::<BorrowedOnly>(&borrowed).ok(), Some(BorrowedOnly("CEL".to_owned())));

    for written in [r#""2026-01-01T00:00:00Z""#, r#""2026-01-01T01:00:00.123+01:00""#, r#""not a time""#] {
        let node = parsed(written);
        pretty_assertions::assert_eq!(
            decoded::<NgsiLdDateTime>(&node).ok(),
            decoded_through_text::<NgsiLdDateTime>(&node).ok(),
            "{written}"
        );
    }
    assert!(decoded::<NgsiLdDateTime>(&parsed(r#""2026-01-01T00:00:00Z""#)).is_ok());

    for (written, decodes) in [(r#""CEL""#, true), (r#""not a code""#, false)] {
        let node = parsed(written);
        pretty_assertions::assert_eq!(decoded::<UnitCode>(&node).ok(), decoded_through_text::<UnitCode>(&node).ok(), "{written}");
        pretty_assertions::assert_eq!(decoded::<UnitCode>(&node).is_ok(), decodes, "{written}");
    }

    let objects = parsed(r#"["urn:ngsi-ld:T:1", "urn:ngsi-ld:T:2"]"#);
    pretty_assertions::assert_eq!(
        decoded::<RelationshipObjectList>(&objects).ok(),
        decoded_through_text::<RelationshipObjectList>(&objects).ok()
    );

    let languages = parsed(r#"{"en": "a", "fr": ["b", "c"], "@none": "d"}"#);
    pretty_assertions::assert_eq!(decoded::<LanguageMap>(&languages).ok(), decoded_through_text::<LanguageMap>(&languages).ok());
    assert!(decoded::<LanguageMap>(&languages).is_ok());

    for written in [r#""urn:a""#, r#"["urn:a", "urn:b"]"#] {
        let node = parsed(written);
        pretty_assertions::assert_eq!(decoded::<OneOrMany<String>>(&node).ok(), decoded_through_text::<OneOrMany<String>>(&node).ok());
    }

    for (written, expected) in [("null", None), (r#""x""#, Some("x".to_owned()))] {
        let node = parsed(written);
        pretty_assertions::assert_eq!(
            decoded::<Option<String>>(&node).ok(),
            decoded_through_text::<Option<String>>(&node).ok(),
            "{written}"
        );
        pretty_assertions::assert_eq!(decoded::<Option<String>>(&node).ok(), Some(expected), "{written}");
    }
    for written in [r#""Unit""#, r#"{"Newtype": 3}"#, r#"{"Struct": {"a": 4}}"#] {
        let node = parsed(written);
        pretty_assertions::assert_eq!(decoded::<Shape>(&node).ok(), decoded_through_text::<Shape>(&node).ok());
        assert!(decoded::<Shape>(&node).is_ok(), "{written}");
    }
    let pair = parsed("[1, 2]");
    pretty_assertions::assert_eq!(decoded::<(u8, u8)>(&pair).ok(), decoded_through_text::<(u8, u8)>(&pair).ok());
    pretty_assertions::assert_eq!(decoded::<(u8, u8)>(&pair).ok(), Some((1, 2)));
    pretty_assertions::assert_eq!(
        decoded::<Value>(&parsed(r#"{"b": [1.50, "x"], "a": null}"#)).ok(),
        decoded_through_text::<Value>(&parsed(r#"{"b": [1.50, "x"], "a": null}"#)).ok()
    );
}

/// Clause 5.2.1: no member value is JSON `null`, and a value of another kind
/// is refused as its text is.
#[test]
fn a_node_of_another_kind_is_refused_as_its_text_is() {
    for (written, decodes) in [("null", false), ("5", false), ("[1]", false), (r#"{"a": 1}"#, false), (r#""urn:a""#, true)] {
        let node = parsed(written);
        pretty_assertions::assert_eq!(decoded::<Identifier>(&node).is_ok(), decodes, "{written}");
        pretty_assertions::assert_eq!(decoded_through_text::<Identifier>(&node).is_ok(), decodes, "{written}");
    }
    assert!(decoded::<(u8, u8)>(&parsed("[1, 2, 3]")).is_err());
    assert!(decoded::<Shape>(&parsed(r#"{"Unit": null, "Newtype": 1}"#)).is_err());
    assert!(decoded::<RelationshipObjectList>(&parsed("null")).is_err());
}

/// IETF RFC 7946 section 3.1: a geometry the walk could not keep typed is read
/// from its members as its text is.
#[test]
fn a_written_geometry_is_read_from_the_tree_as_from_its_text() {
    let geometries = [
        r#"{"type": "Point", "coordinates": [13.5, 52]}"#,
        r#"{"type": "Polygon", "coordinates": [[[0, 0], [1.5, 0], [1.5, 1], [0, 0]]], "bbox": [0, 0, 1.5, 1], "name": {"b": 1.50}}"#,
    ];
    for written in geometries {
        let node = parsed(written);
        let from_tree = (&node).read_geometry().ok().map(WrittenGeometry::into_geometry);
        let from_text = sonic_rs::from_str::<WrittenGeometry>(&sonic_rs::to_string(&node).expect("written"))
            .ok()
            .map(WrittenGeometry::into_geometry);
        assert!(from_tree.is_some(), "{written}");
        pretty_assertions::assert_eq!(format!("{from_tree:?}"), format!("{from_text:?}"));
    }
    let geometry = point(13.5, 52.0);
    let typed = Compacted::Geometry(&geometry);
    let from_tree = (&typed).read_geometry().ok().map(WrittenGeometry::into_geometry);
    let from_text = sonic_rs::from_str::<WrittenGeometry>(&sonic_rs::to_string(&typed).expect("written"))
        .ok()
        .map(WrittenGeometry::into_geometry);
    assert!(from_tree.is_some());
    pretty_assertions::assert_eq!(format!("{from_tree:?}"), format!("{from_text:?}"));
}

/// JSON `null` alone is null (clause 5.2.1); nothing else is, whatever it
/// holds.
#[test]
fn only_null_is_null() {
    assert!(CompactNode::is_null(&parsed("null")));
    for written in ["[]", "{}", r#""null""#, "0", "false", "[null]"] {
        assert!(!CompactNode::is_null(&parsed(written)), "{written}");
    }
    let geometry = point(0.0, 0.0);
    assert!(!CompactNode::is_null(&Compacted::Geometry(&geometry)));
}

/// A URI the walk kept typed is the string of its stored spelling to every
/// reader, and carries the URI; a string node carries none.
#[test]
fn a_typed_uri_reads_as_the_string_it_spells_and_carries_the_uri() {
    for written in ["urn:ngsi-ld:Vehicle:1", "http://example.com:8080/a/c", "urn:ngsi-ld:Ciudad:Par\u{ed}s"] {
        let uri: Uri = written.parse().expect("a URI");
        let typed = Compacted::Uri(&uri);
        let string = Compacted::String(Arc::from(uri.as_str()));

        pretty_assertions::assert_eq!((&typed).stored_uri(), Some(&uri), "{written}");
        pretty_assertions::assert_eq!((&string).stored_uri(), None, "{written}");
        pretty_assertions::assert_eq!((&typed).text().as_deref(), Some(uri.as_str()), "{written}");
        pretty_assertions::assert_eq!(sonic_rs::to_string(&typed).ok(), sonic_rs::to_string(&string).ok(), "{written}");
        pretty_assertions::assert_eq!(literal(&typed).text(), literal(&string).text(), "{written}");
        pretty_assertions::assert_eq!(decoded::<Identifier>(&typed).ok(), decoded::<Identifier>(&string).ok(), "{written}");
        pretty_assertions::assert_eq!(decoded::<Value>(&typed).ok(), Some(json!(uri.as_str())), "{written}");
        assert!(decoded::<u32>(&typed).is_err() && decoded::<Vec<Value>>(&typed).is_err(), "{written}");
    }
}

#[test]
fn a_string_is_held_as_the_uri_it_spells_and_kept_otherwise() {
    let uri: Uri = "urn:ngsi-ld:Vehicle:1".parse().expect("a URI");
    let spelled = Compacted::String(Arc::from("urn:ngsi-ld:Vehicle:1")).carrying(&uri);
    let shortened = Compacted::String(Arc::from("ex:1")).carrying(&uri);
    let object = parsed(r#"{"id": "urn:ngsi-ld:Vehicle:1"}"#).carrying(&uri);

    assert!(matches!(spelled, Compacted::Uri(held) if ptr::eq(held, &raw const uri)));
    pretty_assertions::assert_eq!(shortened.as_str(), Some("ex:1"));
    assert!(matches!(object, Compacted::Object(_)));
}

#[test]
fn a_typed_geometry_nested_in_a_decoded_value_is_refused() {
    let geometry = point(0.0, 0.0);
    let nested = Compacted::Array(vec![Compacted::Geometry(&geometry)]);
    assert!(decoded::<Vec<Value>>(&nested).is_err());
    pretty_assertions::assert_eq!(
        decoded::<Value>(&Compacted::Geometry(&geometry)).ok(),
        Some(json!({"type": "Point", "coordinates": [0, 0]}))
    );
}
