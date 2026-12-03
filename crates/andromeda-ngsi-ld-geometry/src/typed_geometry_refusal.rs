//! Why a geometry object written in an NGSI-LD document is not read as the
//! typed geometry.
//!
//! A geometry an NGSI-LD document writes as a JSON object (a `GeoProperty`
//! value, a registration's `location`, `observationSpace` or `operationSpace`)
//! is refused for one of two reasons, in this order: it holds a member named by
//! a JSON-LD keyword other than the spellings `@type` and `@id` of its `type`
//! and `id` (ETSI GS CIM 009 v1.9.1 clause 4.4), or it is no geometry clause
//! 4.7.1 admits.

use crate::{geojson::GeometryError, geometry_members::JsonLdKeywordMember};
use thiserror::Error;

/// Why a geometry object of an NGSI-LD document is not read as the typed
/// geometry.
#[derive(Debug, Error)]
pub enum TypedGeometryRefusal {
    /// The geometry object holds a member named by a JSON-LD keyword other
    /// than the spellings `@type` and `@id` of its `type` and `id`.
    #[error(
        "the geometry holds the JSON-LD keyword '{keyword}'; a geometry holds GeoJSON members alone, of which 'type' and 'id' may also be written '@type' and '@id'"
    )]
    JsonLdKeyword {
        /// The first such member the geometry holds.
        keyword: JsonLdKeywordMember,
    },
    /// The value is no geometry the typed model reads.
    #[error(transparent)]
    Geometry(#[from] GeometryError),
}
