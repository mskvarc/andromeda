//! The reference geometry of a geo-query as the request gave it.
//!
//! Table 5.2.13-1 lets a geo-query's `coordinates` be "encoded as a string"
//! for the sake of JSON-LD compatibility, and a query's URL parameters always
//! carry them as one. Parsing that text builds a tree whose cost follows the
//! values it encodes, not the request's own value count, so the text is kept
//! as written until the query is compiled: compilation knows how large a
//! reference geometry the broker resolves (clause 5.5.6), counts the text
//! against that before parsing it, and refuses one too large without having
//! built it. Coordinates given as JSON were counted with the request, and are
//! read into a geometry when the request is decoded.
//!
//! A request body is read within the position limit of a geometry (clause
//! 6.3.2), so coordinates holding more positions than that limit, as JSON or
//! as a string, are recorded no further than it and read into no geometry:
//! compilation refuses them as it refuses any reference geometry past its
//! limits, having built nothing.

use crate::geo::{
    geo_query_error::GeoQueryError,
    reference_budget::{ReferenceBudgetError, admit_reference_geometry},
};
use andromeda_ngsi_ld_geometry::{
    coordinates_member::CoordinatesMember,
    geometry::Geometry,
    geometry_census::{GeometryCensusError, GeometryCensusLimits, GeometryPositionLimit, text_coordinates_census},
    geometry_type::GeometryType,
    query_coordinates::{QueryCoordinates, WrittenCoordinates},
};
use serde::{Serialize, ser::Error as SerializeError};
use std::borrow::Cow;
use thiserror::Error;

/// A geo-query's reference geometry, read, still encoded, or past the
/// position limit the request was read within.
#[derive(Debug, Clone, PartialEq)]
pub enum ReferenceGeometry {
    /// Coordinates given as JSON, read into a geometry when the request was
    /// decoded.
    Read(Geometry),
    /// Coordinates encoded as a JSON string, held as written until the query
    /// is compiled within the broker's limits.
    Encoded {
        /// The `GeoJSON` geometry type the coordinates are read as.
        geometry_type: GeometryType,
        /// The JSON text of the coordinates.
        coordinates: String,
    },
    /// Coordinates holding more positions than the limit the request was read
    /// within, recorded no further than it and read into no geometry.
    PastLimit {
        /// The `GeoJSON` geometry type the coordinates name.
        geometry_type: GeometryType,
        /// The limit the coordinates hold more positions than.
        limit: GeometryPositionLimit,
    },
}

/// Coordinates past the position limit a request was read within, which hold
/// no recorded geometry to write.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("the reference geometry holds more than the {limit} positions it was read within, so none of them were recorded")]
pub struct UnrecordedCoordinates {
    /// The limit the coordinates hold more positions than.
    pub limit: GeometryPositionLimit,
}

impl ReferenceGeometry {
    /// The reference geometry `coordinates` of `geometry_type` stand for: an
    /// encoded string held as written, JSON read into a geometry, and
    /// coordinates past the limit they were read within held as such.
    ///
    /// # Errors
    ///
    /// Returns [`GeoQueryError::InvalidReferenceGeometry`] when JSON
    /// coordinates do not form a geometry of `geometry_type`.
    pub fn of_coordinates(coordinates: QueryCoordinates, geometry_type: GeometryType) -> Result<ReferenceGeometry, GeoQueryError> {
        match coordinates {
            QueryCoordinates::Text(coordinates) => Ok(ReferenceGeometry::Encoded { geometry_type, coordinates }),
            QueryCoordinates::Written(written) => written
                .read_as(geometry_type)
                .map(ReferenceGeometry::Read)
                .map_err(GeoQueryError::InvalidReferenceGeometry),
            QueryCoordinates::PastLimit(limit) => Ok(ReferenceGeometry::PastLimit { geometry_type, limit }),
        }
    }

    /// The geometry, admitted within `limits`: a read one by its positions,
    /// an encoded one counted from its text before it is parsed, and one past
    /// the limit it was read within refused unread.
    ///
    /// # Errors
    ///
    /// Returns [`GeoQueryError::ReferenceBudget`] for a geometry past
    /// `limits` or past the limit it was read within (clause 5.5.6),
    /// [`GeoQueryError::InvalidCoordinates`] for encoded coordinates that are
    /// no JSON text, and [`GeoQueryError::InvalidReferenceGeometry`] for
    /// coordinates that do not form the named geometry.
    pub fn admit(&self, limits: GeometryCensusLimits) -> Result<Geometry, GeoQueryError> {
        match self {
            ReferenceGeometry::Read(geometry) => {
                admit_reference_geometry(geometry, limits)?;
                // The compiled query owns its geometry apart from the reusable request.
                Ok(geometry.clone())
            }
            ReferenceGeometry::Encoded { geometry_type, coordinates } => {
                text_coordinates_census(coordinates, limits).map_err(|refusal| match refusal {
                    GeometryCensusError::OverLimit(over) => GeoQueryError::ReferenceBudget(ReferenceBudgetError { over }),
                    GeometryCensusError::Syntax(source) => GeoQueryError::InvalidCoordinates(source),
                })?;
                let written = WrittenCoordinates::from_text(coordinates).map_err(GeoQueryError::InvalidCoordinates)?;
                written.read_as(*geometry_type).map_err(GeoQueryError::InvalidReferenceGeometry)
            }
            ReferenceGeometry::PastLimit { limit, .. } => Err(GeoQueryError::ReferenceBudget(ReferenceBudgetError {
                over: limits.refusal_past(*limit),
            })),
        }
    }

    /// The `GeoJSON` geometry type of the reference geometry.
    #[must_use]
    pub const fn geometry_type(&self) -> GeometryType {
        match self {
            ReferenceGeometry::Read(geometry) => geometry.form().geometry_type(),
            ReferenceGeometry::Encoded { geometry_type, .. } | ReferenceGeometry::PastLimit { geometry_type, .. } => *geometry_type,
        }
    }

    /// The limit the coordinates hold more positions than, when they were
    /// read past the limit of the request.
    #[must_use]
    pub const fn past_limit(&self) -> Option<GeometryPositionLimit> {
        match self {
            ReferenceGeometry::PastLimit { limit, .. } => Some(*limit),
            ReferenceGeometry::Read(_) | ReferenceGeometry::Encoded { .. } => None,
        }
    }

    /// The coordinates member as Table 5.2.13-1 writes it: a read geometry's
    /// coordinates as JSON, an encoded one's as the string it arrived as.
    ///
    /// # Errors
    ///
    /// Returns [`UnrecordedCoordinates`] for coordinates past the limit the
    /// request was read within, which no admitted query holds.
    pub const fn coordinates_member(&self) -> Result<ReferenceCoordinates<'_>, UnrecordedCoordinates> {
        match self {
            ReferenceGeometry::Read(geometry) => Ok(ReferenceCoordinates::Read(CoordinatesMember::new(geometry))),
            ReferenceGeometry::Encoded { coordinates, .. } => Ok(ReferenceCoordinates::Encoded(coordinates.as_str())),
            ReferenceGeometry::PastLimit { limit, .. } => Err(UnrecordedCoordinates { limit: *limit }),
        }
    }

    /// The coordinates as the JSON text a query parameter carries: the text an
    /// encoded geometry arrived as, or a read geometry's coordinates written
    /// out.
    ///
    /// # Errors
    ///
    /// Returns the serializer's failure of writing a read geometry, which is a
    /// broken invariant of its own serialisation, and of coordinates past the
    /// limit the request was read within, which no admitted query holds.
    pub fn coordinates_text(&self) -> Result<Cow<'_, str>, sonic_rs::Error> {
        match self {
            ReferenceGeometry::Read(geometry) => sonic_rs::to_string(&CoordinatesMember::new(geometry)).map(Cow::Owned),
            ReferenceGeometry::Encoded { coordinates, .. } => Ok(Cow::Borrowed(coordinates.as_str())),
            ReferenceGeometry::PastLimit { limit, .. } => Err(sonic_rs::Error::custom(UnrecordedCoordinates { limit: *limit })),
        }
    }
}

/// The coordinates member of a geo-query as it serializes (Table 5.2.13-1).
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(untagged)]
pub enum ReferenceCoordinates<'a> {
    /// Coordinates encoded as a string, written as the string they arrived as.
    Encoded(&'a str),
    /// Coordinates read from JSON, written as nested position arrays.
    Read(CoordinatesMember<'a>),
}

#[cfg(test)]
mod tests {
    use crate::geo::{geo_query_error::GeoQueryError, reference_budget::ReferenceBudgetError, reference_geometry::ReferenceGeometry};
    use andromeda_ngsi_ld_geometry::{
        geometry_census::{GeometryCensusLimits, GeometryOverLimit, GeometryPositionLimit},
        geometry_type::GeometryType,
        query_coordinates::WrittenCoordinates,
    };
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use sonic_rs::{Value, json};
    use std::num::NonZeroUsize;

    /// Limits of `positions` positions and a hundred other values.
    fn limits(positions: usize) -> GeometryCensusLimits {
        GeometryCensusLimits {
            positions: GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive test limit")),
            values: JsonValueLimit::new(NonZeroUsize::new(100).expect("a positive test limit")),
        }
    }

    /// The coordinates of a `LineString` of `positions` positions.
    fn line(positions: usize) -> Value {
        (0..positions)
            .map(|index| json!([f64::from(u32::try_from(index).expect("a small fixture index")) * 0.01, 1.0]))
            .collect()
    }

    /// `coordinates` encoded as the `LineString` reference of a query.
    fn encoded(coordinates: &str) -> ReferenceGeometry {
        ReferenceGeometry::Encoded {
            geometry_type: GeometryType::LineString,
            coordinates: coordinates.to_owned(),
        }
    }

    #[test]
    fn encoded_coordinates_within_the_limits_read_as_the_geometry_they_encode() {
        let admitted = encoded(&line(4).to_string()).admit(limits(4)).expect("four positions are within four");
        let read = WrittenCoordinates::from_text(&line(4).to_string())
            .expect("valid JSON")
            .read_as(GeometryType::LineString)
            .expect("a line");
        pretty_assertions::assert_eq!(admitted, read);
    }

    /// Clause 5.5.6: a reference geometry past the limits is `TooComplexQuery`,
    /// refused before its text is parsed.
    #[test]
    fn encoded_coordinates_past_the_limits_are_too_complex() {
        let refused = encoded(&line(5).to_string()).admit(limits(4)).expect_err("five positions exceed four");
        assert!(
            matches!(
                refused,
                GeoQueryError::ReferenceBudget(ReferenceBudgetError {
                    over: GeometryOverLimit::Positions { .. }
                })
            ),
            "{refused:?}"
        );
        let empties = Value::from(vec![json!([]); 200]).to_string();
        let refused = encoded(&empties).admit(limits(4)).expect_err("two hundred lists exceed a hundred values");
        assert!(
            matches!(
                refused,
                GeoQueryError::ReferenceBudget(ReferenceBudgetError {
                    over: GeometryOverLimit::Values { .. }
                })
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn encoded_coordinates_that_are_no_json_or_no_geometry_are_refused() {
        let refused = encoded("[[0, 0], ").admit(limits(4)).expect_err("no JSON text");
        assert!(matches!(refused, GeoQueryError::InvalidCoordinates(_)), "{refused:?}");
        let refused = encoded("[[0, 0]]").admit(limits(4)).expect_err("one position traces no line");
        assert!(matches!(refused, GeoQueryError::InvalidReferenceGeometry(_)), "{refused:?}");
    }

    #[test]
    fn a_read_geometry_is_admitted_by_its_positions() {
        let read = ReferenceGeometry::Read(
            WrittenCoordinates::from_text(&line(5).to_string())
                .expect("valid JSON")
                .read_as(GeometryType::LineString)
                .expect("a line"),
        );
        assert!(read.admit(limits(5)).is_ok());
        assert!(matches!(read.admit(limits(4)), Err(GeoQueryError::ReferenceBudget(_))));
    }

    /// Table 5.2.13-1: the members are written back as they arrived.
    #[test]
    fn the_wire_members_keep_the_form_the_coordinates_arrived_in() {
        let text = line(2).to_string();
        let encoded = encoded(&text);
        pretty_assertions::assert_eq!(encoded.geometry_type(), GeometryType::LineString);
        pretty_assertions::assert_eq!(
            sonic_rs::to_value(&encoded.coordinates_member().expect("recorded coordinates")).expect("renders"),
            Value::from(&text)
        );
        pretty_assertions::assert_eq!(encoded.coordinates_text().expect("renders"), text);
        let read = ReferenceGeometry::Read(
            WrittenCoordinates::from_text("[1.0, 2.0]")
                .expect("valid JSON")
                .read_as(GeometryType::Point)
                .expect("a point"),
        );
        pretty_assertions::assert_eq!(read.geometry_type(), GeometryType::Point);
        pretty_assertions::assert_eq!(
            sonic_rs::to_value(&read.coordinates_member().expect("recorded coordinates")).expect("renders"),
            json!([1, 2])
        );
        pretty_assertions::assert_eq!(read.coordinates_text().expect("renders"), "[1,2]");
    }

    /// Clause 6.3.2 and clause 5.5.6: coordinates read past the limit of the
    /// request are refused as too complex, naming the smaller of that limit
    /// and the broker's, which they are known to pass, and hold nothing to
    /// write.
    #[test]
    fn a_reference_geometry_past_the_limit_of_the_request_is_refused_unread() {
        let past = ReferenceGeometry::PastLimit {
            geometry_type: GeometryType::Polygon,
            limit: GeometryPositionLimit::new(NonZeroUsize::new(4).expect("a positive limit")),
        };
        for (admitted, named) in [(10, 4), (3, 3)] {
            let refused = past.admit(limits(admitted)).expect_err("nothing was recorded");
            assert!(
                matches!(
                    refused,
                    GeoQueryError::ReferenceBudget(ReferenceBudgetError {
                        over: GeometryOverLimit::Positions { limit }
                    }) if limit.get() == named
                ),
                "{refused:?}"
            );
        }
        pretty_assertions::assert_eq!(past.geometry_type(), GeometryType::Polygon);
        pretty_assertions::assert_eq!(past.past_limit().map(GeometryPositionLimit::get), Some(4));
        assert!(past.coordinates_member().is_err());
        assert!(past.coordinates_text().is_err());
    }
}
