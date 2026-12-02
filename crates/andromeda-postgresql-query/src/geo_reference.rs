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
//!
//! The reading follows the statement's planning alone
//! ([`ReferenceReading::under`]), and no reference is built without naming one,
//! so no statement planned once without its values spells the reference into
//! a test. The envelope a `near` box test builds around the reference follows
//! the same reading, since a generic plan rebuilds it in every probe as well.

use crate::error::RenderError;
use andromeda_ngsi_ld_geometry::geometry::Geometry;
use andromeda_postgresql_encoding::ewkb::encode;
use andromeda_postgresql_seaquery::{
    cast::cast,
    pg_type::PostgresType,
    postgis::validated_geom_from_ewkb,
    postgis_envelope::st_make_envelope,
    scalar_subquery::scalar_subquery,
    statement_planning::StatementPlanning,
};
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

impl ReferenceReading {
    /// The reading of a statement planned as `planning` says: once per
    /// execution when it is planned once without its values, spelled into
    /// every test otherwise.
    ///
    /// A statement the plan cache plans ([`StatementPlanning::Cached`],
    /// [`StatementPlanning::BoundedStreams`]) is planned with its values on
    /// its first five executions, and on a generic plan after them only when
    /// that plan prices no dearer, so it reads the reference as a statement
    /// planned with its values does.
    #[must_use]
    pub const fn under(planning: StatementPlanning) -> ReferenceReading {
        match planning {
            StatementPlanning::Generic | StatementPlanning::GenericGatedBranches => ReferenceReading::Once,
            StatementPlanning::Cached | StatementPlanning::BoundValues | StatementPlanning::GatedBranches | StatementPlanning::BoundedStreams => {
                ReferenceReading::Inline
            }
        }
    }

    /// `expression`, a value built from the reference alone, as the statement
    /// reads it: spelled where it is used, or a scalar subquery the executor
    /// evaluates once.
    #[must_use]
    pub fn read(self, expression: SimpleExpr) -> SimpleExpr {
        match self {
            ReferenceReading::Inline => expression,
            ReferenceReading::Once => scalar_subquery(Query::select().expr(expression).take()),
        }
    }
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

    /// The reference geometry.
    #[must_use]
    pub const fn geometry(&self) -> &'g Geometry {
        self.geometry
    }

    /// How the statement reads the reference.
    #[must_use]
    pub const fn reading(&self) -> ReferenceReading {
        self.reading
    }

    /// The rectangle from `min` to `max` as a box test reads it, the corners
    /// derived from the reference.
    #[must_use]
    pub fn envelope(&self, min: [f64; 2], max: [f64; 2]) -> SimpleExpr {
        self.reading.read(st_make_envelope(min, max))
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
        self.reading.read(reference)
    }
}

#[cfg(test)]
mod tests {
    use crate::geo_reference::{GeoReference, ReferenceReading};
    use andromeda_ngsi_ld_geometry::geometry::Geometry;
    use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
    use pretty_assertions::assert_eq;
    use sea_query::{PostgresQueryBuilder, Query};

    fn point() -> Geometry {
        serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": [1.0, 2.0] })).expect("point parses")
    }

    #[test]
    fn an_inline_reference_is_repaired_where_it_is_read() {
        let encoded = GeoReference::new(&point(), ReferenceReading::Inline).encoded().expect("encodes");
        let (planar, _) = Query::select().expr(encoded.planar()).to_owned().build(PostgresQueryBuilder);
        let (geographic, _) = Query::select().expr(encoded.geographic()).to_owned().build(PostgresQueryBuilder);
        assert_eq!(planar, "SELECT ST_MakeValid(ST_GeomFromEWKB($1))");
        assert_eq!(geographic, "SELECT ST_MakeValid(ST_GeomFromEWKB($1))::geography");
    }

    /// A statement planned once without its values reads the reference once,
    /// and every other planning, the plan cache's included, spells it in.
    #[test]
    fn the_reading_follows_the_statements_planning() {
        let readings = [
            StatementPlanning::Cached,
            StatementPlanning::BoundValues,
            StatementPlanning::GatedBranches,
            StatementPlanning::GenericGatedBranches,
            StatementPlanning::BoundedStreams,
            StatementPlanning::Generic,
        ]
        .map(|planning| (planning, ReferenceReading::under(planning)));
        assert_eq!(
            readings,
            [
                (StatementPlanning::Cached, ReferenceReading::Inline),
                (StatementPlanning::BoundValues, ReferenceReading::Inline),
                (StatementPlanning::GatedBranches, ReferenceReading::Inline),
                (StatementPlanning::GenericGatedBranches, ReferenceReading::Once),
                (StatementPlanning::BoundedStreams, ReferenceReading::Inline),
                (StatementPlanning::Generic, ReferenceReading::Once),
            ]
        );
    }

    #[test]
    fn a_reference_read_once_is_a_scalar_subquery() {
        let encoded = GeoReference::new(&point(), ReferenceReading::Once).encoded().expect("encodes");
        let (planar, _) = Query::select().expr(encoded.planar()).to_owned().build(PostgresQueryBuilder);
        let (geographic, _) = Query::select().expr(encoded.geographic()).to_owned().build(PostgresQueryBuilder);
        assert_eq!(planar, "SELECT (SELECT ST_MakeValid(ST_GeomFromEWKB($1)))");
        assert_eq!(geographic, "SELECT (SELECT ST_MakeValid(ST_GeomFromEWKB($1))::geography)");
    }

    #[test]
    fn an_envelope_follows_the_reading_of_the_reference() {
        let geometry = point();
        let render = |reading| {
            let reference = GeoReference::new(&geometry, reading);
            Query::select()
                .expr(reference.envelope([1.0, 2.0], [3.0, 4.0]))
                .to_owned()
                .build(PostgresQueryBuilder)
                .0
        };
        assert_eq!(render(ReferenceReading::Inline), "SELECT ST_MakeEnvelope($1, $2, $3, $4, $5)");
        assert_eq!(render(ReferenceReading::Once), "SELECT (SELECT ST_MakeEnvelope($1, $2, $3, $4, $5))");
    }
}
