//! Coordinates given beside a separate geometry type, read without a tree.
//!
//! NGSI-LD query parameters and `geoQ` objects (ETSI GS CIM 009 v1.9.1 clause
//! 4.10, Table 5.2.13-1) name a geometry type and carry its `coordinates` as a
//! sibling member, either as JSON or "encoded as a string". Both spellings are
//! recorded straight from the deserializer, or from the text, onto the flat
//! coordinate tape and read as the type's nesting afterwards, so the number
//! of values never becomes a tree.
//!
//! Read within a position limit (clause 6.3.2), coordinates holding more
//! positions than the limit are recorded no further than it, and an encoded
//! string holding more is counted from its text and not kept, so refusing
//! them costs what the limit costs whatever their size.

use crate::{
    coordinate_tape::CoordinateTape,
    coordinate_tape_seed::{CoordinateTapeSeed, ValueRecording},
    geojson::GeometryError,
    geometry::Geometry,
    geometry_census::{GeometryCensusError, GeometryCensusLimits, GeometryOverLimit, GeometryPositionLimit, text_coordinates_census},
    geometry_type::GeometryType,
};
use andromeda_json_literal::piece::{JsonKind, JsonPiece};
use andromeda_ngsi_ld_number::json_value::{json_error_text::JsonErrorText, reader_tokens::deserialize_raw_value, value_census::JsonValueLimit};
use serde::de::{Deserialize, DeserializeSeed, Deserializer, Error as DeserializeError, MapAccess, SeqAccess, Visitor};
use std::{borrow::Cow, fmt, num::NonZeroUsize};

/// Coordinates recorded as written, not yet read as a geometry type's nesting.
#[derive(Debug)]
pub struct WrittenCoordinates {
    /// The coordinates, in document order.
    tape: CoordinateTape,
}

impl WrittenCoordinates {
    /// Record coordinates written as JSON text.
    ///
    /// # Errors
    ///
    /// Returns the reader's failure for text that is no single JSON value.
    pub fn from_text(text: &str) -> Result<WrittenCoordinates, sonic_rs::Error> {
        CoordinateTape::of_text(text).map(|tape| WrittenCoordinates { tape })
    }

    /// Read the coordinates as the nesting `geometry_type` requires (IETF RFC
    /// 7946 sections 3.1.2 to 3.1.7).
    ///
    /// # Errors
    ///
    /// Returns [`GeometryError::NotAnArray`] for a member that breaks the
    /// nesting, [`GeometryError::Position`] for a position RFC 7946 gives no
    /// meaning or that holds a member that is no number, [`GeometryError::LineString`] for a line of fewer than two
    /// positions and [`GeometryError::LinearRing`] for a ring that is open or
    /// holds fewer than four.
    pub fn read_as(&self, geometry_type: GeometryType) -> Result<Geometry, GeometryError> {
        self.tape.read_as(geometry_type).map(Geometry::new)
    }
}

// Hand-written: the coordinates are recorded by a seed as the deserializer
// produces them, which no derive over a field expresses.
impl<'de> Deserialize<'de> for WrittenCoordinates {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<WrittenCoordinates, D::Error> {
        let mut tape = CoordinateTape::default();
        CoordinateTapeSeed::new(&mut tape).deserialize(deserializer)?;
        Ok(WrittenCoordinates { tape })
    }
}

/// The `coordinates` of a query: JSON, or JSON text held in a string, or
/// coordinates read within a position limit that hold more positions than it.
#[derive(Debug)]
pub enum QueryCoordinates {
    /// Coordinates encoded as a JSON string (Table 5.2.13-1), kept as written.
    Text(String),
    /// Coordinates given as JSON, recorded as written.
    Written(WrittenCoordinates),
    /// Coordinates holding more positions than the limit they were read
    /// within, JSON recorded no further than the limit or a string counted
    /// and not kept: no geometry is read from them.
    PastLimit(GeometryPositionLimit),
}

impl QueryCoordinates {
    /// The seed that reads one `coordinates` value, recorded no further than
    /// a geometry of `positions` positions can hold when there is such a
    /// limit.
    #[must_use]
    pub const fn within(positions: Option<GeometryPositionLimit>) -> QueryCoordinatesSeed {
        QueryCoordinatesSeed { positions }
    }
}

// Hand-written: a string stays text while every other JSON shape is recorded
// onto the tape as it is read, which no derive over an enum expresses.
impl<'de> Deserialize<'de> for QueryCoordinates {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<QueryCoordinates, D::Error> {
        QueryCoordinates::within(None).deserialize(deserializer)
    }
}

/// Reads one `coordinates` value, text kept as text and the rest recorded,
/// within its position limit when there is one: from its text when the JSON
/// reader hands it over as written, every number from its spelling, and from
/// any other deserializer value by value.
#[derive(Clone, Copy, Debug)]
pub struct QueryCoordinatesSeed {
    /// The positions the coordinates may hold, when they are recorded only
    /// that far.
    positions: Option<GeometryPositionLimit>,
}

impl QueryCoordinatesSeed {
    /// An empty tape, bounded by the seed's limit when there is one.
    fn tape(self) -> CoordinateTape {
        self.positions.map_or_else(CoordinateTape::default, CoordinateTape::within)
    }

    /// The coordinates `tape` recorded: none past the limit it overflowed.
    fn recorded(tape: CoordinateTape) -> QueryCoordinates {
        match tape.exceeded() {
            Some(limit) => QueryCoordinates::PastLimit(limit),
            None => QueryCoordinates::Written(WrittenCoordinates { tape }),
        }
    }

    /// The coordinates the string `text` encodes: past the limit when they
    /// hold more positions than it, counted from the text, and kept as text
    /// otherwise.
    fn encoded(self, text: Cow<'_, str>) -> QueryCoordinates {
        self.encoded_past_limit(&text)
            .map_or_else(|| QueryCoordinates::Text(text.into_owned()), QueryCoordinates::PastLimit)
    }

    /// The limit the coordinates the string `text` encodes hold more
    /// positions than, counted from the text, when they do. Text that is no
    /// JSON passes, to be refused where it is read.
    fn encoded_past_limit(self, text: &str) -> Option<GeometryPositionLimit> {
        let limits = GeometryCensusLimits {
            positions: self.positions?,
            values: JsonValueLimit::new(NonZeroUsize::MAX),
        };
        match text_coordinates_census(text, limits) {
            Err(GeometryCensusError::OverLimit(GeometryOverLimit::Positions { limit })) => Some(limit),
            Ok(_) | Err(GeometryCensusError::OverLimit(GeometryOverLimit::Values { .. }) | GeometryCensusError::Syntax(_)) => None,
        }
    }

    /// The coordinates `written` spells, the text of one JSON value the reader
    /// validated: a string is encoded coordinates, and every other shape is
    /// recorded from its text.
    fn of_written<E: DeserializeError>(self, written: &str) -> Result<QueryCoordinates, E> {
        let piece = JsonPiece::new(written);
        match (piece.kind(), piece.as_str()) {
            (JsonKind::String, Some(text)) => Ok(self.encoded(text)),
            (JsonKind::Null | JsonKind::Boolean | JsonKind::Number | JsonKind::String | JsonKind::Array | JsonKind::Object, _) => {
                let mut tape = self.tape();
                tape.record_written(written).map_err(|error| E::custom(JsonErrorText::new(&error)))?;
                Ok(QueryCoordinatesSeed::recorded(tape))
            }
        }
    }
}

impl<'de> DeserializeSeed<'de> for QueryCoordinatesSeed {
    type Value = QueryCoordinates;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<QueryCoordinates, D::Error> {
        deserialize_raw_value(deserializer, self)
    }
}

impl<'de> Visitor<'de> for QueryCoordinatesSeed {
    type Value = QueryCoordinates;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("GeoJSON coordinates, or JSON text encoding them")
    }

    fn visit_borrowed_str<E: DeserializeError>(self, written: &'de str) -> Result<QueryCoordinates, E> {
        self.of_written(written)
    }

    fn visit_str<E: DeserializeError>(self, written: &str) -> Result<QueryCoordinates, E> {
        self.of_written(written)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<QueryCoordinates, D::Error> {
        deserializer.deserialize_any(ValueCoordinatesVisitor(self))
    }
}

/// Reads one `coordinates` value handed over value by value, text kept as
/// text and the rest recorded, within the limit of the seed it carries.
struct ValueCoordinatesVisitor(QueryCoordinatesSeed);

/// Record one scalar by the tape recording and return it as written
/// coordinates.
macro_rules! record_scalar {
    ($($method:ident($value:ty)),* $(,)?) => {
        $(
            fn $method<E: DeserializeError>(self, value: $value) -> Result<QueryCoordinates, E> {
                let mut tape = self.0.tape();
                ValueRecording::new(&mut tape).$method(value)?;
                Ok(QueryCoordinatesSeed::recorded(tape))
            }
        )*
    };
}

impl<'de> Visitor<'de> for ValueCoordinatesVisitor {
    type Value = QueryCoordinates;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("GeoJSON coordinates, or JSON text encoding them")
    }

    record_scalar!(
        visit_bool(bool),
        visit_i64(i64),
        visit_u64(u64),
        visit_i128(i128),
        visit_u128(u128),
        visit_f64(f64)
    );

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<QueryCoordinates, E> {
        Ok(self.0.encoded(Cow::Borrowed(text)))
    }

    fn visit_string<E: DeserializeError>(self, text: String) -> Result<QueryCoordinates, E> {
        Ok(self.0.encoded(Cow::Owned(text)))
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<QueryCoordinates, E> {
        let mut tape = self.0.tape();
        ValueRecording::new(&mut tape).visit_unit::<E>()?;
        Ok(QueryCoordinatesSeed::recorded(tape))
    }

    fn visit_none<E: DeserializeError>(self) -> Result<QueryCoordinates, E> {
        self.visit_unit()
    }

    fn visit_seq<A: SeqAccess<'de>>(self, items: A) -> Result<QueryCoordinates, A::Error> {
        let mut tape = self.0.tape();
        ValueRecording::new(&mut tape).visit_seq(items)?;
        Ok(QueryCoordinatesSeed::recorded(tape))
    }

    fn visit_map<A: MapAccess<'de>>(self, members: A) -> Result<QueryCoordinates, A::Error> {
        let mut tape = self.0.tape();
        ValueRecording::new(&mut tape).visit_map(members)?;
        Ok(QueryCoordinatesSeed::recorded(tape))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        geojson::GeometryError,
        geometry_census::GeometryPositionLimit,
        geometry_type::GeometryType,
        position::PositionError,
        query_coordinates::{QueryCoordinates, WrittenCoordinates},
    };
    use serde::de::DeserializeSeed;
    use sonic_rs::{Value, json};
    use std::num::NonZeroUsize;

    fn limit(positions: usize) -> GeometryPositionLimit {
        GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit"))
    }

    /// The coordinates `value` spells, read from its text within a limit of
    /// `positions`, as a request body hands them over; read from the tree,
    /// value by value, they read the same.
    fn within(positions: usize, value: &Value) -> QueryCoordinates {
        let text = value.to_string();
        let mut reader = sonic_rs::Deserializer::from_str(&text);
        let read = QueryCoordinates::within(Some(limit(positions)))
            .deserialize(&mut reader)
            .expect("coordinates read to their end");
        let from_tree = QueryCoordinates::within(Some(limit(positions)))
            .deserialize(value)
            .expect("coordinates read to their end");
        pretty_assertions::assert_eq!(format!("{read:?}"), format!("{from_tree:?}"));
        read
    }

    /// A closed ring of `positions` positions, as JSON coordinates.
    fn ring(positions: usize) -> Value {
        let mut points: Vec<Value> = (0..positions - 1)
            .map(|index| json!([f64::from(u32::try_from(index).expect("a small index")) * 0.001, 0.5]))
            .collect();
        points.push(json!([0.0, 0.5]));
        json!([points])
    }

    /// Clause 6.3.2: JSON coordinates holding more positions than the limit
    /// they are read within are no coordinates of any geometry; at the limit
    /// they are recorded whole.
    #[test]
    fn json_coordinates_past_the_limit_read_as_past_it() {
        let at = within(5, &ring(5));
        let QueryCoordinates::Written(written) = at else {
            panic!("coordinates at the limit are recorded: {at:?}");
        };
        assert!(written.read_as(GeometryType::Polygon).is_ok());
        assert!(matches!(within(4, &ring(5)), QueryCoordinates::PastLimit(past) if past == limit(4)));
    }

    /// An encoded string past the limit is counted from its text and not
    /// kept; one within it is kept as written, and text that is no JSON is
    /// kept for its reader to refuse.
    #[test]
    fn an_encoded_string_past_the_limit_reads_as_past_it_and_one_within_stays_text() {
        let written = ring(5).to_string();
        let encoded = Value::from(written.as_str());
        assert!(matches!(within(4, &encoded), QueryCoordinates::PastLimit(past) if past == limit(4)));
        assert!(matches!(within(5, &encoded), QueryCoordinates::Text(text) if text == written));
        assert!(matches!(within(1, &json!("[1.0, ")), QueryCoordinates::Text(text) if text == "[1.0, "));
    }

    /// Read on its own, as a stored document is, the coordinates have no limit.
    #[test]
    fn coordinates_read_without_a_limit_are_recorded_whatever_their_size() {
        let unbounded: QueryCoordinates = sonic_rs::from_str(&ring(5).to_string()).expect("coordinates");
        assert!(matches!(unbounded, QueryCoordinates::Written(_)));
        let encoded: QueryCoordinates = sonic_rs::from_str(&Value::from(ring(5).to_string().as_str()).to_string()).expect("coordinates");
        assert!(matches!(encoded, QueryCoordinates::Text(_)));
    }

    #[test]
    fn text_and_a_json_array_read_as_the_same_point() {
        let from_text = WrittenCoordinates::from_text("[1.5, 2.5]")
            .expect("valid JSON")
            .read_as(GeometryType::Point)
            .expect("a point");
        let written: QueryCoordinates = sonic_rs::from_str("[1.5, 2.5]").expect("valid JSON");
        let QueryCoordinates::Written(written) = written else {
            panic!("an array is recorded, not kept as text");
        };
        pretty_assertions::assert_eq!(written.read_as(GeometryType::Point).expect("a point"), from_text);
    }

    #[test]
    fn a_json_string_stays_text_until_it_is_recorded() {
        let coordinates: QueryCoordinates = sonic_rs::from_str(r#""[1.5, 2.5]""#).expect("valid JSON");
        let QueryCoordinates::Text(text) = &coordinates else {
            panic!("a string is kept as text");
        };
        pretty_assertions::assert_eq!(text, "[1.5, 2.5]");
        assert!(WrittenCoordinates::from_text(text).expect("valid text").read_as(GeometryType::Point).is_ok());
    }

    #[test]
    fn text_that_is_no_json_or_has_trailing_characters_is_refused() {
        assert!(WrittenCoordinates::from_text("[1.0, ").is_err());
        assert!(WrittenCoordinates::from_text("[1.0, 2.0] x").is_err());
    }

    #[test]
    fn coordinates_finer_than_a_double_read_as_the_double_nearest_to_them() {
        let geometry = WrittenCoordinates::from_text("[0.100000000000000005,52.5]")
            .expect("valid JSON")
            .read_as(GeometryType::Point)
            .expect("a point");
        pretty_assertions::assert_eq!(geometry.to_geojson().value.type_name(), "Point");
    }

    /// The coordinates of the informative ETSI GS CIM 009 v1.9.1 Annex C.4
    /// example name a latitude of 100, which no payload geometry may either.
    #[test]
    fn a_reference_geometry_past_a_pole_is_refused_like_a_payload_geometry() {
        let refused = WrittenCoordinates::from_text("[-1, 100]").expect("valid JSON").read_as(GeometryType::Point);
        assert!(
            matches!(
                refused,
                Err(GeometryError::Position {
                    source: PositionError::LatitudeOutOfRange { .. },
                    ..
                })
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn a_coordinate_outside_the_finite_f64_domain_is_no_ordinate() {
        let refused = WrittenCoordinates::from_text("[1e400, 52.5]").expect("valid JSON").read_as(GeometryType::Point);
        assert!(
            matches!(
                refused,
                Err(GeometryError::Position {
                    source: PositionError::NonNumericOrdinate { index: 0 },
                    ..
                })
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn coordinates_that_break_the_nesting_are_refused_with_their_geometry_error() {
        let refused = WrittenCoordinates::from_text("[1.0]").expect("valid JSON").read_as(GeometryType::Point);
        assert!(matches!(refused, Err(GeometryError::Position { .. })), "{refused:?}");
        let refused = WrittenCoordinates::from_text(r#""x""#).expect("valid JSON").read_as(GeometryType::Point);
        assert!(matches!(refused, Err(GeometryError::NotAnArray { .. })), "{refused:?}");
    }
}
