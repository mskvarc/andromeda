//! `PostGIS` rectangles: the WGS 84 envelope spanning two corners, the corners
//! of a geometry's 2D bounding box, and the 2D bounding box of a group's
//! geometries.

use crate::{
    literal::int_literal,
    postgis::{WGS84_SRID, st_collect_rows, st_envelope},
};
use sea_query::{Expr, ExprTrait, Func, Iden, SimpleExpr};

/// The `PostGIS` functions a rectangle is built from and read back by.
#[derive(Iden, Clone, Copy)]
enum EnvelopeFunction {
    /// `ST_Force2D(geom)`.
    #[iden = "ST_Force2D"]
    Force2d,
    /// `ST_IsEmpty(geom)`.
    #[iden = "ST_IsEmpty"]
    IsEmpty,
    /// `ST_MakeEnvelope(xmin, ymin, xmax, ymax, srid)`.
    #[iden = "ST_MakeEnvelope"]
    MakeEnvelope,
    /// `ST_XMin(box)`.
    #[iden = "ST_XMin"]
    XMin,
    /// `ST_YMin(box)`.
    #[iden = "ST_YMin"]
    YMin,
    /// `ST_XMax(box)`.
    #[iden = "ST_XMax"]
    XMax,
    /// `ST_YMax(box)`.
    #[iden = "ST_YMax"]
    YMax,
}

/// `PostGIS`: `ST_MakeEnvelope(min_x, min_y, max_x, max_y, 4326)` - the WGS 84
/// rectangle spanning two longitude/latitude corners.
///
/// The corners are computed from a request, so they bind as parameters.
#[must_use]
pub fn st_make_envelope(min: [f64; 2], max: [f64; 2]) -> SimpleExpr {
    Func::cust(EnvelopeFunction::MakeEnvelope)
        .args([
            Expr::val(min[0]),
            Expr::val(min[1]),
            Expr::val(max[0]),
            Expr::val(max[1]),
            Expr::val(WGS84_SRID),
        ])
        .into()
}

/// `PostGIS`: `ST_MakeEnvelope(min_x, min_y, max_x, max_y, 4326)` over corner
/// expressions a statement computes, the SRID rendered inline: a rectangle a
/// write derives from stored geometries, spelled as a migration spells the
/// same rule.
#[must_use]
pub fn envelope_of_corners(min_x: SimpleExpr, min_y: SimpleExpr, max_x: SimpleExpr, max_y: SimpleExpr) -> SimpleExpr {
    Func::cust(EnvelopeFunction::MakeEnvelope)
        .args([min_x, min_y, max_x, max_y, int_literal(i64::from(WGS84_SRID))])
        .into()
}

/// `PostGIS`: `ST_XMin(geom)` - the least longitude of the 2D bounding box of
/// `geom`.
#[must_use]
pub fn st_xmin(geom: SimpleExpr) -> SimpleExpr {
    Func::cust(EnvelopeFunction::XMin).arg(geom).into()
}

/// `PostGIS`: `ST_YMin(geom)` - the least latitude of the 2D bounding box of
/// `geom`.
#[must_use]
pub fn st_ymin(geom: SimpleExpr) -> SimpleExpr {
    Func::cust(EnvelopeFunction::YMin).arg(geom).into()
}

/// `PostGIS`: `ST_XMax(geom)` - the greatest longitude of the 2D bounding box
/// of `geom`.
#[must_use]
pub fn st_xmax(geom: SimpleExpr) -> SimpleExpr {
    Func::cust(EnvelopeFunction::XMax).arg(geom).into()
}

/// `PostGIS`: `ST_YMax(geom)` - the greatest latitude of the 2D bounding box
/// of `geom`.
#[must_use]
pub fn st_ymax(geom: SimpleExpr) -> SimpleExpr {
    Func::cust(EnvelopeFunction::YMax).arg(geom).into()
}

/// `PostGIS`: `ST_Envelope(ST_Collect(ST_Force2D(geom)))` - the 2D bounding
/// box of the geometries of every row of a group, as a geometry, `NULL` ones
/// left out.
///
/// A stored geometry keeps the altitude it was written with and a reach has
/// none, and `ST_Collect` refuses to gather geometries of mixed dimensions, so
/// each is collected flattened. The box is the one the unflattened geometries
/// span: a bounding box bounds longitude and latitude alone.
#[must_use]
pub fn planar_box_of_rows(geom: SimpleExpr) -> SimpleExpr {
    st_envelope(st_collect_rows(Func::cust(EnvelopeFunction::Force2d).arg(geom).into()))
}

/// `PostGIS`: `NOT ST_IsEmpty(geom)` - whether `geom` has a bounding box.
///
/// IETF RFC 7946 section 3.1 lets a geometry hold no coordinates. An empty
/// geometry has no bounding box, so its corners read as `NULL`, and it meets
/// no relation that admits a box: a box grown from the geometries that have
/// one holds every geometry a box test keeps.
#[must_use]
pub fn has_bounding_box(geom: SimpleExpr) -> SimpleExpr {
    SimpleExpr::from(Func::cust(EnvelopeFunction::IsEmpty).arg(geom)).not()
}

#[cfg(test)]
mod tests {
    use crate::postgis_envelope::{envelope_of_corners, has_bounding_box, planar_box_of_rows, st_make_envelope, st_xmax, st_xmin, st_ymax, st_ymin};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, PostgresQueryBuilder, Query};

    #[test]
    fn an_envelope_of_request_corners_binds_them_and_the_srid() {
        let (sql, values) = Query::select()
            .expr(st_make_envelope([1.0, 2.0], [3.0, 4.0]))
            .to_owned()
            .build(PostgresQueryBuilder);
        assert_eq!(sql, "SELECT ST_MakeEnvelope($1, $2, $3, $4, $5)");
        assert_eq!(values.0.len(), 5);
    }

    #[test]
    fn an_envelope_of_computed_corners_names_the_srid_inline() {
        let corner = |name: &str| Expr::col(Alias::new(name));
        let (sql, values) = Query::select()
            .expr(envelope_of_corners(corner("a"), corner("b"), corner("c"), corner("d")))
            .to_owned()
            .build(PostgresQueryBuilder);
        assert_eq!(sql, r#"SELECT ST_MakeEnvelope("a", "b", "c", "d", 4326)"#);
        assert!(values.0.is_empty(), "{sql}");
    }

    #[test]
    fn each_corner_reads_the_box_positionally() {
        let geom = || Expr::col(Alias::new("g"));
        let sql = Query::select()
            .exprs([st_xmin(geom()), st_ymin(geom()), st_xmax(geom()), st_ymax(geom())])
            .to_owned()
            .to_string(PostgresQueryBuilder);
        assert_eq!(sql, r#"SELECT ST_XMin("g"), ST_YMin("g"), ST_XMax("g"), ST_YMax("g")"#);
    }

    #[test]
    fn a_group_is_boxed_over_its_geometries_flattened_to_two_dimensions() {
        let sql = Query::select()
            .expr(planar_box_of_rows(Expr::col(Alias::new("g"))))
            .to_owned()
            .to_string(PostgresQueryBuilder);
        assert_eq!(sql, r#"SELECT ST_Envelope(ST_Collect(ST_Force2D("g")))"#);
    }

    #[test]
    fn a_geometry_has_a_bounding_box_unless_it_is_empty() {
        let sql = Query::select()
            .expr(has_bounding_box(Expr::col(Alias::new("g"))))
            .to_owned()
            .to_string(PostgresQueryBuilder);
        assert_eq!(sql, r#"SELECT NOT ST_IsEmpty("g")"#);
    }
}
