//! Why a written geometry is not read as the typed geometry.
//!
//! A geometry an NGSI-LD document writes as a JSON object (a `GeoProperty`
//! value, a registration's `location`, `observationSpace` or `operationSpace`)
//! is refused for one of two reasons, in this order: it holds a member named by
//! a JSON-LD keyword, or it is no geometry ETSI GS CIM 009 v1.9.1 clause 4.7.1
//! admits. An object of a document may write `@type` and `@id` for its `type`
//! and `id` (clause 4.4), so neither is such a keyword there.
//!
//! A geometry written as a JSON string encoding one (clause 4.7.2) names every
//! member as written, so every name starting with `@` is a keyword there. Its
//! refusals come in the order `WrittenGeometry::from_encoded` states: a text
//! that is no JSON text the broker reads, coordinates past the position limit,
//! a text without the member `type` whatever keyword it holds, a member named
//! by a keyword, and the refusals of clause 4.7.1.

use crate::{geojson::GeometryError, geometry_members::JsonLdKeywordMember};
use thiserror::Error;

/// Why a written geometry is not read as the typed geometry.
#[derive(Debug, Error)]
pub enum TypedGeometryRefusal {
    /// A geometry object of an NGSI-LD document holds a member named by a
    /// JSON-LD keyword other than the spellings `@type` and `@id` of its
    /// `type` and `id`.
    #[error(
        "the geometry holds the JSON-LD keyword '{keyword}'; a geometry holds GeoJSON members alone, of which 'type' and 'id' may also be written '@type' and '@id'"
    )]
    JsonLdKeyword {
        /// The first such member the geometry holds.
        keyword: JsonLdKeywordMember,
    },
    /// A geometry read from a `GeoJSON` text, such as a JSON string encoding
    /// one, holds a member whose name starts with `@`. The text names its
    /// members as written, so `@type` and `@id` are keywords there too.
    #[error(
        "the geometry holds the JSON-LD keyword '{keyword}'; a geometry written as a GeoJSON text holds GeoJSON members alone and names its 'type' and 'id' as written"
    )]
    GeoJsonKeyword {
        /// The first such member the geometry holds.
        keyword: JsonLdKeywordMember,
    },
    /// The value is no geometry the typed model reads.
    #[error(transparent)]
    Geometry(#[from] GeometryError),
}
