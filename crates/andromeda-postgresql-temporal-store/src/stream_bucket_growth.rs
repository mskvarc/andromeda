//! Growing the buckets of `observedAt` that summarise the geometries recorded
//! instances carry.
//!
//! Every path that records a geometry (the application of a queued intent, a
//! clause 5.6.14 modification) grows the bucket of the row's `observedAt` in
//! the transaction that writes the row, so a temporal geo-query that reads
//! its candidates and its probe through the buckets misses no row. The box
//! each bucket gains is the 2D envelope of its rows' great-circle reaches,
//! else their geometries, widened outwards to the grid. A bucket whose box
//! already holds that box and whose `recorded_through` is no older is left
//! alone, so a geometry moving within its grid cell writes no row.
//!
//! A box only grows. A deletion (clause 5.6.15) leaves its bucket as it is, and
//! a modification leaves the bucket of the replaced `observedAt` as it is:
//! a box too large still holds every geometry of its bucket the stream holds.
//! The union of two widened boxes takes each side from one of them, so the
//! conflict action merges them without widening again.

use andromeda_postgresql_schema::temporal::{AttributeHistory, TemporalStreamBuckets};
use andromeda_postgresql_seaquery::{
    conflict_image::Excluded,
    postgis::{bounding_box_contains, reach_or_geometry, st_collect, st_envelope},
    postgis_envelope::{has_bounding_box, planar_box_of_rows},
};
use andromeda_postgresql_stored_form::stream_bucket::{bucket_start, recorded_through, widened_box};
use andromeda_postgresql_temporal_query::alias::Ah;
use sea_query::{Expr, ExprTrait, Func, Iden, InsertStatement, OnConflict, Query, SelectStatement, SimpleExpr, TableRef, error::Error as SeaQueryError};

/// The alias of the box and write clock each stream's rows of one bucket
/// span, `grown`.
#[derive(Iden, Clone, Copy)]
#[iden = "grown"]
struct Grown;

/// Grow the bucket of every stream and `observedAt` of the `table` buckets
/// relation that a row of `rows` carrying a geometry and an `observedAt`
/// falls in.
///
/// `rows` names its history-shaped rows `ah`, carrying `stream_key`,
/// `observed_at`, `value_geometry`, `value_geometry_reach` and `recorded_at`
/// under those names, and selects nothing yet; `attribute` is the attribute
/// key of their streams. A tombstone and a row holding no geometry carry no
/// `value_geometry` and grow nothing. Neither does an empty geometry: it has
/// no box to grow by, and meets no relation a bucket's box admits, so the
/// box of a bucket is never `NULL` and still holds every geometry a box test
/// keeps.
///
/// # Errors
///
/// Returns [`SeaQueryError`] when the insert's columns and its select
/// disagree.
pub(crate) fn bucket_growth_statement(table: TableRef, mut rows: SelectStatement, attribute: SimpleExpr) -> Result<InsertStatement, SeaQueryError> {
    let row = |column: AttributeHistory| Expr::col((Ah, column));
    let start = || bucket_start(row(AttributeHistory::ObservedAt));
    rows.expr_as(row(AttributeHistory::StreamKey), TemporalStreamBuckets::StreamKey)
        .expr_as(start(), TemporalStreamBuckets::BucketStart)
        // clone: the attribute is projected and grouped by.
        .expr_as(attribute.clone(), TemporalStreamBuckets::AttributeNameKey)
        .expr_as(
            planar_box_of_rows(reach_or_geometry(
                row(AttributeHistory::ValueGeometryReach),
                [row(AttributeHistory::ValueGeometry)],
            )),
            TemporalStreamBuckets::Extent,
        )
        .expr_as(Func::max(row(AttributeHistory::RecordedAt)), AttributeHistory::RecordedAt)
        .and_where(row(AttributeHistory::ValueGeometry).is_not_null())
        .and_where(has_bounding_box(row(AttributeHistory::ValueGeometry)))
        .and_where(row(AttributeHistory::ObservedAt).is_not_null())
        .add_group_by([row(AttributeHistory::StreamKey), start(), attribute]);
    let grown = |column: TemporalStreamBuckets| Expr::col((Grown, column));
    let mut widened = Query::select();
    widened
        .expr(grown(TemporalStreamBuckets::StreamKey))
        .expr(grown(TemporalStreamBuckets::BucketStart))
        .expr(recorded_through(Expr::col((Grown, AttributeHistory::RecordedAt))))
        .expr(grown(TemporalStreamBuckets::AttributeNameKey))
        .expr(widened_box(grown(TemporalStreamBuckets::Extent)))
        .from_subquery(rows, Grown);
    let stored = |column: TemporalStreamBuckets| Expr::col((TemporalStreamBuckets::Table, column));
    let proposed = |column: TemporalStreamBuckets| Expr::col((Excluded, column));
    let mut statement = Query::insert();
    statement
        .into_table(table)
        .columns([
            TemporalStreamBuckets::StreamKey,
            TemporalStreamBuckets::BucketStart,
            TemporalStreamBuckets::RecordedThrough,
            TemporalStreamBuckets::AttributeNameKey,
            TemporalStreamBuckets::Extent,
        ])
        .select_from(widened)?
        .on_conflict(
            OnConflict::columns([TemporalStreamBuckets::StreamKey, TemporalStreamBuckets::BucketStart])
                .values([
                    (
                        TemporalStreamBuckets::Extent,
                        st_envelope(st_collect(stored(TemporalStreamBuckets::Extent), proposed(TemporalStreamBuckets::Extent))),
                    ),
                    (
                        TemporalStreamBuckets::RecordedThrough,
                        Func::greatest([stored(TemporalStreamBuckets::RecordedThrough), proposed(TemporalStreamBuckets::RecordedThrough)]).into(),
                    ),
                ])
                .action_and_where(
                    bounding_box_contains(stored(TemporalStreamBuckets::Extent), proposed(TemporalStreamBuckets::Extent))
                        .not()
                        .or(stored(TemporalStreamBuckets::RecordedThrough).lt(proposed(TemporalStreamBuckets::RecordedThrough))),
                )
                .to_owned(),
        );
    Ok(statement)
}

#[cfg(test)]
mod tests {
    use crate::stream_bucket_growth::bucket_growth_statement;
    use andromeda_postgresql_schema::temporal::{AttributeHistory, TemporalStreamBuckets};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_temporal_query::alias::Ah;
    use sea_query::{Expr, InsertStatement, PostgresQueryBuilder, Query, TableRef};

    /// The growth of the live branch's buckets from every history row.
    fn growth() -> InsertStatement {
        let rows = Query::select().from_as(AttributeHistory::Table, Ah).take();
        bucket_growth_statement(TableRef::from(TemporalStreamBuckets::Table), rows, Expr::val(7)).expect("the growth builds")
    }

    /// Each stream's rows are grouped by the bucket of their `observedAt`,
    /// boxed by their reaches, widened to the grid and merged into the
    /// stored bucket only when the box or the write clock grows.
    #[test]
    fn each_stream_grows_the_bucket_of_its_rows_observed_at() {
        assert_statement_snapshot!("stream-bucket-growth-each-stream-grows-the-bucket-of-its-rows-observed-at", growth());
    }

    /// IETF RFC 7946 section 3.1.1 makes altitude optional per position, so
    /// one bucket can hold a geometry with altitude beside one without, which
    /// `ST_Collect` gathers only flattened; section 3.1 lets a geometry hold no
    /// coordinates, and an empty one has no box to grow by.
    #[test]
    fn a_bucket_grows_by_the_flat_box_of_its_non_empty_geometries() {
        let (sql, _) = growth().build(PostgresQueryBuilder);
        assert!(
            sql.contains(r#"ST_Envelope(ST_Collect(ST_Force2D(COALESCE("ah"."value_geometry_reach", "ah"."value_geometry")))) AS "extent""#),
            "{sql}"
        );
        assert!(
            sql.contains(r#"WHERE "ah"."value_geometry" IS NOT NULL AND (NOT ST_IsEmpty("ah"."value_geometry")) AND "ah"."observed_at" IS NOT NULL"#),
            "{sql}"
        );
    }
}
