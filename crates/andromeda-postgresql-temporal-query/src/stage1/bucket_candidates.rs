//! The candidates of a temporal geo query (clause 4.10) whose window is on
//! `observedAt` and opens or closes at an instant: the Evolutions holding a
//! stream of the `GeoProperty` with a bucket of `observedAt` that meets the
//! window and whose box meets the box the relation admits, read from the
//! bucket index.
//!
//! Clause 5.7.4.4 step S3 keeps an Entity one of whose in-window instances of
//! the `GeoProperty` meets the relation. Every geometry a stream recorded in a
//! bucket lies inside the bucket's box, so a stream none of whose buckets in
//! the window meets the box holds no instance there that can meet it. The
//! boxes never shrink, so the per-Entity probe rechecks every candidate
//! against the window and the exact relation.
//!
//! The bound counts bucket rows, not streams: the index yields rows, and a
//! long window yields many of one stream. The read takes one row past the
//! bound, the limit fencing it from the stream lookup, and a page whose read
//! reaches it walks instead.
//!
//! Clause 5.7.4.4 applies the geoquery of a split query only once the parts
//! from the Context Sources are aggregated, so an Entity a source contributed
//! is a candidate whatever its local buckets hold.

use crate::{
    alias::{Rb, Rs},
    stage1::{
        contributed_candidates::contributed_candidates,
        extent_candidates::EXTENT_SHORT_WALK,
        geometry_overlap::GeometryOverlap,
        queued_candidates::{queued_candidates, stream_holder},
    },
};
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, contributed_entities::ContributedEntities};
use andromeda_postgresql_query::{
    bucket_window::BucketWindow,
    error::RenderError,
    geo_reference::ReferenceReading,
    history_source::{HistoryBranch, PendingEntries},
    one_time_gate::bounded,
    query_names::QueryNames,
    stored_geometry::GeometryBox,
};
use andromeda_postgresql_schema::temporal::{TemporalAttributeStreams, TemporalStreamBuckets};
use andromeda_postgresql_seaquery::branch::qualified;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Expr, ExprTrait, JoinType, Query, SelectStatement, UnionType};

/// How many Evolutions a geo page whose window the buckets summarise walks
/// before it reads the candidates: as many as a page reading the extents
/// walks, since an Evolution's probe through its buckets costs no more than
/// its probe of every in-window instance.
pub(super) const BUCKET_SHORT_WALK: u32 = EXTENT_SHORT_WALK;

/// The most bucket rows a page reads before it walks instead.
///
/// A bucket row costs the read what a stream's extent costs it, one index
/// entry and one distinct key, so the bound is the extent read's. A one-hour
/// window over a fleet reads 35 to 45 rows, a six-hour one 124 to 156.
pub(super) const BUCKET_ROW_BOUND: u64 = 10_000;

/// The bucket read a temporal geo query admits.
#[derive(Debug, Clone)]
pub(super) struct BucketRead<'q> {
    /// The dictionary key of the `GeoProperty` the query names.
    geoproperty: AttributeNameKey,
    /// The box test over the bucket's box under `rb`.
    overlap: GeometryOverlap,
    /// The window the buckets meet.
    window: BucketWindow,
    /// The Entities a Context Source contributed to a split query.
    contributed: &'q ContributedEntities,
}

impl<'q> BucketRead<'q> {
    /// The bucket read of `compiled`: `None` without a geoquery, for a
    /// window the buckets do not summarise, for a `GeoProperty` the
    /// dictionary never keyed, which no stream records, and for a relation
    /// that admits no box.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::ReferenceGeometryEncoding`] when the reference
    /// geometry has no EWKB spelling the store can bind.
    pub(super) fn of(compiled: &'q CompiledTemporalQuery, names: &QueryNames) -> Result<Option<BucketRead<'q>>, RenderError> {
        let Some(geo) = &compiled.entities.geo else {
            return Ok(None);
        };
        let Some(window) = BucketWindow::of(compiled.window.timeproperty, compiled.window.interval) else {
            return Ok(None);
        };
        let Some(geoproperty) = names.attributes.get_str(geo.geoproperty.as_str()) else {
            return Ok(None);
        };
        Ok(
            GeometryOverlap::of(geo, &GeometryBox::stream_bucket(Expr::col((Rb, TemporalStreamBuckets::Extent))))?.map(|overlap| BucketRead {
                geoproperty,
                overlap,
                window,
                contributed: &compiled.contributed,
            }),
        )
    }

    /// The Evolutions of `branch` holding a stream of the `GeoProperty` with
    /// a bucket in the window whose box meets the box, once for each such
    /// bucket up to one past the bound, beside every Entity a Context Source
    /// contributed: their surrogate keys over recorded rows alone; where the
    /// branch reads its queue, their identifiers beside every queued Entity,
    /// whose queued geometries no bucket holds.
    pub(super) fn candidates(&self, branch: &HistoryBranch, reading: ReferenceReading) -> SelectStatement {
        let mut buckets = Query::select();
        buckets
            .column((Rb, TemporalStreamBuckets::StreamKey))
            .from(qualified(branch.schema(), TemporalStreamBuckets::Table).alias(Rb))
            .and_where(Expr::col((Rb, TemporalStreamBuckets::AttributeNameKey)).eq(self.geoproperty.get()))
            // clone: the test stays available to the statement of another reading
            .and_where(self.overlap.read(reading).clone())
            .cond_where(self.window.buckets(&Expr::col((Rb, TemporalStreamBuckets::BucketStart))));
        let mut candidates = Query::select();
        candidates.from_subquery(bounded(buckets, BUCKET_ROW_BOUND), Rb).join_as(
            JoinType::Join,
            qualified(branch.schema(), TemporalAttributeStreams::Table),
            Rs,
            Expr::col((Rs, TemporalAttributeStreams::StreamKey)).equals((Rb, TemporalStreamBuckets::StreamKey)),
        );
        stream_holder(&mut candidates, branch);
        if let Some(contributed) = contributed_candidates(branch, self.contributed) {
            candidates.union(UnionType::All, contributed);
        }
        match branch.pending() {
            PendingEntries::Absent => {}
            PendingEntries::Unioned => {
                candidates.union(UnionType::All, queued_candidates(branch));
            }
        }
        candidates
    }
}

#[cfg(test)]
mod tests {
    use crate::stage1::{
        bucket_candidates::BucketRead,
        query_fixture::{geo_query, ids, instant, near_query, opened, point, recorded_stage1, sensor_names, stage1_on, within_the_hour},
    };
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, great_circle::great_circle_bounds, near_envelope::NearEnvelope, positive_distance::PositiveDistance};
    use andromeda_ngsi_ld_query::{
        page_window::PageWindow,
        temporal::{
            compiled::CompiledTemporalQuery,
            contributed_entities::{ContributedEntities, ContributedRendering},
            window::TimeInterval,
        },
    };
    use andromeda_postgresql_query::{geo_reference::ReferenceReading, history_source::HistoryBranch};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, IntoIden, PostgresQueryBuilder, SelectStatement, Value, Values};
    use std::str::FromStr;

    /// The marker of a bucket probe: the fenced read of one stream's buckets.
    const BUCKET_PROBE: &str = r#"FROM "temporal_stream_buckets" AS "qb" WHERE "qb"."stream_key" = "qs"."stream_key""#;

    /// The doubles `values` binds, in order.
    fn doubles(values: &Values) -> Vec<f64> {
        values
            .0
            .iter()
            .filter_map(|value| if let Value::Double(Some(double)) = value { Some(*double) } else { None })
            .collect()
    }

    /// The four bounds of each rectangle of the near envelope of `metres`
    /// around `longitude`, 52.5.
    fn envelope_bounds(longitude: f64, metres: &str) -> Vec<f64> {
        let reference = great_circle_bounds(&point(&serde_json::json!([longitude, 52.5])).planar()).expect("a point has bounds");
        NearEnvelope::around(reference, PositiveDistance::from_str(metres).expect("positive distance"))
            .rects()
            .iter()
            .flat_map(|rect| [rect.min().x, rect.min().y, rect.max().x, rect.max().y])
            .collect()
    }

    /// The candidates `compiled` reads from the buckets over recorded rows
    /// alone.
    fn bucket_candidates(compiled: &CompiledTemporalQuery) -> SelectStatement {
        BucketRead::of(compiled, &sensor_names())
            .expect("renders")
            .expect("a bucket read")
            .candidates(&HistoryBranch::live_recorded(), ReferenceReading::Inline)
    }

    /// `compiled` over `interval` on `observedAt`.
    fn over(mut compiled: CompiledTemporalQuery, interval: TimeInterval) -> CompiledTemporalQuery {
        compiled.window.interval = interval;
        compiled
    }

    #[test]
    fn a_within_query_over_a_between_window_reads_the_buckets() {
        let stage1 = recorded_stage1(&within_the_hour());
        assert_eq!(stage1.planning, StatementPlanning::GenericGatedBranches);
        let statement = stage1.select;
        assert_statement_snapshot!("bucket-candidates-a-within-query-over-a-between-window-reads-the-buckets", statement);
    }

    /// The page is planned once per connection, so it reads the reference
    /// once per execution; its count is planned with its values and spells
    /// it in.
    #[test]
    fn the_page_reads_the_reference_once_and_its_count_spells_it_in() {
        let stage1 = recorded_stage1(&within_the_hour());
        assert_eq!(stage1.planning, StatementPlanning::GenericGatedBranches);
        assert_eq!(stage1.count_planning, StatementPlanning::BoundValues);
        let page = stage1.select.to_string(PostgresQueryBuilder);
        let count = stage1.count.expect("count requested").to_string(PostgresQueryBuilder);
        let reference = "ST_MakeValid(ST_GeomFromEWKB(";
        let once = format!("(SELECT {reference}");
        assert!(page.contains(reference), "{page}");
        assert_eq!(page.matches(&once).count(), page.matches(reference).count(), "{page}");
        assert!(count.contains(reference), "{count}");
        assert_eq!(count.matches(&once).count(), 0, "{count}");
    }

    #[test]
    fn the_bucket_read_takes_the_entity_near_envelope() {
        let single = bucket_candidates(&near_query(4.5, "2000"));
        assert_statement_snapshot!("bucket-candidates-the-bucket-read-takes-the-entity-near-envelope-1", single);
        let (_, values) = single.build(PostgresQueryBuilder);
        assert_eq!(doubles(&values), envelope_bounds(4.5, "2000"));

        let split = bucket_candidates(&near_query(179.99, "2000"));
        assert_statement_snapshot!("bucket-candidates-the-bucket-read-takes-the-entity-near-envelope-2", split);
        let (_, values) = split.build(PostgresQueryBuilder);
        assert_eq!(doubles(&values), envelope_bounds(179.99, "2000"));
    }

    /// Clause 4.11 bounds `before` above alone, so every bucket starting
    /// before the instant can hold an instance of the window.
    #[test]
    fn a_before_window_bounds_the_buckets_above_only() {
        let statement = bucket_candidates(&over(within_the_hour(), TimeInterval::Before(instant("2026-11-30T10:00:00Z"))));
        assert_statement_snapshot!("bucket-candidates-a-before-window-bounds-the-buckets-above-only", statement);
    }

    /// Clause 4.11 bounds `after` below alone, so every bucket ending after
    /// the instant can hold an instance of the window.
    #[test]
    fn an_after_window_bounds_the_buckets_below_only() {
        let statement = bucket_candidates(&over(within_the_hour(), TimeInterval::After(instant("2026-11-30T10:00:00Z"))));
        assert_statement_snapshot!("bucket-candidates-an-after-window-bounds-the-buckets-below-only", statement);
    }

    /// Neither relation admits a box, so the query reads no bucket and takes
    /// the step of the window clause 5.7.4.4 makes every query carry, and the
    /// relation stays in the probe of every instance.
    #[test]
    fn a_disjoint_or_minimum_distance_query_reads_no_buckets() {
        let far = geo_query(
            GeoRel::Near {
                max_distance: None,
                min_distance: Some(PositiveDistance::from_str("10").expect("positive distance")),
            },
            &serde_json::json!([4.5, 52.5]),
        );
        for (index, compiled) in [opened(geo_query(GeoRel::Disjoint, &serde_json::json!([4.5, 52.5]))), opened(far)]
            .into_iter()
            .enumerate()
        {
            assert!(BucketRead::of(&compiled, &sensor_names()).expect("renders").is_none());
            let statement = recorded_stage1(&compiled).select;
            assert_statement_snapshot!(
                format!("bucket-candidates-a-disjoint-or-minimum-distance-query-reads-no-buckets-{}", index + 1),
                statement
            );
        }
    }

    /// The short walk, the walk narrowed to the candidates and the full walk
    /// probe each Evolution through its buckets alike, so an Evolution with
    /// no bucket meeting the window and the box reads no history row on any
    /// of them.
    #[test]
    fn every_branch_probes_through_the_buckets() {
        let statement = recorded_stage1(&within_the_hour()).select;
        let sql = statement.to_string(PostgresQueryBuilder);
        assert_eq!(sql.matches(BUCKET_PROBE).count(), 3, "{sql}");
        assert_statement_snapshot!("bucket-candidates-every-branch-probes-through-the-buckets", statement);
    }

    #[test]
    fn a_queued_branch_admits_every_queued_entity_and_probes_its_queue() {
        let statement = stage1_on(&HistoryBranch::live(), &within_the_hour(), &PageWindow::offset(20, 0)).select;
        assert_statement_snapshot!("bucket-candidates-a-queued-branch-admits-every-queued-entity-and-probes-its-queue", statement);
    }

    #[test]
    fn a_snapshot_reads_its_own_buckets() {
        let statement = stage1_on(
            &HistoryBranch::recorded_in(Alias::new("snap_7").into_iden()),
            &within_the_hour(),
            &PageWindow::offset(20, 0),
        )
        .select;
        let sql = statement.to_string(PostgresQueryBuilder);
        assert!(sql.contains(r#"FROM "snap_7"."temporal_stream_buckets" AS "rb""#), "{sql}");
        assert!(!sql.contains(r#"FROM "temporal_stream_buckets""#), "{sql}");
        assert_statement_snapshot!("bucket-candidates-a-snapshot-reads-its-own-buckets", statement);
    }

    /// Clause 5.7.4.4 applies the geoquery of a split query only to the
    /// aggregated Entities, so a contributed Entity is a candidate whatever
    /// its local buckets hold, and the residual still exempts it.
    #[test]
    fn a_contributed_entity_is_a_candidate_whatever_its_buckets() {
        let mut compiled = within_the_hour();
        compiled.contributed = ContributedEntities::new(ids(&["urn:ngsi-ld:Sensor:000009"]), ContributedRendering::Local);
        let statement = recorded_stage1(&compiled).select;
        assert_statement_snapshot!("bucket-candidates-a-contributed-entity-is-a-candidate-whatever-its-buckets", statement);
    }

    #[test]
    fn a_counted_geo_query_counts_under_the_bucket_bound() {
        let stage1 = recorded_stage1(&within_the_hour());
        assert_eq!(stage1.count_planning, StatementPlanning::BoundValues);
        let statement = stage1.count.expect("count requested");
        assert_statement_snapshot!("bucket-candidates-a-counted-geo-query-counts-under-the-bucket-bound", statement);
    }
}
