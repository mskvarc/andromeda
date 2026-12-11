//! The value of a `GeoProperty` instance (ETSI GS CIM 009 clauses 4.7 and
//! 4.5.0).
//!
//! Clause 4.7.1 makes the value a `GeoJSON` geometry, any RFC 7946 geometry but
//! a `GeometryCollection`; clause 4.7.2 also admits the geometry written as a
//! JSON string, which is kept as written; and clause 4.5.0 uses the NGSI-LD
//! Null as the value of an element a notification, a merge or a temporal
//! evolution reports deleted.

use crate::formed_string::FormedString;
use andromeda_ngsi_ld_entity::geo_value::EncodedGeometry;
use andromeda_ngsi_ld_geometry::{
    form::GeometryForm,
    geojson::GeometryError,
    geometry::Geometry,
    geometry_census::GeometryPositionLimit,
    typed_geometry_refusal::TypedGeometryRefusal,
};
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, NodeShape},
    string_literal::{StringForm, ValueObjectFault, value_object_text},
};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::{NULL_URI, is_ngsi_ld_null};
use serde::{Serialize, Serializer, ser::Error as SerializeError};
use std::borrow::Cow;
use thiserror::Error;

/// The value of one `GeoProperty` instance.
#[derive(Debug, Clone, PartialEq)]
pub enum GeoPropertyValue {
    /// A `GeoJSON` geometry, its `bbox` and foreign members kept.
    Geometry(Geometry),
    /// A geometry written as a JSON string (clause 4.7.2), kept as its text in
    /// the form the string is written in.
    Encoded(FormedString<EncodedGeometry>),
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
    /// The geometry object is not read as the typed geometry.
    #[error(transparent)]
    Typed(#[from] TypedGeometryRefusal),
    /// The geometry object is no `GeoJSON` geometry object the reader reads.
    #[error("the value is no GeoJSON geometry object: {}", JsonErrorText::new(.0))]
    Written(#[source] sonic_rs::Error),
    /// A string is no geometry clause 4.7.2 admits, or the value is neither a
    /// geometry object nor a string.
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    /// A value object holds no string.
    #[error(transparent)]
    Literal(#[from] ValueObjectFault),
}

// Hand-written: each variant is written as the JSON value it stands for, which
// no derive expresses without buffering.
impl Serialize for GeoPropertyValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            GeoPropertyValue::Geometry(geometry) => geometry.serialize(serializer),
            GeoPropertyValue::Encoded(encoded) => encoded.serialize(serializer),
            GeoPropertyValue::Null(form) => FormedString::new(NULL_URI.as_str(), *form).serialize(serializer),
            GeoPropertyValue::Oversized(limit) => Err(SerializeError::custom(GeometryError::PositionLimit { limit: *limit })),
        }
    }
}

impl GeoPropertyValue {
    /// The `GeoProperty` value a compact node is. The clause 4.7.2 string and
    /// the NGSI-LD Null are strings, which a context with a default
    /// `@language` or `@direction` has compaction write as value objects
    /// (JSON-LD 1.1 API section 6.3.2): an object holding `@value` is read as
    /// the string it holds, any other object as a geometry.
    ///
    /// # Errors
    ///
    /// Refuses a geometry object that is no geometry clause 4.7.1 admits, a
    /// string that is none, a value object holding no string, and any other
    /// value.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N) -> Result<GeoPropertyValue, GeoValueRefusal> {
        match node.shape() {
            NodeShape::Geometry(form) => Ok(GeoPropertyValue::Geometry(typed(form))),
            NodeShape::String(text) => string_value(text, StringForm::Bare),
            NodeShape::Object(members) => match value_object_text(members)? {
                Some(text) => string_value(text, StringForm::ValueObject),
                None => node
                    .read_geometry()
                    .map_err(GeoValueRefusal::Written)
                    .and_then(|written| match written.exceeded_positions() {
                        Some(limit) => Ok(GeoPropertyValue::Oversized(limit)),
                        None => written.into_typed().map(GeoPropertyValue::Geometry).map_err(GeoValueRefusal::from),
                    }),
            },
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Array(_) => Err(GeoValueRefusal::Geometry(GeometryError::NotAnObject)),
        }
    }

    /// The geometry, however it was written; none for the NGSI-LD Null.
    #[must_use]
    pub const fn form(&self) -> Option<&GeometryForm> {
        match self {
            GeoPropertyValue::Geometry(geometry) => Some(geometry.form()),
            GeoPropertyValue::Encoded(encoded) => Some(encoded.value().form()),
            GeoPropertyValue::Null(_) | GeoPropertyValue::Oversized(_) => None,
        }
    }
}

/// The value a string written in `form` is: the NGSI-LD Null, or the clause
/// 4.7.2 geometry its text spells.
fn string_value(text: Cow<'_, str>, form: StringForm) -> Result<GeoPropertyValue, GeoValueRefusal> {
    if is_ngsi_ld_null(&text) {
        return Ok(GeoPropertyValue::Null(form));
    }
    let encoded = EncodedGeometry::parse(text.into_owned())?;
    Ok(GeoPropertyValue::Encoded(FormedString::new(encoded, form)))
}

/// The geometry a node holds typed.
fn typed(form: &GeometryForm) -> Geometry {
    Geometry::new(form.clone())
}

#[cfg(test)]
mod tests {
    use crate::attribute::geo_property_value::{GeoPropertyValue, GeoValueRefusal};
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_geometry::{geojson::GeometryError, typed_geometry_refusal::TypedGeometryRefusal};
    use andromeda_ngsi_ld_representation::{
        compact_node::context_reading::ContextReading,
        container_terms::ContainerTerms,
        core_term_aliases::CoreTermAliases,
        string_literal::{StringForm, ValueObjectFault},
    };
    use sonic_rs::{Value, json};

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

    /// JSON-LD 1.1 API section 6.3.2: under a default language, compaction
    /// writes the clause 4.7.2 string as a value object, which holds the same
    /// geometry and is written back as read.
    #[test]
    fn a_string_geometry_written_as_a_value_object_reads_as_the_string_in_that_form() {
        let geometry = json!({"type": "Point", "coordinates": [1.5, 2.5]}).to_string();
        for (written, form) in [(json!(geometry), StringForm::Bare), (json!({"@value": geometry}), StringForm::ValueObject)] {
            let read = read(&written);
            let GeoPropertyValue::Encoded(encoded) = &read else {
                panic!("{written} reads as the string form: {read:?}");
            };
            pretty_assertions::assert_eq!((encoded.value().as_str(), encoded.form()), (geometry.as_str(), form));
            pretty_assertions::assert_eq!(
                sonic_rs::to_string(&read)
                    .and_then(|text| sonic_rs::from_str::<Value>(&text))
                    .expect("serialises"),
                written
            );
        }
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
