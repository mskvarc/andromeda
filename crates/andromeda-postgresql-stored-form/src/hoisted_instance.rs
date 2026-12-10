//! Whether a `current_attributes` row holds an instance read from its row
//! alone, or the default `location` instance `entity_location` holds hoisted
//! (clause 4.5.16.1), and where a reader finds an instance's written
//! geometry.
//!
//! The instance geometry indexes leave the hoisted rows out, and PostgreSQL
//! reads a partial index only for a statement whose own conditions imply its
//! predicate. A generic plan cannot prove from a bound attribute key that a
//! row is not hoisted, so every reader of those indexes states the condition
//! itself.
//!
//! The hoisted row holds its written geometry in `hoisted_geometry`, which no
//! index names, and nothing in the indexed geometry columns, so a move
//! rewrites it heap-only; every other row holds its geometry in
//! `value_geometry`. A reader of an instance's geometry reads whichever of
//! the two the row holds, from the row it already reads. A hoisted row whose
//! value is of another kind, a `GeoProperty` holding a JSON string, holds
//! neither.

use andromeda_postgresql_schema::current::CurrentAttributes;
use sea_query::{DynIden, Expr, ExprTrait, Func, SimpleExpr};

/// Whether the row whose `is_hoisted` mark is `column` holds an instance read
/// from its row alone, spelled as the index predicate is.
#[must_use]
pub fn is_unhoisted(column: impl Into<SimpleExpr>) -> SimpleExpr {
    column.into().not()
}

/// The geometry the instance of the `current_attributes` row `row` names
/// holds as written, `COALESCE(<row>.value_geometry, <row>.hoisted_geometry)`:
/// at most one of the two is set, and neither on a row holding no geometry.
#[must_use]
pub fn written_geometry(row: &DynIden) -> SimpleExpr {
    Func::coalesce([
        Expr::col((row.clone(), CurrentAttributes::ValueGeometry)),
        Expr::col((row.clone(), CurrentAttributes::HoistedGeometry)),
    ])
    .into()
}

#[cfg(test)]
mod tests {
    use crate::hoisted_instance::{is_unhoisted, written_geometry};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, IntoIden, Query};

    #[test]
    fn an_unhoisted_row_is_the_negated_mark() {
        assert_statement_snapshot!(
            "hoisted-instance-an-unhoisted-row-is-the-negated-mark",
            Query::select()
                .expr(is_unhoisted(Expr::col((Alias::new("ca"), Alias::new("is_hoisted")))))
                .to_owned()
        );
    }

    /// The hoisted row of the geometry kind holds its written geometry in its
    /// own unindexed column and every other row in `value_geometry`, so the
    /// row read reaches no other relation.
    #[test]
    fn a_hoisted_geometry_row_reads_its_written_geometry_from_its_own_row() {
        assert_statement_snapshot!(
            "hoisted-instance-a-hoisted-geometry-row-reads-its-written-geometry-from-its-own-row",
            Query::select().expr(written_geometry(&Alias::new("ca").into_iden())).to_owned()
        );
    }
}
