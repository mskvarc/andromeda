//! Whether a `current_attributes` row holds an instance read from its row
//! alone, or the default `location` instance `entity_location` holds hoisted
//! (clause 4.5.16.1), and where a reader finds the hoisted instance's
//! geometry.
//!
//! The instance geometry indexes leave the hoisted rows out, and PostgreSQL
//! reads a partial index only for a statement whose own conditions imply its
//! predicate. A generic plan cannot prove from a bound attribute key that a
//! row is not hoisted, so every reader of those indexes states the condition
//! itself.
//!
//! The hoisted row holds no geometry of its own: where its value is a
//! geometry, its location row holds it, repaired when the written one is
//! invalid, beside the written one in that case. A move then changes no
//! column an index of `current_attributes` names, so its row is rewritten
//! heap-only. A reader of an instance's geometry reads the hoisted one from
//! the location row, by its primary key. A hoisted row whose value is of
//! another kind, a `GeoProperty` holding a JSON string, holds that value
//! itself and is read as any other row.

use andromeda_postgresql_schema::current::{CurrentAttributes, EntityLocation};
use andromeda_postgresql_seaquery::{literal::int_literal, scalar_subquery::scalar_subquery};
use andromeda_postgresql_stored_values::value_kind::ValueKind;
use sea_query::{CaseStatement, DynIden, Expr, ExprTrait, Func, Iden, Query, SimpleExpr, TableRef};

/// The location row the geometry of a hoisted row is read from,
/// `hoisted_location`.
#[derive(Iden, Clone, Copy)]
#[iden = "hoisted_location"]
struct HoistedLocation;

/// Whether the row whose `is_hoisted` mark is `column` holds an instance read
/// from its row alone, spelled as the index predicate is.
#[must_use]
pub fn is_unhoisted(column: impl Into<SimpleExpr>) -> SimpleExpr {
    column.into().not()
}

/// The geometry the instance of the `current_attributes` row `row` names
/// holds as written: the row's `value_geometry`, or for the hoisted row of
/// the geometry kind the written geometry of its Entity's location row in
/// `location_table`, looked up by key:
///
/// ```sql
/// CASE WHEN <row>.is_hoisted AND <row>.value_kind = 4
///      THEN (SELECT COALESCE(hoisted_location.location_written, hoisted_location.location)
///            FROM <location_table> AS hoisted_location WHERE hoisted_location.entity_key = <row>.entity_key)
///      ELSE <row>.value_geometry END
/// ```
///
/// The location row holds the written geometry beside the repaired one only
/// where the two differ, so the repaired one is the written one elsewhere. A
/// hoisted row of another kind holds no geometry, whatever its location row
/// holds, and reads its own NULL.
#[must_use]
pub fn written_geometry(row: &DynIden, location_table: TableRef) -> SimpleExpr {
    let lookup = Query::select()
        .expr(Func::coalesce([
            Expr::col((HoistedLocation, EntityLocation::LocationWritten)),
            Expr::col((HoistedLocation, EntityLocation::Location)),
        ]))
        .from_as(location_table, HoistedLocation)
        .and_where(Expr::col((HoistedLocation, EntityLocation::EntityKey)).equals((row.clone(), CurrentAttributes::EntityKey)))
        .take();
    let hoisted_geometry = Expr::col((row.clone(), CurrentAttributes::IsHoisted))
        .and(Expr::col((row.clone(), CurrentAttributes::ValueKind)).eq(int_literal(i64::from(ValueKind::Geometry.code()))));
    CaseStatement::new()
        .case(hoisted_geometry, scalar_subquery(lookup))
        .finally(Expr::col((row.clone(), CurrentAttributes::ValueGeometry)))
        .into()
}

#[cfg(test)]
mod tests {
    use crate::hoisted_instance::{is_unhoisted, written_geometry};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, IntoIden, Query, TableName, TableRef};

    #[test]
    fn an_unhoisted_row_is_the_negated_mark() {
        assert_statement_snapshot!(
            "hoisted-instance-an-unhoisted-row-is-the-negated-mark",
            Query::select()
                .expr(is_unhoisted(Expr::col((Alias::new("ca"), Alias::new("is_hoisted")))))
                .to_owned()
        );
    }

    /// A hoisted row of the geometry kind (code 4) reads its written geometry
    /// from its Entity's location row in the row's branch, by key; every other
    /// row reads its own, the hoisted row holding a clause 4.7.2 string among
    /// them, whose location row holds the geometry the string parses into.
    #[test]
    fn a_hoisted_geometry_row_reads_its_written_geometry_from_its_location_row() {
        let location = TableRef::Table(TableName::from((Alias::new("snap_5"), Alias::new("entity_location"))), None);
        assert_statement_snapshot!(
            "hoisted-instance-a-hoisted-geometry-row-reads-its-written-geometry-from-its-location-row",
            Query::select().expr(written_geometry(&Alias::new("ca").into_iden(), location)).to_owned()
        );
    }
}
