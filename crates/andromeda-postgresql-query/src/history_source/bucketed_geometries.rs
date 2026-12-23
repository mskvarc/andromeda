//! The recorded geometries of one Temporal Evolution's streams of a
//! `GeoProperty`, read through the stream buckets of `observedAt`.
//!
//! A probe reads each stream of the `GeoProperty` its Evolution holds, the
//! stream's buckets meeting the window, and the history rows of each bucket
//! whose box meets the relation's: an Evolution with no such bucket is
//! rejected without reading a history row. Three rules of the spelling are
//! measured, not style:
//!
//! - A stream's buckets are read behind a fence by the primary key, and the
//!   box test runs on what the fence yields. Unfenced, a plan made without
//!   the bound values read each candidate's buckets from the box index and
//!   filtered them by stream, twice as slow over seven days of a fleet.
//! - The history rows are bounded by the window and by the bucket as separate
//!   conditions, never by the greater of the two openings and the lesser of
//!   the two closings. The columnstore skips a compressed batch by its
//!   `observedAt` range only for a bound it can evaluate apart from the bucket
//!   row; bounded by an expression over the bucket, it decompresses every
//!   batch of the stream, twenty times the cost. A plan made without the
//!   bound values ranges the rowstore index over the window's bounds alone
//!   and tests the bucket's on each row the range yields.
//! - The fence yields a stream's buckets latest first. Over uncompressed
//!   history the index on `observedAt` yields a stream's rows newest first,
//!   and as that range holds the window's bounds alone, it yields for each
//!   bucket tried the window's rows of every later bucket before the
//!   bucket's own, which the bucket's bounds then drop. Latest first, the
//!   only rows read before the first bucket's own are those of the later
//!   buckets whose box fails, and the probe reads the bucket's rows newest
//!   first, one when the newest matches. Earliest first, over an hour's
//!   window of a fleet recording about eight rows a bucket, the probes of the
//!   first 50 Evolutions of a page where nearly every one matches read 33
//!   history rows each. Over a window inside one bucket both orders read the
//!   same rows.
//!
//! The rows are the recorded ones alone. Where the branch reads its queue, a
//! recorded row a queued entry replaces is left out, and the queued entries
//! are probed beside them as every probe reads them.

use crate::{
    bucket_window::BucketWindow,
    history_source::{
        HistoryBranch,
        HistoryOf,
        instance_replacement::{HeldInstance, kept_beside_pending, recorded_instance},
    },
    stored_geometry::GeometryBox,
};
use andromeda_postgresql_schema::{
    current::Entities,
    temporal::{AttributeHistory, TemporalAttributeStreams, TemporalStreamBuckets},
};
use andromeda_postgresql_seaquery::{branch::qualified, literal::int_literal};
use andromeda_postgresql_stored_form::stream_bucket::bucket_end;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Condition, DynIden, Expr, ExprTrait, Iden, JoinType, Order, Query, SelectStatement, SimpleExpr};

/// Alias `qs`: a stream of the `GeoProperty` the probe reads.
#[derive(Iden, Clone, Copy)]
#[iden = "qs"]
struct ProbedStream;

/// Alias `qb`: a bucket of the probed stream.
#[derive(Iden, Clone, Copy)]
#[iden = "qb"]
struct ProbedBucket;

/// Alias `qe`: the identity row of the probed stream's Evolution, where the
/// branch reads its queue and names the Evolution by its identifier.
#[derive(Iden, Clone, Copy)]
#[iden = "qe"]
struct ProbedEvolution;

/// The box of a probed bucket, which a probe tests against the relation's
/// box.
#[must_use]
pub(crate) fn probed_bucket_box() -> GeometryBox {
    GeometryBox::stream_bucket(Expr::col((ProbedBucket, TemporalStreamBuckets::ValueExtent)))
}

/// The recorded rows of the Evolution `of` names in `branch` whose stream
/// holds the `GeoProperty` keyed `geoproperty` and whose `observedAt` falls in
/// one of the stream's buckets meeting `window` whose box passes `bucket_box`,
/// read under `rows` as `attribute_history` rows and kept to those passing
/// every condition of `instance`, which names them under `rows`.
///
/// `bucket_box` tests [`probed_bucket_box`].
#[must_use]
pub(crate) fn bucketed_geometries(
    branch: &HistoryBranch,
    of: &HistoryOf,
    geoproperty: AttributeNameKey,
    window: &BucketWindow,
    bucket_box: SimpleExpr,
    instance: impl IntoIterator<Item = Condition>,
    rows: &DynIden,
) -> SelectStatement {
    let schema = branch.schema();
    // clone: the rows' alias names the history relation and each of its columns.
    let row = |column: AttributeHistory| Expr::col((rows.clone(), column));
    let mut probe = Query::select();
    probe
        .expr(int_literal(1))
        .from(qualified(schema, TemporalAttributeStreams::Table).alias(ProbedStream));
    // clone: the rows' alias names the instance each row holds.
    correlate(&mut probe, branch, of, recorded_instance(rows.clone()));
    probe
        .join_lateral(JoinType::Join, probed_buckets(schema, window), ProbedBucket, SimpleExpr::from(true))
        .join_as(
            JoinType::Join,
            qualified(schema, AttributeHistory::Table),
            rows.clone(),
            row(AttributeHistory::StreamKey).equals((ProbedStream, TemporalAttributeStreams::StreamKey)),
        )
        .and_where(Expr::col((ProbedStream, TemporalAttributeStreams::AttributeNameKey)).eq(geoproperty.get()))
        .and_where(bucket_box)
        .and_where(row(AttributeHistory::ObservedAt).gte(probed_bucket_start()))
        .and_where(row(AttributeHistory::ObservedAt).lt(bucket_end(probed_bucket_start())));
    for condition in instance {
        probe.cond_where(condition);
    }
    probe
}

/// The start of a probed bucket, the instant its fifteen minutes of
/// `observedAt` open.
fn probed_bucket_start() -> SimpleExpr {
    Expr::col((ProbedBucket, TemporalStreamBuckets::BucketStart))
}

/// The buckets of the probed stream in `schema` meeting `window`, read behind
/// a fence by the primary key, latest first.
fn probed_buckets(schema: Option<&DynIden>, window: &BucketWindow) -> SelectStatement {
    let mut buckets = Query::select();
    buckets
        .columns([
            (ProbedBucket, TemporalStreamBuckets::BucketStart),
            (ProbedBucket, TemporalStreamBuckets::ValueExtent),
        ])
        .from(qualified(schema, TemporalStreamBuckets::Table).alias(ProbedBucket))
        .and_where(Expr::col((ProbedBucket, TemporalStreamBuckets::StreamKey)).equals((ProbedStream, TemporalAttributeStreams::StreamKey)))
        .cond_where(window.buckets(&probed_bucket_start()))
        .order_by_expr(probed_bucket_start(), Order::Desc)
        .offset(0);
    buckets
}

/// Narrow `probe` to the streams of the Evolution `of` names: by the surrogate
/// key the stream carries over recorded rows alone; where the branch reads its
/// queue, by the identifier of the stream's identity row, keeping only the
/// rows whose `instance` no queued entry replaces.
fn correlate(probe: &mut SelectStatement, branch: &HistoryBranch, of: &HistoryOf, instance: SimpleExpr) {
    if let Some(key) = branch.evolution_key(of) {
        // clone: the key stays with the read, which every source of it shares.
        probe.and_where(Expr::col((ProbedStream, TemporalAttributeStreams::EntityKey)).eq(key.clone()));
        return;
    }
    probe.join_as(
        JoinType::Join,
        qualified(branch.schema(), Entities::Table),
        ProbedEvolution,
        Expr::col((ProbedEvolution, Entities::EntityKey)).equals((ProbedStream, TemporalAttributeStreams::EntityKey)),
    );
    of.narrow(probe, Expr::col((ProbedEvolution, Entities::Id)));
    if let Some(kept) = kept_beside_pending(
        branch.pending(),
        of,
        HeldInstance {
            entity_id: Expr::col((ProbedEvolution, Entities::Id)),
            attribute_key: Expr::col((ProbedStream, TemporalAttributeStreams::AttributeNameKey)),
            instance,
        },
    ) {
        probe.cond_where(kept);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        bucket_window::BucketWindow,
        history_source::{
            EvolutionColumns,
            HistoryBranch,
            HistoryOf,
            bucketed_geometries::{bucketed_geometries, probed_buckets},
        },
    };
    use andromeda_ngsi_ld_lexicon::{time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use sea_query::{Alias, Condition, Expr, ExprTrait, IntoIden, SelectStatement};

    /// The hour from 2026-11-30T10:00:00Z on `observedAt`.
    fn the_hour() -> BucketWindow {
        let instant = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        BucketWindow::of(
            TimeProp::Observed,
            TimeInterval::Between {
                from: instant("2026-11-30T10:00:00Z"),
                to: instant("2026-11-30T11:00:00Z"),
            },
        )
        .expect("a bounded window on observedAt")
    }

    /// The Evolution of the stage 1 row `e`.
    fn evolution() -> HistoryOf {
        HistoryOf::Evolution(EvolutionColumns {
            id: Expr::col((Alias::new("e"), Alias::new("id"))),
            key: Expr::col((Alias::new("e"), Alias::new("entity_key"))),
        })
    }

    /// The probe of the location keyed 2 of `branch`, every bucket box and
    /// every row with a value passing.
    fn probe(branch: &HistoryBranch) -> SelectStatement {
        bucketed_geometries(
            branch,
            &evolution(),
            AttributeNameKey::from(2),
            &the_hour(),
            Expr::val(true),
            [Condition::all().add(Expr::col((Alias::new("qh"), Alias::new("value_kind"))).ne(0))],
            &Alias::new("qh").into_iden(),
        )
    }

    /// Over recorded rows alone the streams are the Evolution's by key, and
    /// each stream's buckets in the window come from its primary key behind a
    /// fence, latest first, the rows bounded by the bucket beside the window.
    #[test]
    fn a_recorded_branch_reads_an_evolutions_buckets_by_key_behind_a_fence() {
        assert_statement_snapshot!(
            "bucketed-geometries-a-recorded-branch-reads-an-evolutions-buckets-by-key-behind-a-fence",
            probe(&HistoryBranch::live_recorded())
        );
    }

    /// Where the branch reads its queue the streams are the Evolution's by
    /// identifier, and a recorded row a queued entry replaces is left out.
    #[test]
    fn a_queued_branch_names_the_evolution_by_identifier_and_leaves_replaced_rows_out() {
        assert_statement_snapshot!(
            "bucketed-geometries-a-queued-branch-names-the-evolution-by-identifier-and-leaves-replaced-rows-out",
            probe(&HistoryBranch::live())
        );
    }

    /// Over uncompressed history the index on `observedAt` yields a stream's
    /// rows newest first, so the buckets come latest first, and a stream
    /// whose latest bucket in the window holds the only matching row is
    /// decided by the first bucket the fence yields, before any row of an
    /// earlier bucket is read.
    #[test]
    fn a_probe_tries_a_streams_latest_bucket_first() {
        assert_statement_snapshot!(
            "bucketed-geometries-a-probe-tries-a-streams-latest-bucket-first",
            probed_buckets(None, &the_hour())
        );
    }

    #[test]
    fn a_snapshot_reads_its_own_buckets_and_history() {
        assert_statement_snapshot!(
            "bucketed-geometries-a-snapshot-reads-its-own-buckets-and-history",
            probe(&HistoryBranch::recorded_in(Alias::new("snap_7").into_iden()))
        );
    }
}
