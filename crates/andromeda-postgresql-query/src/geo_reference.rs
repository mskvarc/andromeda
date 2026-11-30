//! A geo-query's reference geometry as a statement reads it (clause 4.10).
//!
//! Every test of a geo-query compares a stored geometry with the reference,
//! bound once as EWKB and repaired by `ST_MakeValid`. A statement planned
//! with its bound values folds the repaired reference into a constant, so it
//! is spelled into every test that reads it. A statement planned once without
//! its values folds nothing, and a reference spelled into a test is repaired
//! again on every row the test reads, so such a statement reads it once per
//! execution as a scalar subquery: over the probes of a page of 100 the planar
//! relations cost 0.2 to 0.3 ms less that way.

use crate::error::RenderError;
use andromeda_ngsi_ld_geometry::geometry::Geometry;
use andromeda_postgresql_encoding::ewkb::encode;
use andromeda_postgresql_seaquery::{cast::cast, pg_type::PostgresType, postgis::validated_geom_from_ewkb, scalar_subquery::scalar_subquery};
use sea_query::{Expr as SeaExpr, Query, SimpleExpr};

/// How a statement reads a geo-query's reference geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceReading {
    /// Spelled into every test that reads it, for a statement planned with
    /// its bound values.
    Inline,
    /// Read once per execution as a scalar subquery, for a statement planned
    /// once without its values.
    Once,
}

/// A geo-query's reference geometry, and how the statement testing it reads
/// it.
#[derive(Debug, Clone, Copy)]
pub struct GeoReference<'g> {
    /// The reference geometry.
    geometry: &'g Geometry,
    /// How the statement reads it.
    reading: ReferenceReading,
}

/// A reference geometry encoded for binding, spelled as its statement reads
/// it.
#[derive(Debug, Clone)]
pub struct EncodedReference {
    /// The geometry's EWKB.
    ewkb: Vec<u8>,
    /// How the statement reads it.
    reading: ReferenceReading,
}

impl<'g> GeoReference<'g> {
    /// `geometry`, read as `reading` says.
    #[must_use]
    pub const fn new(geometry: &'g Geometry, reading: ReferenceReading) -> GeoReference<'g> {
        GeoReference { geometry, reading }
    }

    /// `geometry`, spelled into every test that reads it.
    #[must_use]
    pub const fn inline(geometry: &'g Geometry) -> GeoReference<'g> {
        GeoReference::new(geometry, ReferenceReading::Inline)
    }

    /// The reference geometry.
    #[must_use]
    pub const fn geometry(&self) -> &'g Geometry {
        self.geometry
    }

    /// The reference encoded for binding.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::ReferenceGeometryEncoding`] when the geometry has
    /// no EWKB spelling the store can bind.
    pub fn encoded(&self) -> Result<EncodedReference, RenderError> {
        Ok(EncodedReference {
            ewkb: encode(self.geometry.form())?.to_vec(),
            reading: self.reading,
        })
    }
}

impl EncodedReference {
    /// The repaired reference, as a planar relation and a box test read it.
    #[must_use]
    pub fn planar(&self) -> SimpleExpr {
        self.read(self.repaired())
    }

    /// The repaired reference on the spheroid, as `near` measures it.
    #[must_use]
    pub fn geographic(&self) -> SimpleExpr {
        self.read(cast(self.repaired(), PostgresType::Geography))
    }

    /// `ST_MakeValid(ST_GeomFromEWKB($n))`.
    fn repaired(&self) -> SimpleExpr {
        // clone: each operand binds the bytes as a value of its own
        validated_geom_from_ewkb(SeaExpr::val(self.ewkb.clone()))
    }

    /// `reference` as the statement reads it.
    fn read(&self, reference: SimpleExpr) -> SimpleExpr {
        match self.reading {
            ReferenceReading::Inline => reference,
            ReferenceReading::Once => scalar_subquery(Query::select().expr(reference).take()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::geo_reference::{GeoReference, ReferenceReading};
    use andromeda_ngsi_ld_geometry::geometry::Geometry;
    use pretty_assertions::assert_eq;
    use sea_query::{PostgresQueryBuilder, Query};

    fn point() -> Geometry {
        serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [1.0, 2.0] })).expect("point parses")
    }

    #[test]
    fn an_inline_reference_is_repaired_where_it_is_read() {
        let encoded = GeoReference::inline(&point()).encoded().expect("encodes");
        let (planar, _) = Query::select().expr(encoded.planar()).to_owned().build(PostgresQueryBuilder);
        let (geographic, _) = Query::select().expr(encoded.geographic()).to_owned().build(PostgresQueryBuilder);
        assert_eq!(planar, "SELECT ST_MakeValid(ST_GeomFromEWKB($1))");
        assert_eq!(geographic, "SELECT ST_MakeValid(ST_GeomFromEWKB($1))::geography");
    }

    #[test]
    fn a_reference_read_once_is_a_scalar_subquery() {
        let encoded = GeoReference::new(&point(), ReferenceReading::Once).encoded().expect("encodes");
        let (planar, _) = Query::select().expr(encoded.planar()).to_owned().build(PostgresQueryBuilder);
        let (geographic, _) = Query::select().expr(encoded.geographic()).to_owned().build(PostgresQueryBuilder);
        assert_eq!(planar, "SELECT (SELECT ST_MakeValid(ST_GeomFromEWKB($1)))");
        assert_eq!(geographic, "SELECT (SELECT ST_MakeValid(ST_GeomFromEWKB($1))::geography)");
    }
}
