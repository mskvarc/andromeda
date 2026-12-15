//! The value of a `GeoProperty` instance (ETSI GS CIM 009 clauses 4.7 and
//! 4.5.0).
//!
//! Clause 4.7.1 makes the value a `GeoJSON` geometry, any RFC 7946 geometry but
//! a `GeometryCollection`. Clause 4.7.2 also admits the geometry written as a
//! JSON string, which is one spelling of that geometry: the string is read
//! here, where the value is admitted, by the reader an object geometry is read
//! by, and held as the geometry it encodes, its `bbox`, foreign members and
//! `id` included. Clause 4.7.1 lets a Context Source Registration use the
//! geometries it defines, so a registration's geometry written as a string is
//! read here too. Clause 4.5.0 uses the NGSI-LD Null as the value of an
//! element a notification, a merge or a temporal evolution reports deleted.

use crate::formed_string::FormedString;
use andromeda_ngsi_ld_geometry::{
    form::GeometryForm,
    geojson::GeometryError,
    geometry::Geometry,
    geometry_census::GeometryPositionLimit,
    typed_geometry_refusal::TypedGeometryRefusal,
    written_geometry::WrittenGeometry,
};
use andromeda_ngsi_ld_number::json_value::{
    json_error_text::JsonErrorText,
    text_admission::{JsonTextRefusal, admit_observed_json_text},
};
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, NodeShape},
    embedded_context_admission::{EmbeddedContext, EmbeddedContextSearch},
    string_literal::{StringForm, ValueObjectFault, value_object_text},
};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::{NULL_URI, is_ngsi_ld_null};
use serde::{Serialize, Serializer, ser::Error as SerializeError};
use thiserror::Error;

/// The value of one `GeoProperty` instance.
#[derive(Debug, Clone, PartialEq)]
pub enum GeoPropertyValue {
    /// A `GeoJSON` geometry, written as an object or as the clause 4.7.2
    /// string encoding it, its `bbox` and foreign members kept.
    Geometry(Geometry),
    /// The NGSI-LD Null: the geometry was deleted (clause 4.5.0). The Null is
    /// a string, kept in the form it is written in.
    Null(StringForm),
    /// A geometry written with more ordinates than the position limit it was
    /// read under admits; its coordinates were read no further (clause 6.3.2).
    /// A write holding one is refused before it is used.
    Oversized(GeometryPositionLimit),
}

/// Why a compact node is no `GeoProperty` value.
#[derive(Debug, Error)]
pub enum GeoValueRefusal {
    /// The geometry, written as an object or as a string, is not read as the
    /// typed geometry.
    #[error(transparent)]
    Typed(#[from] TypedGeometryRefusal),
    /// The geometry object is no `GeoJSON` geometry object the reader reads.
    #[error("the value is no GeoJSON geometry object: {}", JsonErrorText::new(.0))]
    Written(#[source] sonic_rs::Error),
    /// A string is no JSON text or encodes no object with a `type`, or the
    /// value is neither a geometry object nor a string.
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    /// A value object holds no string.
    #[error(transparent)]
    Literal(#[from] ValueObjectFault),
    /// The text of a string geometry holds what a request text may not: a
    /// string or member name the broker cannot hold, a repeated member name
    /// or a number outside the supported range.
    #[error("the string-encoded geometry is refused: {0}")]
    EncodedText(#[source] JsonTextRefusal),
    /// The text of a string geometry carries a user `@context`, which clause
    /// 5.5.7 admits only at the top level of a document.
    #[error(transparent)]
    EmbeddedContext(#[from] EmbeddedContext),
}

// Hand-written: each variant is written as the JSON value it stands for, which
// no derive expresses without buffering.
impl Serialize for GeoPropertyValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            GeoPropertyValue::Geometry(geometry) => geometry.serialize(serializer),
            GeoPropertyValue::Null(form) => FormedString::new(NULL_URI.as_str(), *form).serialize(serializer),
            GeoPropertyValue::Oversized(limit) => Err(SerializeError::custom(GeometryError::PositionLimit { limit: *limit })),
        }
    }
}

impl GeoPropertyValue {
    /// The `GeoProperty` value a compact node is. A clause 4.7.2 string and
    /// the NGSI-LD Null are strings, which a context with a default
    /// `@language` or `@direction` has compaction write as value objects
    /// (JSON-LD 1.1 API section 6.3.2): an object holding `@value` is read as
    /// the string it holds, any other object as a geometry. A string is read
    /// as [`GeoPropertyValue::from_string`] reads it, within the node's
    /// position limit.
    ///
    /// # Errors
    ///
    /// Refuses a geometry object that is no geometry clause 4.7.1 admits, a
    /// string that encodes none, a value object holding no string, and any
    /// other value.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N) -> Result<GeoPropertyValue, GeoValueRefusal> {
        let positions = node.geometry_limit();
        match node.shape() {
            NodeShape::Geometry(form) => Ok(GeoPropertyValue::Geometry(typed(form))),
            NodeShape::String(text) => GeoPropertyValue::from_string(&text, StringForm::Bare, positions),
            NodeShape::Object(members) => match value_object_text(members)? {
                Some(text) => GeoPropertyValue::from_string(&text, StringForm::ValueObject, positions),
                None => node.read_geometry().map_err(GeoValueRefusal::Written).and_then(written_value),
            },
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Array(_) => Err(GeoValueRefusal::Geometry(GeometryError::NotAnObject)),
        }
    }

    /// The value a string written in `form` is: the NGSI-LD Null, or the
    /// clause 4.7.2 geometry its text spells, read by
    /// [`WrittenGeometry::from_encoded`] with its `coordinates` read within
    /// `positions`, and taken as an object geometry is taken.
    ///
    /// # Errors
    ///
    /// Refuses a text that encodes no geometry clause 4.7.1 admits, and one
    /// holding what the text of a request may not.
    pub fn from_string(text: &str, form: StringForm, positions: Option<GeometryPositionLimit>) -> Result<GeoPropertyValue, GeoValueRefusal> {
        if is_ngsi_ld_null(text) {
            return Ok(GeoPropertyValue::Null(form));
        }
        let written = WrittenGeometry::from_encoded(text, positions)?;
        admit_encoded_text(text)?;
        written_value(written)
    }

    /// The geometry; none for the NGSI-LD Null.
    #[must_use]
    pub const fn form(&self) -> Option<&GeometryForm> {
        match self {
            GeoPropertyValue::Geometry(geometry) => Some(geometry.form()),
            GeoPropertyValue::Null(_) | GeoPropertyValue::Oversized(_) => None,
        }
    }
}

/// Admit the text of a clause 4.7.2 string as the text of a request is
/// admitted, so the string is refused wherever the same geometry written as an
/// object is. The string stands inside an attribute, below the top level of
/// its document, so a user `@context` anywhere in it is refused (clause
/// 5.5.7); one heading its own object is a keyword member, which the reader
/// refuses.
fn admit_encoded_text(text: &str) -> Result<(), GeoValueRefusal> {
    let mut search = EmbeddedContextSearch::default();
    admit_observed_json_text(text.as_bytes(), &mut search).map_err(GeoValueRefusal::EncodedText)?;
    search.found().map_or(Ok(()), |found| Err(GeoValueRefusal::EmbeddedContext(found)))
}

/// The value a written geometry is: past the position limit it was read
/// within, or the typed geometry it spells.
fn written_value(written: WrittenGeometry) -> Result<GeoPropertyValue, GeoValueRefusal> {
    match written.exceeded_positions() {
        Some(limit) => Ok(GeoPropertyValue::Oversized(limit)),
        None => written.into_typed().map(GeoPropertyValue::Geometry).map_err(GeoValueRefusal::from),
    }
}

/// The geometry a node holds typed.
fn typed(form: &GeometryForm) -> Geometry {
    Geometry::new(form.clone())
}

#[cfg(test)]
mod tests {
    use crate::attribute::geo_property_value::{GeoPropertyValue, GeoValueRefusal};
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_geometry::{geojson::GeometryError, geometry_census::GeometryPositionLimit, typed_geometry_refusal::TypedGeometryRefusal};
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use andromeda_ngsi_ld_representation::{
        compact_node::{bounded_piece::BoundedPiece, context_reading::ContextReading},
        container_terms::ContainerTerms,
        core_term_aliases::CoreTermAliases,
        string_literal::{StringForm, ValueObjectFault},
        value_budget::ValueBudget,
    };
    use sonic_rs::{Value, json};
    use std::num::NonZeroUsize;

    /// The text of `value` as raw JSON.
    fn raw(value: &Value) -> RawJson {
        RawJson::validated(value.to_string()).expect("the fixture is JSON")
    }

    /// The refusal of `value` read as a `GeoProperty` value through `reading`.
    fn refusal(value: &Value, reading: ContextReading<'_>) -> GeoValueRefusal {
        let text = raw(value);
        GeoPropertyValue::from_node(reading.read(text.piece())).expect_err("the value is refused")
    }

    /// ETSI GS CIM 009 v1.9.1 clause 4.4 gives `type` and `id` alone a
    /// keyword spelling in a geometry; any other keyword is refused by name,
    /// beside either spelling of `type`.
    #[test]
    fn a_geometry_holding_another_json_ld_keyword_is_refused_naming_it() {
        for (value, named) in [
            (json!({"@type": "Point", "coordinates": [1.5, 2.5], "@index": "a"}), "@index"),
            (json!({"type": "Point", "coordinates": [1.5, 2.5], "@graph": []}), "@graph"),
        ] {
            let GeoValueRefusal::Typed(TypedGeometryRefusal::JsonLdKeyword { keyword }) = refusal(&value, ContextReading::keyword_spellings()) else {
                panic!("{value} is refused for its keyword");
            };
            pretty_assertions::assert_eq!(AsRef::<str>::as_ref(&keyword), named, "{value}");
        }
    }

    /// Clause 4.7.2 parses the string as IETF RFC 7946 JSON, inside which no
    /// @context applies, so its type is read under `type` alone.
    #[test]
    fn a_string_geometry_written_with_a_keyword_or_an_alias_is_refused() {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("tps", "type");
        let none = ContainerTerms::none();
        for (value, reading) in [
            (
                json!(json!({"@type": "Point", "coordinates": [1.5, 2.5]}).to_string()),
                ContextReading::keyword_spellings(),
            ),
            (
                json!(json!({"tps": "Point", "coordinates": [1.5, 2.5]}).to_string()),
                ContextReading::new(&aliases, &none),
            ),
        ] {
            let refused = refusal(&value, reading);
            assert!(matches!(refused, GeoValueRefusal::Geometry(GeometryError::MissingType)), "{value}: {refused:?}");
        }
    }

    /// The value `value` reads as through the keyword spellings.
    fn read(value: &Value) -> GeoPropertyValue {
        let text = raw(value);
        GeoPropertyValue::from_node(ContextReading::keyword_spellings().read(text.piece())).expect("the value reads")
    }

    /// A Polygon with a `bbox`, an object-valued and an array-valued foreign
    /// member and an `id`, its members in the order the geometry writes them.
    fn gate() -> Value {
        json!({
            "type": "Polygon",
            "coordinates": [[[13.3, 52.4], [13.5, 52.4], [13.5, 52.6], [13.3, 52.6], [13.3, 52.4]]],
            "bbox": [13.3, 52.4, 13.5, 52.6],
            "id": "urn:ngsi-ld:Geometry:gate",
            "survey": {"by": "drone"},
            "tags": ["north", "gate"],
            "title": "gate"
        })
    }

    /// ETSI GS CIM 009 v1.9.1 clause 4.7.2 with IETF RFC 7946 sections 5 and
    /// 6.1: the string, bare or as the value object JSON-LD 1.1 API section
    /// 6.3.2 has compaction write under a default language, is the geometry
    /// it encodes, members and `id` included, and is written back as that
    /// geometry object.
    #[test]
    fn a_string_geometry_bare_or_as_a_value_object_reads_as_the_geometry_object_and_writes_it() {
        let object = gate();
        let expected = read(&object);
        assert!(matches!(expected, GeoPropertyValue::Geometry(_)), "{expected:?}");
        let text = object.to_string();
        for written in [json!(text), json!({"@value": text}), json!({"@value": text, "@language": "fr"})] {
            let read = read(&written);
            pretty_assertions::assert_eq!(read, expected, "{written}");
            pretty_assertions::assert_eq!(
                sonic_rs::to_string(&read)
                    .and_then(|text| sonic_rs::from_str::<Value>(&text))
                    .expect("serialises"),
                object,
                "{written}"
            );
        }
    }

    /// The value `value` reads as through the keyword spellings, its
    /// geometry recorded within `positions` positions.
    fn read_within(value: &Value, positions: usize) -> GeoPropertyValue {
        let text = raw(value);
        let budget = ValueBudget::new(JsonValueLimit::new(NonZeroUsize::new(1_000).expect("a positive limit")));
        let limit = GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit"));
        GeoPropertyValue::from_node(BoundedPiece::new(text.piece(), limit, &budget)).expect("the value reads")
    }

    /// Clause 6.3.2: a string past the position limit is read no further than
    /// the limit, as an object is, and is refused for its size before it is
    /// used; one within the limit reads as its geometry.
    #[test]
    fn a_string_geometry_past_the_position_limit_reads_as_oversized_as_the_object_does() {
        let line = json!({"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2], [3, 3]]});
        for written in [json!(line.to_string()), json!({"@value": line.to_string()}), line] {
            let past = read_within(&written, 3);
            assert!(matches!(past, GeoPropertyValue::Oversized(limit) if limit.get() == 3), "{written}: {past:?}");
            assert!(matches!(read_within(&written, 4), GeoPropertyValue::Geometry(_)), "{written}");
        }
    }

    /// Clause 4.7.2 parses the string as IETF RFC 7946 JSON, which names no
    /// JSON-LD keyword, so a member named by one is refused by name, `@id`
    /// among them, though an object may write `@id` for its `id` (clause 4.4).
    #[test]
    fn a_string_geometry_holding_a_keyword_member_is_refused_naming_it() {
        let text = json!({"type": "Point", "coordinates": [1.5, 2.5], "@id": "urn:ngsi-ld:Geometry:1"}).to_string();
        let refused = refusal(&json!(text), ContextReading::keyword_spellings());
        let GeoValueRefusal::Typed(TypedGeometryRefusal::GeoJsonKeyword { keyword }) = refused else {
            panic!("{text} is refused for its keyword, not {refused:?}");
        };
        pretty_assertions::assert_eq!(AsRef::<str>::as_ref(&keyword), "@id");
        assert!(matches!(
            read(&json!({"type": "Point", "coordinates": [1.5, 2.5], "@id": "urn:ngsi-ld:Geometry:1"})),
            GeoPropertyValue::Geometry(_)
        ));
    }

    /// Clause 4.7.2 accepts the string "if and only if" it parses into a JSON
    /// object that is an RFC 7946 geometry clause 4.7.1 admits.
    #[test]
    fn a_string_that_encodes_no_admitted_geometry_is_refused() {
        let reading = ContextReading::keyword_spellings;
        assert!(matches!(
            refusal(&json!("POINT(1 2)"), reading()),
            GeoValueRefusal::Geometry(GeometryError::EncodedNotJson(_))
        ));
        assert!(matches!(
            refusal(&json!("[1, 2]"), reading()),
            GeoValueRefusal::Typed(TypedGeometryRefusal::Geometry(GeometryError::NotAnObject))
        ));
        let collection = json!({"type": "GeometryCollection", "geometries": [{"type": "Point", "coordinates": [1, 2]}]}).to_string();
        assert!(matches!(
            refusal(&json!(collection), reading()),
            GeoValueRefusal::Typed(TypedGeometryRefusal::Geometry(GeometryError::GeometryCollectionUnsupported))
        ));
    }

    /// Clause 4.5.0: the NGSI-LD Null of a deleted geometry, in either form a
    /// string takes, is the Null, written back in the form it was read in.
    #[test]
    fn the_null_written_as_a_value_object_reads_as_the_null_in_that_form() {
        for (written, form) in [
            (json!("urn:ngsi-ld:null"), StringForm::Bare),
            (json!({"@value": "urn:ngsi-ld:null"}), StringForm::ValueObject),
        ] {
            let read = read(&written);
            pretty_assertions::assert_eq!(read, GeoPropertyValue::Null(form), "{written}");
            pretty_assertions::assert_eq!(
                sonic_rs::to_string(&read)
                    .and_then(|text| sonic_rs::from_str::<Value>(&text))
                    .expect("serialises"),
                written
            );
        }
    }

    /// `written` with each `#` standing for a backslash, so the escape it
    /// spells reaches the reader as written.
    fn escaped(written: &str) -> String {
        written.replace('#', "\\")
    }

    /// Clause 4.7.2 with IETF RFC 8259 section 4 and clause 5.5.7: the text
    /// of a string is admitted as a request text is, so a member named twice,
    /// a string holding U+0000 and a user `@context` below its top level are
    /// refused, as they are where the same geometry is written as an object.
    #[test]
    fn a_string_holding_what_a_request_text_may_not_is_refused_as_the_object_is() {
        for text in [
            r#"{"type":"Point","coordinates":[1,2],"x":1,"x":2}"#.to_owned(),
            r#"{"type":"Point","coordinates":[1,2],"type":"Point"}"#.to_owned(),
            escaped(r#"{"type":"Point","coordinates":[1,2],"note":"a#u0000b"}"#),
        ] {
            let refused = refusal(&json!(text), ContextReading::keyword_spellings());
            assert!(matches!(refused, GeoValueRefusal::EncodedText(_)), "{text}: {refused:?}");
        }
        let text = r#"{"type":"Point","coordinates":[1,2],"x":{"@context":{"@vocab":"https://example.org/"},"y":1}}"#;
        let refused = refusal(&json!(text), ContextReading::keyword_spellings());
        assert!(
            matches!(&refused, GeoValueRefusal::EmbeddedContext(found) if found.path.to_string() == "/x"),
            "{refused:?}"
        );
    }

    /// An object holding `@value` is a value object (JSON-LD 1.1 section
    /// 9.5), never a geometry, so one holding no string is refused as such.
    #[test]
    fn a_value_object_holding_no_string_is_refused_as_a_value_object() {
        let refused = refusal(&json!({"@value": 1}), ContextReading::keyword_spellings());
        assert!(matches!(refused, GeoValueRefusal::Literal(ValueObjectFault::ValueNotAString)), "{refused:?}");
        let refused = refusal(&json!({"@value": "urn:ngsi-ld:null", "type": "Point"}), ContextReading::keyword_spellings());
        assert!(
            matches!(&refused, GeoValueRefusal::Literal(ValueObjectFault::ForeignMember { member }) if member.as_ref() == "type"),
            "{refused:?}"
        );
    }
}
