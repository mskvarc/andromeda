//! The `coordinates` member of a geo-query or a distance ordering a request
//! body writes, read within the position limit the body is read within.
//!
//! A body read within the limit of a geometry (clause 6.3.2) records
//! coordinates holding more positions than the limit no further than it, so
//! refusing an oversized reference geometry costs what the limit costs
//! whatever its size. The member asks its deserializer for the limit, and a
//! document read without one, a stored Subscription or a query string,
//! records its coordinates whole.

use andromeda_ngsi_ld_geometry::query_coordinates::QueryCoordinates;
use andromeda_ngsi_ld_representation::aliased_deserializer::geometry_bound_capture::GeometryBoundCapture;
use serde::{Deserializer, de::DeserializeSeed};

/// Read a written `coordinates` member within the position limit its
/// deserializer hands over.
///
/// # Errors
///
/// Returns the deserializer's failure for a value that does not read.
pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<QueryCoordinates>, D::Error> {
    GeometryBoundCapture::new(QueryCoordinates::within).deserialize(deserializer).map(Some)
}
