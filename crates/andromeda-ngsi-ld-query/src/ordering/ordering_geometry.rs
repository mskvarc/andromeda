//! The reference geometry a distance ordering measures from (clause 4.23, clause 5.2.43).

use crate::geo::reference_geometry::UnrecordedCoordinates;
use andromeda_ngsi_ld_geometry::{geometry::Geometry, geometry_census::GeometryPositionLimit};
use serde::{Serialize, Serializer, ser::Error as SerializeError};

/// A reference geometry for distance-based `orderBy` terms (clauses 4.23 and 5.2.43), built from `orderFrom` and `orderGeometry`.
///
/// When present, distance terms measure from it instead of from the geo-query geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderingGeometry {
    /// The reference geometry the distance predicates measure from.
    pub geometry: Geometry,
}

impl OrderingGeometry {
    /// Wrap a geometry into an ordering reference.
    #[must_use]
    pub const fn new(geometry: Geometry) -> OrderingGeometry {
        OrderingGeometry { geometry }
    }
}

// `Geometry` already serializes as the exact RFC 7946 object whose members Table 5.2.43-1 embeds.
impl Serialize for OrderingGeometry {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.geometry.serialize(serializer)
    }
}

/// The reference geometry of a distance ordering as the request gave it: read,
/// or holding more positions than the limit the request body was read within
/// (clause 6.3.2), recorded no further than it and read into no geometry.
#[derive(Debug, Clone, PartialEq)]
pub enum OrderingReference {
    /// The reference geometry, read when the request was decoded.
    Read(OrderingGeometry),
    /// Coordinates past the limit the request was read within.
    PastLimit(GeometryPositionLimit),
}

impl OrderingReference {
    /// The limit the coordinates hold more positions than, when they were
    /// read past the limit of the request.
    #[must_use]
    pub const fn past_limit(&self) -> Option<GeometryPositionLimit> {
        match self {
            OrderingReference::PastLimit(limit) => Some(*limit),
            OrderingReference::Read(_) => None,
        }
    }
}

// A read reference writes the geometry it holds; one past the limit holds no
// geometry to write, and no admitted query carries one.
impl Serialize for OrderingReference {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            OrderingReference::Read(geometry) => geometry.serialize(serializer),
            OrderingReference::PastLimit(limit) => Err(S::Error::custom(UnrecordedCoordinates { limit: *limit })),
        }
    }
}
