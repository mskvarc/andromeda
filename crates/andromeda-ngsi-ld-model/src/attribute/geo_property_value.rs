//! The value of a `GeoProperty` instance (ETSI GS CIM 009 clauses 4.7 and
//! 4.5.0).
//!
//! Clause 4.7.1 makes the value a `GeoJSON` geometry, any RFC 7946 geometry but
//! a `GeometryCollection`; clause 4.7.2 also admits the geometry written as a
//! JSON string, which is kept as written; and clause 4.5.0 uses the NGSI-LD
//! Null as the value of an element a notification, a merge or a temporal
//! evolution reports deleted.

use crate::attribute::geo_property::{TypedGeometryRefusal, typed_geometry};
use andromeda_ngsi_ld_entity::geo_value::EncodedGeometry;
use andromeda_ngsi_ld_geometry::{form::GeometryForm, geojson::GeometryError, geometry::Geometry, geometry_census::GeometryPositionLimit};
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeShape};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::{NULL_URI, is_ngsi_ld_null};
use serde::{Serialize, Serializer, ser::Error as SerializeError};
use thiserror::Error;

/// The value of one `GeoProperty` instance.
#[derive(Debug, Clone, PartialEq)]
pub enum GeoPropertyValue {
    /// A `GeoJSON` geometry, its `bbox` and foreign members kept.
    Geometry(Geometry),
    /// A geometry written as a JSON string (clause 4.7.2), kept as its text.
    Encoded(EncodedGeometry),
    /// The NGSI-LD Null: the geometry was deleted (clause 4.5.0).
    Null,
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
    #[error("the value is no GeoJSON geometry object: {0}")]
    Written(#[source] serde_json::Error),
    /// A string is no geometry clause 4.7.2 admits, or the value is neither a
    /// geometry object nor a string.
    #[error(transparent)]
    Geometry(#[from] GeometryError),
}

// Hand-written: each variant is written as the JSON value it stands for, which
// no derive expresses without buffering.
impl Serialize for GeoPropertyValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            GeoPropertyValue::Geometry(geometry) => geometry.serialize(serializer),
            GeoPropertyValue::Encoded(encoded) => serializer.serialize_str(encoded.as_str()),
            GeoPropertyValue::Null => serializer.serialize_str(NULL_URI.as_str()),
            GeoPropertyValue::Oversized(limit) => Err(SerializeError::custom(GeometryError::PositionLimit { limit: *limit })),
        }
    }
}

impl GeoPropertyValue {
    /// The `GeoProperty` value a compact node is.
    ///
    /// # Errors
    ///
    /// Refuses a geometry object that is no geometry clause 4.7.1 admits, a
    /// string that is none, and any other value.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N) -> Result<GeoPropertyValue, GeoValueRefusal> {
        match node.shape() {
            NodeShape::Geometry(form) => Ok(GeoPropertyValue::Geometry(typed(form))),
            NodeShape::String(text) if is_ngsi_ld_null(&text) => Ok(GeoPropertyValue::Null),
            NodeShape::String(text) => EncodedGeometry::parse(text.into_owned())
                .map(GeoPropertyValue::Encoded)
                .map_err(GeoValueRefusal::from),
            NodeShape::Object(_) => node
                .read_geometry()
                .map_err(GeoValueRefusal::Written)
                .and_then(|written| match written.exceeded_positions() {
                    Some(limit) => Ok(GeoPropertyValue::Oversized(limit)),
                    None => typed_geometry(written).map(GeoPropertyValue::Geometry).map_err(GeoValueRefusal::from),
                }),
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Array(_) => Err(GeoValueRefusal::Geometry(GeometryError::NotAnObject)),
        }
    }

    /// The geometry, however it was written; none for the NGSI-LD Null.
    #[must_use]
    pub const fn form(&self) -> Option<&GeometryForm> {
        match self {
            GeoPropertyValue::Geometry(geometry) => Some(geometry.form()),
            GeoPropertyValue::Encoded(encoded) => Some(encoded.form()),
            GeoPropertyValue::Null | GeoPropertyValue::Oversized(_) => None,
        }
    }
}

/// The geometry a node holds typed.
fn typed(form: &GeometryForm) -> Geometry {
    Geometry::new(form.clone())
}

#[cfg(test)]
mod tests {
    use crate::attribute::{
        geo_property::TypedGeometryRefusal,
        geo_property_value::{GeoPropertyValue, GeoValueRefusal},
    };
    use andromeda_json_literal::piece::JsonPiece;
    use andromeda_ngsi_ld_geometry::geojson::GeometryError;
    use andromeda_ngsi_ld_representation::{
        compact_node::context_reading::ContextReading,
        container_terms::ContainerTerms,
        core_term_aliases::CoreTermAliases,
    };
    use serde_json::{Value, json, value::RawValue};

    /// The text of `value` as raw JSON.
    fn raw(value: &Value) -> Box<RawValue> {
        RawValue::from_string(value.to_string()).expect("the fixture is JSON")
    }

    /// The refusal of `value` read as a `GeoProperty` value through `reading`.
    fn refusal(value: &Value, reading: ContextReading<'_>) -> GeoValueRefusal {
        let text = raw(value);
        GeoPropertyValue::from_node(reading.read(JsonPiece::new(&text))).expect_err("the value is refused")
    }

    /// ETSI GS CIM 009 v1.9.1 clause 4.4 gives `type` and `id` alone a
    /// keyword spelling in a geometry; any other keyword is refused by name,
    /// beside either spelling of `type`.
    #[test]
    fn a_geometry_holding_another_json_ld_keyword_is_refused_naming_it() {
        for (value, named) in [
            (json!({"@type": "Point", "coordinates": [1.5, 2.5], "@value": 1}), "@value"),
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
}
