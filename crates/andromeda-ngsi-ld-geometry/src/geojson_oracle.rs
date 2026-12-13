//! The `geojson` crate's reading of a geometry, kept as the oracle the compact
//! reading is compared against.
//!
//! Every write path reads a geometry in place (see [`crate::written_geometry`]);
//! this reading decodes it through the `geojson` crate first and is never used
//! outside the tests, which assert that both accept the same geometries into
//! the same form and refuse the others alike.

use crate::{
    coordinate_path::CoordinatePath,
    form::{GeometryForm, PolygonRings},
    geojson::GeometryError,
    line_string_coordinates::LineStringCoordinates,
    linear_ring::LinearRing,
    position::Position,
};
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use geojson::{Geometry as GeoJsonGeometry, GeometryValue, Position as GeoJsonPosition};
use sonic_rs::Value;
use thiserror::Error;

/// Why the oracle refused a value.
#[derive(Debug, Error)]
pub(crate) enum OracleRefusal {
    /// The `geojson` crate does not read the value as a geometry object.
    #[error("not a GeoJSON geometry: {}", JsonErrorText::new(.0))]
    NotGeojson(#[from] sonic_rs::Error),
    /// The geometry is one the domain model refuses.
    #[error(transparent)]
    Geometry(#[from] GeometryError),
}

/// Read `value` through the `geojson` crate.
pub(crate) fn through_geojson(value: &Value) -> Result<GeometryForm, OracleRefusal> {
    let geometry: GeoJsonGeometry = sonic_rs::from_value(value)?;
    Ok(decode(&geometry.value)?.with_uniform_arity()?)
}

/// Decode a parsed `geojson` geometry value into the domain model.
fn decode(value: &GeometryValue) -> Result<GeometryForm, GeometryError> {
    match value {
        GeometryValue::Point { coordinates } => Ok(GeometryForm::Point(decode_position(coordinates, &[])?)),
        GeometryValue::MultiPoint { coordinates } => Ok(GeometryForm::MultiPoint(decode_positions(coordinates, &[])?)),
        GeometryValue::LineString { coordinates } => Ok(GeometryForm::LineString(decode_line_string(coordinates, &[])?)),
        GeometryValue::MultiLineString { coordinates } => {
            let line_strings = coordinates
                .iter()
                .enumerate()
                .map(|(line_string, positions)| decode_line_string(positions, &[line_string]))
                .collect::<Result<Vec<LineStringCoordinates>, GeometryError>>()?;
            Ok(GeometryForm::MultiLineString(line_strings))
        }
        GeometryValue::Polygon { coordinates } => Ok(GeometryForm::Polygon(decode_rings(coordinates, None)?)),
        GeometryValue::MultiPolygon { coordinates } => {
            let polygons = coordinates
                .iter()
                .enumerate()
                .map(|(polygon, rings)| decode_rings(rings, Some(polygon)))
                .collect::<Result<Vec<PolygonRings>, GeometryError>>()?;
            Ok(GeometryForm::MultiPolygon(polygons))
        }
        GeometryValue::GeometryCollection { geometries: _ } => Err(GeometryError::GeometryCollectionUnsupported),
    }
}

/// Decode the position `enclosing` leads to, naming it on refusal.
fn decode_position(position: &GeoJsonPosition, enclosing: &[usize]) -> Result<Position, GeometryError> {
    Position::try_from(position.as_slice()).map_err(|source| GeometryError::Position {
        at: CoordinatePath::new(enclosing.to_vec()),
        source,
    })
}

/// Decode the flat list of positions `enclosing` leads to.
fn decode_positions(positions: &[GeoJsonPosition], enclosing: &[usize]) -> Result<Vec<Position>, GeometryError> {
    positions
        .iter()
        .enumerate()
        .map(|(index, position)| {
            Position::try_from(position.as_slice()).map_err(|source| GeometryError::Position {
                at: CoordinatePath::nested(enclosing, index),
                source,
            })
        })
        .collect()
}

/// Decode the positions of the `LineString` `enclosing` leads to.
fn decode_line_string(positions: &[GeoJsonPosition], enclosing: &[usize]) -> Result<LineStringCoordinates, GeometryError> {
    LineStringCoordinates::try_new(decode_positions(positions, enclosing)?).map_err(|source| GeometryError::LineString {
        at: CoordinatePath::new(enclosing.to_vec()),
        source,
    })
}

/// Decode the positions of the Polygon ring `enclosing` leads to.
fn decode_ring(positions: &[GeoJsonPosition], enclosing: &[usize]) -> Result<LinearRing, GeometryError> {
    LinearRing::try_new(decode_positions(positions, enclosing)?).map_err(|source| GeometryError::LinearRing {
        at: CoordinatePath::new(enclosing.to_vec()),
        source,
    })
}

/// Decode the ring list of a Polygon, standalone or as the member at index
/// `polygon` of a `MultiPolygon`.
fn decode_rings(rings: &[Vec<GeoJsonPosition>], polygon: Option<usize>) -> Result<PolygonRings, GeometryError> {
    let rings = rings
        .iter()
        .enumerate()
        .map(|(ring, positions)| match polygon {
            Some(polygon) => decode_ring(positions, &[polygon, ring]),
            None => decode_ring(positions, &[ring]),
        })
        .collect::<Result<Vec<LinearRing>, GeometryError>>()?;
    Ok(PolygonRings::new(rings))
}

#[cfg(test)]
mod tests {
    use crate::{
        coordinate_path::CoordinatePath,
        form::GeometryForm,
        geojson::{CoordinateShape, GeometryError},
        geojson_oracle::{OracleRefusal, through_geojson},
        geometry::Geometry,
        position::PositionError,
        written_geometry::WrittenGeometry,
    };
    use sonic_rs::{Value, json};

    /// The geometry the compact `GeoJSON` text `text` spells.
    fn read_text(text: &str) -> Result<Geometry, GeometryError> {
        WrittenGeometry::from_encoded(text, None).and_then(WrittenGeometry::into_geometry)
    }

    /// The positions of `value` read as the compact `GeoJSON` text it is
    /// written as.
    fn read(value: &Value) -> Result<GeometryForm, GeometryError> {
        read_text(&value.to_string()).map(|geometry| geometry.into_parts().0)
    }

    /// Whether `refusal` says the value is no `GeoJSON` geometry object, as
    /// opposed to a geometry the domain model refuses.
    const fn refuses_the_shape(refusal: &GeometryError) -> bool {
        matches!(
            refusal,
            GeometryError::NotAnObject
                | GeometryError::MissingType
                | GeometryError::UnknownType(_)
                | GeometryError::MissingCoordinates
                | GeometryError::MissingGeometries
                | GeometryError::InvalidBbox(_)
                | GeometryError::NotAnArray { .. }
                | GeometryError::Position {
                    source: PositionError::NonNumericOrdinate { .. },
                    ..
                }
        )
    }

    /// Geometries every refusal and acceptance of both readings is compared
    /// over.
    fn cases() -> Vec<Value> {
        vec![
            json!({"type": "Point", "coordinates": [1.0, 2.0]}),
            json!({"type": "Point", "coordinates": [1.0, 2.0, 3.5]}),
            json!({"type": "Point", "coordinates": [1.0, 2.0, 3.0, 4.0]}),
            json!({"type": "Point", "coordinates": [1.0]}),
            json!({"type": "Point", "coordinates": [181.0, 0.0]}),
            json!({"type": "Point", "coordinates": [0.0, 91.0]}),
            json!({"type": "MultiPoint", "coordinates": [[1.0, 2.0], [3.0, 4.0, 5.0]]}),
            json!({"type": "MultiPoint", "coordinates": []}),
            json!({"type": "LineString", "coordinates": [[0.0, 0.0], [1.0, 1.0]]}),
            json!({"type": "LineString", "coordinates": [[1.0, 2.0]]}),
            json!({"type": "LineString", "coordinates": [[1.0], [2.0, 3.0]]}),
            json!({"type": "MultiLineString", "coordinates": [[[0.0, 0.0], [1.0, 1.0]], []]}),
            json!({"type": "Polygon", "coordinates": [[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 0.0]]]}),
            json!({"type": "Polygon", "coordinates": [[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0], [0.0, 0.0]], [[1.0, 1.0], [2.0, 1.0], [2.0, 2.0], [1.0, 2.0]]]}),
            json!({"type": "Polygon", "coordinates": []}),
            json!({"type": "Polygon", "coordinates": [[[0.0, 0.0], [0.0, 95.0]]]}),
            json!({"type": "MultiPolygon", "coordinates": [[[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]]], [[[5.0, 5.0], [6.0, 5.0], [5.0, 5.0]]]]}),
            json!({"type": "Polygon", "coordinates": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]]], "bbox": [0.0, 0.0, 1.0, 1.0], "foreign": {"x": 1}}),
        ]
    }

    /// Both readings accept the same geometries into the same form, and
    /// refuse the others with the same structural reason at the same place.
    #[test]
    fn the_direct_reading_agrees_with_the_geojson_crate() {
        for case in cases() {
            match (read(&case), through_geojson(&case)) {
                (Ok(direct), Ok(oracle)) => pretty_assertions::assert_eq!(direct, oracle, "{case}"),
                // The geojson crate refuses a lone Point position of fewer than
                // two members before reading it; the direct reading names the
                // ordinate count, as it does for every other position.
                (
                    Err(GeometryError::Position {
                        source: PositionError::TooFewOrdinates { .. },
                        ..
                    }),
                    Err(OracleRefusal::NotGeojson(_)),
                ) => {}
                (Err(direct), Err(OracleRefusal::NotGeojson(_))) => assert!(refuses_the_shape(&direct), "{case}: {direct:?}"),
                (Err(direct), Err(OracleRefusal::Geometry(oracle))) => pretty_assertions::assert_eq!(direct.to_string(), oracle.to_string(), "{case}"),
                (direct, oracle) => panic!("{case}: the direct reading gave {direct:?}, the geojson crate {oracle:?}"),
            }
        }
    }

    #[test]
    fn a_value_that_is_not_a_geometry_object_is_refused_for_its_shape() {
        for value in [
            json!("text"),
            json!({"coordinates": [1.0, 2.0]}),
            json!({"type": "Nonsense", "coordinates": []}),
            json!({"type": "Point"}),
            json!({"type": "Point", "coordinates": "1,2"}),
            json!({"type": "Point", "coordinates": ["1", "2"]}),
            json!({"type": "LineString", "coordinates": [1.0, 2.0]}),
            json!({"type": "Point", "coordinates": [1.0, 2.0], "bbox": "box"}),
            json!({"type": "GeometryCollection"}),
        ] {
            let refused = read(&value).expect_err("not a geometry");
            assert!(refuses_the_shape(&refused), "{value}: {refused:?}");
            assert!(through_geojson(&value).is_err(), "the geojson crate refuses {value} as well");
        }
    }

    /// ETSI GS CIM 009 v1.9.1 clause 4.7.1 excludes `GeometryCollection`.
    #[test]
    fn a_geometry_collection_is_refused_as_a_geoproperty_geometry() {
        let collection = json!({"type": "GeometryCollection", "geometries": [{"type": "Point", "coordinates": [1.0, 2.0]}]});
        assert!(matches!(read(&collection), Err(GeometryError::GeometryCollectionUnsupported)));
    }

    /// A decimal finer than a double reads as the double nearest to it.
    #[test]
    fn an_ordinate_finer_than_a_double_reads_as_its_nearest_double() {
        let geometry = read_text(r#"{"type": "Point", "coordinates": [14.550000000000000001, 46.05]}"#).expect("a point");
        let GeometryForm::Point(point) = geometry.form() else {
            panic!("a point reads as a point");
        };
        pretty_assertions::assert_eq!(point.longitude().to_bits(), 14.55_f64.to_bits());
    }

    #[test]
    fn a_position_off_the_axes_names_its_place() {
        let refused = read(&json!({"type": "MultiPoint", "coordinates": [[0.0, 0.0], [0.0, 95.0]]})).expect_err("latitude 95");
        assert!(
            matches!(
                refused,
                GeometryError::Position {
                    source: PositionError::LatitudeOutOfRange { .. },
                    ..
                }
            ),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(
            refused.to_string(),
            "GeoJSON position latitude 95 is outside [-90, 90]; RFC 7946 section 4 places positions in WGS 84 longitude and latitude, in decimal degrees (at coordinates[1])"
        );
    }

    /// A misplaced member is refused with where it sits and what belongs
    /// there, and with no part of the value.
    #[test]
    fn a_misnested_member_names_its_place_and_the_shape_it_breaks() {
        let refused = read(&json!({"type": "MultiPoint", "coordinates": [[0.0, 0.0], "secret"]})).expect_err("a string is no position");
        assert!(
            matches!(refused, GeometryError::NotAnArray { expected: CoordinateShape::Position, ref at } if *at == CoordinatePath::new(vec![1])),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(
            refused.to_string(),
            "GeoJSON coordinates hold a non-array where a position belongs (at coordinates[1])"
        );
        let refused = read(&json!({"type": "Point", "coordinates": [0.0, "secret"]})).expect_err("a string is no ordinate");
        pretty_assertions::assert_eq!(
            refused.to_string(),
            "GeoJSON position has a non-numeric ordinate at index 1; RFC 7946 requires every ordinate to be a number (at coordinates)"
        );
    }
}
