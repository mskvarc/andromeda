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
//! Such a bucket is filtered out before the insert, so it is neither rewritten
//! nor locked: PostgreSQL locks every row an `ON CONFLICT DO UPDATE` conflicts
//! with, even one its condition leaves alone. The conflict action keeps the
//! same condition for a bucket another transaction inserted or grew after the
//! statement's snapshot. Skipping is safe because a box only grows and a
//! `recorded_through` only rises. A skipped row was recorded before the held
//! bucket's `recorded_through`, and retention deletes a bucket only once that
//! instant lies at or before the start of the oldest chunk it keeps, so only
//! once the chunk holding the skipped row has gone too. A row of a later step
//! always passes the filter and raises the bucket's `recorded_through`.
//!
//! A box only grows. A deletion (clause 5.6.15) leaves its bucket as it is, and
//! a modification leaves the bucket of the replaced `observedAt` as it is:
//! a box too large still holds every geometry of its bucket the stream holds.
//! The union of two widened boxes takes each side from one of them, so the
//! conflict action merges them without widening again.

use andromeda_postgresql_schema::temporal::{AttributeHistory, TemporalStreamBuckets};
use andromeda_postgresql_seaquery::{
    conflict_image::Excluded,
    literal::false_literal,
    postgis::{bounding_box_contains, reach_or_geometry, st_collect, st_envelope},
    postgis_envelope::{has_bounding_box, planar_box_of_rows},
    scalar_subquery::scalar_subquery,
};
use andromeda_postgresql_stored_form::stream_bucket::{bucket_start, recorded_through, widened_box};
use andromeda_postgresql_temporal_query::alias::Ah;
use sea_query::{Expr, ExprTrait, Func, Iden, InsertStatement, OnConflict, Query, SelectStatement, SimpleExpr, TableRef, error::Error as SeaQueryError};

/// The alias of the box and write clock each stream's rows of one bucket
/// span, `grown`.
#[derive(Iden, Clone, Copy)]
#[iden = "grown"]
struct Grown;

/// The alias of the bucket row each stream's rows of one bucket propose,
/// widened and stepped, `proposed`.
#[derive(Iden, Clone, Copy)]
#[iden = "proposed"]
struct Proposed;

/// The alias of the bucket the stream already holds at a proposed row's
/// start, `held`.
#[derive(Iden, Clone, Copy)]
#[iden = "held"]
struct Held;

/// Whether a `stored` bucket holds a `proposed` row: its box contains the
/// row's box and it is recorded through the row's step or later, so the row
/// would change nothing. The guard filters on it and the conflict action
/// negates it, so the two never disagree about which rows change a bucket.
fn holds(stored: impl Fn(TemporalStreamBuckets) -> Expr, proposed: impl Fn(TemporalStreamBuckets) -> Expr) -> SimpleExpr {
    bounding_box_contains(stored(TemporalStreamBuckets::Extent), proposed(TemporalStreamBuckets::Extent))
        .and(stored(TemporalStreamBuckets::RecordedThrough).gte(proposed(TemporalStreamBuckets::RecordedThrough)))
}

/// Whether the `table` bucket of a `proposed` row's stream and start holds the
/// row, and false where the stream holds no bucket there.
///
/// The lookup is a scalar subquery, which PostgreSQL runs once per proposed
/// row through the primary key, so the plan never depends on its estimate of
/// the batch's size. An anti-join would leave it free to scan the whole table.
fn held_bucket(table: TableRef) -> SimpleExpr {
    let held = |column: TemporalStreamBuckets| Expr::col((Held, column));
    let proposed = |column: TemporalStreamBuckets| Expr::col((Proposed, column));
    Func::coalesce([
        scalar_subquery(
            Query::select()
                .expr(holds(held, proposed))
                .from(table.alias(Held))
                .and_where(held(TemporalStreamBuckets::StreamKey).equals((Proposed, TemporalStreamBuckets::StreamKey)))
                .and_where(held(TemporalStreamBuckets::BucketStart).equals((Proposed, TemporalStreamBuckets::BucketStart)))
                .take(),
        ),
        false_literal(),
    ])
    .into()
}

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
        .expr_as(grown(TemporalStreamBuckets::StreamKey), TemporalStreamBuckets::StreamKey)
        .expr_as(grown(TemporalStreamBuckets::BucketStart), TemporalStreamBuckets::BucketStart)
        .expr_as(
            recorded_through(Expr::col((Grown, AttributeHistory::RecordedAt))),
            TemporalStreamBuckets::RecordedThrough,
        )
        .expr_as(grown(TemporalStreamBuckets::AttributeNameKey), TemporalStreamBuckets::AttributeNameKey)
        .expr_as(widened_box(grown(TemporalStreamBuckets::Extent)), TemporalStreamBuckets::Extent)
        .from_subquery(rows, Grown);
    let columns = [
        TemporalStreamBuckets::StreamKey,
        TemporalStreamBuckets::BucketStart,
        TemporalStreamBuckets::RecordedThrough,
        TemporalStreamBuckets::AttributeNameKey,
        TemporalStreamBuckets::Extent,
    ];
    let mut changing = Query::select();
    changing
        .columns(columns.map(|column| (Proposed, column)))
        .from_subquery(widened, Proposed)
        // clone: the table is both written and probed for the bucket it holds.
        .and_where(held_bucket(table.clone()).not());
    let stored = |column: TemporalStreamBuckets| Expr::col((TemporalStreamBuckets::Table, column));
    let proposed = |column: TemporalStreamBuckets| Expr::col((Excluded, column));
    let mut statement = Query::insert();
    statement.into_table(table).columns(columns).select_from(changing)?.on_conflict(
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
            .action_and_where(holds(stored, proposed).not())
            .to_owned(),
    );
    Ok(statement)
}

#[cfg(test)]
mod tests {
    use crate::stream_bucket_growth::bucket_growth_statement;
    use andromeda_postgresql_schema::temporal::{AttributeHistory, TemporalStreamBuckets};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, branch::qualified};
    use andromeda_postgresql_temporal_query::alias::Ah;
    use sea_query::{Alias, Expr, InsertStatement, IntoIden, PostgresQueryBuilder, Query, TableRef};

    /// The growth of the `table` buckets from every history row.
    fn growth_of(table: TableRef) -> InsertStatement {
        let rows = Query::select().from_as(AttributeHistory::Table, Ah).take();
        bucket_growth_statement(table, rows, Expr::val(7)).expect("the growth builds")
    }

    /// The growth of the live branch's buckets from every history row.
    fn growth() -> InsertStatement {
        growth_of(TableRef::from(TemporalStreamBuckets::Table))
    }

    /// Each stream's rows are grouped by the bucket of their `observedAt`,
    /// boxed by their reaches, widened to the grid and merged into the
    /// stored bucket only when the box or the write clock grows.
    #[test]
    fn each_stream_grows_the_bucket_of_its_rows_observed_at() {
        assert_statement_snapshot!("stream-bucket-growth-each-stream-grows-the-bucket-of-its-rows-observed-at", growth());
    }

    /// A Snapshot branch's growth probes its own buckets for the held row, and
    /// a row of a later write-clock step passes the guard and reaches the
    /// conflict action that raises `recorded_through`. The snapshot pins that
    /// the guard reads the branch's own table, which is all a text snapshot
    /// can show of the pair.
    #[test]
    fn a_held_bucket_is_left_unlocked_and_a_later_clock_still_reaches_it() {
        let snapshot = qualified(Some(&Alias::new("snap_4").into_iden()), TemporalStreamBuckets::Table);
        assert_statement_snapshot!(
            "stream-bucket-growth-a-held-bucket-is-left-unlocked-and-a-later-clock-still-reaches-it",
            growth_of(snapshot)
        );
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
