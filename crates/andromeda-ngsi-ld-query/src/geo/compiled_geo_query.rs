//! The compiled form of an NGSI-LD geo query (clause 4.10).

use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry, planar::PlanarGeometry};
use andromeda_ngsi_ld_lexicon::attribute_iri::AttributeIri;
use std::sync::Arc;

/// A compiled geo-spatial query, per NGSI-LD 4.10.
///
/// The `geometry` and `coordinates` parameters arrive as two separate strings
/// and denote one `GeoJSON` geometry between them, so they are joined and parsed
/// during compilation. Everything downstream receives a geometry that is known
/// to be well formed, and a malformed one is a 400 from the request rather than
/// a failure part-way through building SQL.
///
/// The reference geometry is projected onto the plane every clause 4.10
/// relation is evaluated over once, when the query is built: a query or a
/// Subscription evaluates the one reference against every entity it meets, so
/// the projection is kept beside it rather than computed per entity. The
/// projection is held shared, so a Subscription indexed under several spatial
/// partitions holds it once for all of them. The geometry is reached only
/// through [`CompiledGeoQuery::geometry`], so the projection is always the one
/// of the geometry held.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CompiledGeoQuery {
    /// The spatial relationship to evaluate.
    pub georel: GeoRel,
    /// The reference geometry the relation is evaluated against.
    geometry: Geometry,
    /// The reference geometry projected onto the horizontal plane, shared with
    /// every holder handed it through [`CompiledGeoQuery::reference`].
    #[serde(skip)]
    reference: Arc<PlanarGeometry>,
    /// The `GeoProperty` to query against, named by its fully expanded IRI.
    ///
    /// Clause 4.10 lets `geoproperty` name any `GeoProperty` of the entity, and a
    /// `GeoProperty` is an attribute, so the target is the expanded attribute
    /// name that keys it (clause 5.2.4) rather than a bare IRI. Holding it as
    /// such is what lets the target be looked up in the attribute-name
    /// dictionary without re-parsing it at every use.
    pub geoproperty: AttributeIri,
}

impl CompiledGeoQuery {
    /// The query evaluating `georel` between the `GeoProperty` `geoproperty`
    /// and the reference `geometry`, which is projected here once.
    #[must_use]
    pub fn new(georel: GeoRel, geometry: Geometry, geoproperty: AttributeIri) -> CompiledGeoQuery {
        let reference = Arc::new(geometry.planar());
        CompiledGeoQuery {
            georel,
            geometry,
            reference,
            geoproperty,
        }
    }

    /// The reference geometry the relation is evaluated against.
    #[must_use]
    pub const fn geometry(&self) -> &Geometry {
        &self.geometry
    }

    /// The reference geometry projected onto the horizontal plane, the form a
    /// relation is evaluated over in memory.
    ///
    /// Handed out shared, so a holder that keeps the projection past this
    /// query, such as a spatial index entry, takes the one projection rather
    /// than a copy of it.
    #[must_use]
    pub const fn reference(&self) -> &Arc<PlanarGeometry> {
        &self.reference
    }
}

#[cfg(test)]
mod tests {
    use crate::geo::compiled_geo_query::CompiledGeoQuery;
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, written_geometry::WrittenGeometry};

    #[test]
    fn the_reference_is_the_projection_of_the_geometry_held() {
        let geometry = WrittenGeometry::from_encoded(r#"{"type": "Point", "coordinates": [13.4, 52.5, 34.5]}"#, None)
            .expect("JSON text")
            .into_typed()
            .expect("a valid geometry");
        let query = CompiledGeoQuery::new(GeoRel::Intersects, geometry, "https://example.com/location".parse().expect("an attribute name"));
        pretty_assertions::assert_eq!(query.reference().as_ref(), &query.geometry().planar());
    }
}
