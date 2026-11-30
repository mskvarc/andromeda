//! The box test a temporal geo query's candidate read applies to a stored
//! box, rendered once for each way a statement may read the reference
//! geometry.
//!
//! The page and the count of one step read the same candidates but are planned
//! differently: the page once without its values, so it reads the reference
//! once per execution, and the count with them, so it spells the reference
//! into the test. Each takes the rendering of its own statement's reading.

use andromeda_ngsi_ld_query::geo::compiled_geo_query::CompiledGeoQuery;
use andromeda_postgresql_query::{
    error::RenderError,
    geo_reference::{GeoReference, ReferenceReading},
    stored_geometry::{BoxIndexing, GeometryBox, box_test},
};
use sea_query::SimpleExpr;

/// A box test over a stored box, as each reading of the reference renders it.
#[derive(Debug, Clone)]
pub(super) struct GeometryOverlap {
    /// The test with the reference spelled into it.
    inline: SimpleExpr,
    /// The test with the reference read once per execution.
    once: SimpleExpr,
}

impl GeometryOverlap {
    /// The index-served test of `subject` against the box `geo`'s relation
    /// admits, `None` for a relation that admits no box.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::ReferenceGeometryEncoding`] when the reference
    /// geometry has no EWKB spelling the store can bind.
    pub(super) fn of(geo: &CompiledGeoQuery, subject: &GeometryBox) -> Result<Option<GeometryOverlap>, RenderError> {
        let render = |reading| box_test(&geo.georel, &GeoReference::new(geo.geometry(), reading), subject, BoxIndexing::Indexed);
        Ok(render(ReferenceReading::Inline)?
            .zip(render(ReferenceReading::Once)?)
            .map(|(inline, once)| GeometryOverlap { inline, once }))
    }

    /// The test as a statement that reads the reference as `reading` says
    /// spells it.
    pub(super) const fn read(&self, reading: ReferenceReading) -> &SimpleExpr {
        match reading {
            ReferenceReading::Inline => &self.inline,
            ReferenceReading::Once => &self.once,
        }
    }
}
