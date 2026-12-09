//! Growing the extent and the shape mask of the streams the recorded history
//! rows extend, in one update.
//!
//! PostgreSQL changes a row once per statement, and the recording grows both
//! from the same rows in one statement, so one update writes both. A stream
//! row is written only where its extent or its mask grows, and the column
//! that does not grow keeps the value it holds. In the steady state of a
//! stream (a write inside its extent recording shapes its mask holds) the
//! update writes no catalogue row.

use crate::{
    intent_application::recorded_entries::ExtentGeometry,
    stream_extent_growth::{extent_covering, extent_misses},
    stream_shape_growth::mask_misses,
};
use andromeda_postgresql_schema::temporal::{AttributeHistory, TemporalAttributeStreams};
use andromeda_postgresql_seaquery::{
    bit_string::{bit_union, bit_union_of_rows_where},
    postgis_envelope::{has_bounding_box, planar_box_of_rows_where},
};
use andromeda_postgresql_stored_form::tombstone::carries_a_value;
use andromeda_postgresql_temporal_query::{alias::Ah, shape_mask::recorded_combination};
use sea_query::{Condition, Expr, ExprTrait, Iden, IntoIden, Query, SelectStatement, SimpleExpr, TableRef, UpdateStatement};

/// The alias of what each stream's rows grow it by, `grown`.
#[derive(Iden, Clone, Copy)]
#[iden = "grown"]
struct Grown;

/// The box one stream's rows span, `extent`, a column of `grown`.
#[derive(Iden, Clone, Copy)]
#[iden = "extent"]
struct Extent;

/// Grow the extent and the shape mask of every stream of the `table`
/// catalogue that a row of `rows` belongs to by what those rows record.
///
/// `rows` names its history-shaped rows `ah`, carrying `stream_key`, the
/// value columns of `attribute_history` and the geometry each grows its
/// stream's extent by ([`ExtentGeometry`]), and selects nothing yet.
///
/// The 2D box the rows span is taken from the great-circle reach each history
/// row stores, else from its written geometry, so the extent covers what was
/// recorded as `near` reads it. The reach also bounds the repaired form a
/// spatial predicate judges, which `ST_MakeValid` builds by adding vertices on
/// the written edges. A row holding no geometry, a tombstone among them, and
/// an empty geometry (IETF RFC 7946 section 3.1) have no box and grow no
/// extent. The mask grows by the combination of family and value shape each
/// row carrying a value holds, projected from the values the history insert
/// writes, so the mask names exactly the shapes the stream's rows carry
/// (clause 5.7.4.4); a tombstone adds none.
pub(crate) fn stream_growth_statement(table: TableRef, mut rows: SelectStatement) -> UpdateStatement {
    let geometry = || Expr::col((Ah, AttributeHistory::ValueGeometry));
    rows.column((Ah, AttributeHistory::StreamKey))
        .expr_as(
            planar_box_of_rows_where(Expr::col((Ah, ExtentGeometry)), geometry().is_not_null().and(has_bounding_box(geometry()))),
            Extent,
        )
        .expr_as(
            bit_union_of_rows_where(recorded_combination(), carries_a_value(Ah)),
            TemporalAttributeStreams::ShapeMask,
        )
        .group_by_col((Ah, AttributeHistory::StreamKey));
    let extent = || SimpleExpr::from(Expr::col((TemporalAttributeStreams::Table, TemporalAttributeStreams::ValueExtent)));
    let mask = || SimpleExpr::from(Expr::col((TemporalAttributeStreams::Table, TemporalAttributeStreams::ShapeMask)));
    let grown_extent = || SimpleExpr::from(Expr::col((Grown, Extent)));
    let grown_mask = || SimpleExpr::from(Expr::col((Grown, TemporalAttributeStreams::ShapeMask)));
    let extent_grows = || Condition::all().add(grown_extent().is_not_null()).add(extent_misses(extent, grown_extent()));
    let mask_grows = || Condition::all().add(grown_mask().is_not_null()).add(mask_misses(mask, grown_mask()));
    Query::update()
        .table(table)
        .value(
            TemporalAttributeStreams::ValueExtent,
            Expr::case(extent_grows(), extent_covering(extent(), grown_extent())).finally(extent()),
        )
        .value(
            TemporalAttributeStreams::ShapeMask,
            Expr::case(mask_grows(), bit_union(mask(), grown_mask())).finally(mask()),
        )
        .from(TableRef::SubQuery(Box::new(rows), Grown.into_iden()))
        .and_where(Expr::col((TemporalAttributeStreams::Table, TemporalAttributeStreams::StreamKey)).equals((Grown, AttributeHistory::StreamKey)))
        .cond_where(Condition::any().add(extent_grows()).add(mask_grows()))
        .take()
}

#[cfg(test)]
mod tests {
    use crate::intent_application::stream_growth::stream_growth_statement;
    use andromeda_postgresql_schema::temporal::TemporalAttributeStreams;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_temporal_query::alias::Ah;
    use sea_query::{Alias, Query, TableRef};

    /// Each stream's rows are grouped once, the box of the rows holding a
    /// geometry with a box and the union of the combinations of the rows
    /// carrying a value beside each other. A stream is written only where its
    /// extent misses the box or its mask lacks a combination, and each column
    /// keeps its value where only the other grows: PostgreSQL changes a row
    /// once per statement, so the two growths cannot be two updates of one
    /// statement.
    #[test]
    fn a_stream_grows_its_extent_and_mask_in_one_update_and_only_where_either_grows() {
        let rows = Query::select().from_as(Alias::new("recorded"), Ah).take();
        assert_statement_snapshot!(
            "stream-growth-a-stream-grows-its-extent-and-mask-in-one-update-and-only-where-either-grows",
            stream_growth_statement(TableRef::from(TemporalAttributeStreams::Table), rows)
        );
    }
}
