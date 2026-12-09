//! Growing the extent of a stream to cover the geometries a write records.
//!
//! Every path that records a geometry (the application of a queued intent, a
//! clause 5.6.14 modification) grows the 2D extent of its stream to cover it,
//! in the transaction that writes the row. An extent already covering what a
//! write records is left alone, so a write inside it updates no catalogue row,
//! and an extent never shrinks: one too large still holds every geometry of
//! its stream.

use andromeda_postgresql_seaquery::postgis::{bounding_box_contains, st_collect, st_envelope};
use sea_query::{Condition, ExprTrait, SimpleExpr};

/// Whether the stored `extent` misses some of `grown`: it is `NULL`, or its
/// box does not contain the box of `grown`.
pub(crate) fn extent_misses(extent: impl Fn() -> SimpleExpr, grown: SimpleExpr) -> Condition {
    Condition::any().add(extent().is_null()).add(bounding_box_contains(extent(), grown).not())
}

/// `extent` grown to cover `grown`: the box of both, the box of `grown` alone
/// where `extent` is `NULL`.
pub(crate) fn extent_covering(extent: SimpleExpr, grown: SimpleExpr) -> SimpleExpr {
    st_envelope(st_collect(extent, grown))
}

#[cfg(test)]
mod tests {
    use crate::stream_extent_growth::{extent_covering, extent_misses};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, PostgresQueryBuilder, Query};

    /// An extent is grown only where it is missing or its box leaves some of
    /// the new box out, and then to the box of both.
    #[test]
    fn an_extent_grows_only_where_it_misses_the_box_and_then_covers_both() {
        let extent = || Expr::col(Alias::new("extent"));
        let sql = Query::select()
            .expr(extent_covering(extent(), Expr::col(Alias::new("grown"))))
            .cond_where(extent_misses(extent, Expr::col(Alias::new("grown"))))
            .to_owned()
            .to_string(PostgresQueryBuilder);
        assert_eq!(
            sql,
            r#"SELECT ST_Envelope(ST_Collect("extent", "grown")) WHERE "extent" IS NULL OR (NOT ("extent" ~ "grown"))"#
        );
    }
}
