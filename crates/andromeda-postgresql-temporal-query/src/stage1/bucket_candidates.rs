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
//! The read bounds two counts. The bucket rows it takes from the index, its
//! own work, stop one past [`BUCKET_ROW_WORK_BOUND`]; the Evolutions those
//! rows name, the work of the walk narrowed to them, stop one past the
//! candidate bound. A stream yields a row for every bucket it spends inside
//! the box, so a static sensor there yields 96 a day and 672 over seven days:
//! fifteen such sensors over a week are 10 080 rows but 15 Evolutions. A page
//! whose rows or Evolutions pass their bound walks instead.
//!
//! The candidates are only Evolutions recorded under a type the selection
//! admits. The bucket index holds no type, so without the test the streams of
//! another type that spends long in the box would fill the bound of every
//! query of the place. Where the branch reads its queue, every queued Entity
//! is a candidate whatever its recorded types, so an intent adding a type
//! never hides an Evolution.
//!
//! Clause 5.7.4.4 applies the geoquery of a split query only once the parts
//! from the Context Sources are aggregated, so an Entity a source contributed
//! is a candidate whatever its local buckets or types hold.

use crate::{
    alias::{Rb, Rs},
    stage1::{
        contributed_candidates::contributed_candidates,
        extent_candidates::EXTENT_SHORT_WALK,
        geometry_overlap::{GeometryOverlap, OverlapReach},
        queued_candidates::{queued_candidates, stream_holder},
    },
};
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, contributed_entities::ContributedEntities};
use andromeda_postgresql_query::{
    bucket_window::BucketWindow,
    geo_reference::ReferenceReading,
    history_source::{HistoryBranch, PendingEntries},
    one_time_gate::candidates::{CandidateRows, Candidates},
    query_names::QueryNames,
    selected_types::SelectedTypes,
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

/// The most candidate Evolutions a page reads before it walks instead.
///
/// A candidate costs the narrowed walk one probe through its buckets, as a
/// stream extent's candidate costs it, so the bound is the extent read's.
pub(super) const BUCKET_CANDIDATE_BOUND: u64 = 10_000;

/// The most bucket rows the read takes from the index before the page walks
/// instead.
///
/// Provisional: five times the candidate bound, until a measurement of
/// reading that many rows against the walk sets it. A stream that stays in
/// the box yields a row a quarter hour: one hour of a fleet reads 35 to 45
/// rows, six hours 124 to 156, and seven days of a static sensor 672, so 74
/// such sensors fit a week's window.
pub(super) const BUCKET_ROW_WORK_BOUND: u64 = 50_000;

/// The bucket rows the geometry buckets' read takes before it names its
/// candidates.
pub(super) const BUCKET_ROWS: CandidateRows = Candidates::FIRST.rows(BUCKET_ROW_WORK_BOUND);

/// The bucket read a temporal geo query admits.
#[derive(Debug, Clone)]
pub(super) struct BucketRead<'q> {
    /// The dictionary key of the `GeoProperty` the query names.
    geoproperty: AttributeNameKey,
    /// The box test over the bucket's box under `rb`.
    overlap: GeometryOverlap,
    /// The window the buckets meet.
    window: BucketWindow,
    /// The types the selection admits, `None` when it admits every type.
    types: Option<SelectedTypes<'q>>,
    /// The Entities a Context Source contributed to a split query.
    contributed: &'q ContributedEntities,
}

impl<'q> BucketRead<'q> {
    /// The bucket read of `compiled`: `None` without a geoquery, for a
    /// window the buckets do not summarise, for a `GeoProperty` the
    /// dictionary never keyed, which no stream records, and for a relation
    /// that admits no box.
    pub(super) fn of(compiled: &'q CompiledTemporalQuery, names: &'q QueryNames) -> Option<BucketRead<'q>> {
        let geo = compiled.entities.geo.as_ref()?;
        let window = BucketWindow::of(compiled.window.timeproperty, compiled.window.interval)?;
        let geoproperty = names.attributes.get_str(geo.geoproperty.as_str())?;
        GeometryOverlap::of(geo, &GeometryBox::stream_bucket(Expr::col((Rb, TemporalStreamBuckets::Extent)))).map(|overlap| BucketRead {
            geoproperty,
            overlap,
            window,
            types: SelectedTypes::of(&compiled.entities, &names.types),
            contributed: &compiled.contributed,
        })
    }

    /// Which bucket boxes the read keeps.
    pub(super) const fn reach(&self) -> OverlapReach {
        self.overlap.reach()
    }

    /// The stream of each bucket of `branch` of the `GeoProperty` in the
    /// window whose box meets the box, once for each such bucket.
    pub(super) fn rows(&self, branch: &HistoryBranch, reading: ReferenceReading) -> SelectStatement {
        let mut rows = Query::select();
        rows.column((Rb, TemporalStreamBuckets::StreamKey))
            .from(qualified(branch.schema(), TemporalStreamBuckets::Table).alias(Rb))
            .and_where(Expr::col((Rb, TemporalStreamBuckets::AttributeNameKey)).eq(self.geoproperty.get()))
            // clone: the test stays available to the statement of another reading
            .and_where(self.overlap.read(reading).clone())
            .cond_where(self.window.buckets(&Expr::col((Rb, TemporalStreamBuckets::BucketStart))));
        rows
    }

    /// The Evolutions of `branch` holding a stream `rows` names, each once,
    /// recorded under a type the selection admits, beside every Entity a
    /// Context Source contributed: their surrogate keys over recorded rows
    /// alone; where the branch reads its queue, their identifiers beside every
    /// queued Entity, whose queued geometries no bucket holds.
    ///
    /// Each subquery yields its keys once before the next reads them, so a
    /// stream is looked up once however many of its buckets the rows hold,
    /// and an Evolution's types are read once however many of its streams
    /// they name.
    pub(super) fn candidates(&self, branch: &HistoryBranch, rows: CandidateRows) -> SelectStatement {
        let mut evolutions = Query::select();
        evolutions
            .distinct()
            .column((Rs, TemporalAttributeStreams::EntityKey))
            .from_subquery(rows.distinct(TemporalStreamBuckets::StreamKey), Rb)
            .join_as(
                JoinType::Join,
                qualified(branch.schema(), TemporalAttributeStreams::Table),
                Rs,
                Expr::col((Rs, TemporalAttributeStreams::StreamKey)).equals((Rb, TemporalStreamBuckets::StreamKey)),
            );
        let mut candidates = Query::select();
        candidates.from_subquery(evolutions.take(), Rs);
        stream_holder(&mut candidates, branch, self.types.as_ref());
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
        bucket_candidates::{BUCKET_CANDIDATE_BOUND, BUCKET_ROW_WORK_BOUND, BUCKET_ROWS, BucketRead},
        query_fixture::{
            candidates_of,
            geo_query,
            ids,
            instant,
            near_query,
            opened,
            point,
            recorded_stage1,
            sensor_names,
            square_query,
            stage1_on,
            walk_of,
            within_the_hour,
        },
    };
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry, positive_distance::PositiveDistance, reach_region::ReachRegion};
    use andromeda_ngsi_ld_query::{
        entity_constraint::EntityConstraint,
        page_window::PageWindow,
        temporal::{
            compiled::CompiledTemporalQuery,
            contributed_entities::{ContributedEntities, ContributedRendering},
            window::TimeInterval,
        },
    };
    use andromeda_postgresql_query::{geo_reference::ReferenceReading, history_source::HistoryBranch, one_time_gate::COUNT_CANDIDATE_BOUND};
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
        let near = GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str(metres).expect("positive distance")),
            min_distance: None,
        };
        region_bounds(&near, &point(&serde_json::json!([longitude, 52.5])))
    }

    /// The four bounds of each rectangle of the region `georel` reaches
    /// around `reference`.
    fn region_bounds(georel: &GeoRel, reference: &Geometry) -> Vec<f64> {
        ReachRegion::of(georel, &reference.planar())
            .rects()
            .expect("a bounded region")
            .iter()
            .flat_map(|rect| [rect.min().x, rect.min().y, rect.max().x, rect.max().y])
            .collect()
    }

    /// The bucket rows `compiled` reads over recorded rows alone.
    fn bucket_rows(compiled: &CompiledTemporalQuery) -> SelectStatement {
        BucketRead::of(compiled, &sensor_names())
            .expect("a bucket read")
            .rows(&HistoryBranch::live_recorded(), ReferenceReading::Inline)
    }

    /// The candidates `compiled` names over `branch` from the bucket rows it
    /// stores.
    fn bucket_candidates(compiled: &CompiledTemporalQuery, branch: &HistoryBranch) -> SelectStatement {
        BucketRead::of(compiled, &sensor_names())
            .expect("a bucket read")
            .candidates(branch, BUCKET_ROWS)
    }

    /// `compiled` with one selector that names no type.
    fn untyped(mut compiled: CompiledTemporalQuery) -> CompiledTemporalQuery {
        compiled.entities.selectors = vec![EntityConstraint::builder().type_selection(None).build()];
        compiled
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
        let single = bucket_rows(&near_query(4.5, "2000"));
        assert_statement_snapshot!("bucket-candidates-the-bucket-read-takes-the-entity-near-envelope-1", single);
        let (_, values) = single.build(PostgresQueryBuilder);
        assert_eq!(doubles(&values), envelope_bounds(4.5, "2000"));

        let split = bucket_rows(&near_query(179.99, "2000"));
        assert_statement_snapshot!("bucket-candidates-the-bucket-read-takes-the-entity-near-envelope-2", split);
        let (_, values) = split.build(PostgresQueryBuilder);
        assert_eq!(doubles(&values), envelope_bounds(179.99, "2000"));
    }

    /// Clause 4.11 bounds `before` above alone, so every bucket starting
    /// before the instant can hold an instance of the window.
    #[test]
    fn a_before_window_bounds_the_buckets_above_only() {
        let statement = bucket_rows(&over(within_the_hour(), TimeInterval::Before(instant("2026-11-30T10:00:00Z"))));
        assert_statement_snapshot!("bucket-candidates-a-before-window-bounds-the-buckets-above-only", statement);
    }

    /// Clause 4.11 bounds `after` below alone, so every bucket ending after
    /// the instant can hold an instance of the window.
    #[test]
    fn an_after_window_bounds_the_buckets_below_only() {
        let statement = bucket_rows(&over(within_the_hour(), TimeInterval::After(instant("2026-11-30T10:00:00Z"))));
        assert_statement_snapshot!("bucket-candidates-an-after-window-bounds-the-buckets-below-only", statement);
    }

    /// `disjoint` against a point excludes no inside, so the query reads no
    /// bucket and takes the step of the window clause 5.7.4.4 makes every
    /// query carry, and the relation stays in the probe of every instance.
    #[test]
    fn a_disjoint_point_query_reads_no_buckets() {
        let compiled = opened(geo_query(GeoRel::Disjoint, &serde_json::json!([4.5, 52.5])));
        assert!(BucketRead::of(&compiled, &sensor_names()).is_none());
        let statement = recorded_stage1(&compiled).select;
        assert_statement_snapshot!("bucket-candidates-a-disjoint-point-query-reads-no-buckets", statement);
    }

    /// `disjoint` against a square and a `minDistance` alone each exclude a
    /// box, so the buckets read are those meeting one of the four strips
    /// around it.
    #[test]
    fn a_disjoint_or_minimum_distance_query_reads_the_buckets_outside_its_exclusion() {
        let far = GeoRel::Near {
            max_distance: None,
            min_distance: Some(PositiveDistance::from_str("10").expect("positive distance")),
        };
        let disjoint = square_query(GeoRel::Disjoint);
        let minimum = geo_query(far.clone(), &serde_json::json!([4.5, 52.5]));
        let square = disjoint.entities.geo.as_ref().expect("a geoquery").geometry().clone();
        for (index, (compiled, georel, reference)) in [(disjoint, GeoRel::Disjoint, square), (minimum, far, point(&serde_json::json!([4.5, 52.5])))]
            .into_iter()
            .enumerate()
        {
            let statement = bucket_rows(&compiled);
            let (_, values) = statement.build(PostgresQueryBuilder);
            assert_eq!(doubles(&values), region_bounds(&georel, &reference));
            assert_eq!(doubles(&values).len(), 16);
            assert_statement_snapshot!(
                format!(
                    "bucket-candidates-a-disjoint-or-minimum-distance-query-reads-the-buckets-outside-its-exclusion-{}",
                    index + 1
                ),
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
        assert!(sql.contains(r#"JOIN "snap_7"."entities" AS "ri""#), "{sql}");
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

    /// The count gates on the rows first and the candidates after them, as
    /// the page does, at the count's own candidate bound.
    #[test]
    fn a_counted_geo_query_counts_under_both_bounds() {
        let stage1 = recorded_stage1(&within_the_hour());
        assert_eq!(stage1.count_planning, StatementPlanning::BoundValues);
        let statement = stage1.count.expect("count requested");
        let sql = statement.to_string(PostgresQueryBuilder);
        assert_eq!(sql.matches(&within_both_bounds(COUNT_CANDIDATE_BOUND)).count(), 1, "{sql}");
        assert_eq!(sql.matches(&beyond_either_bound(COUNT_CANDIDATE_BOUND)).count(), 1, "{sql}");
        assert_statement_snapshot!("bucket-candidates-a-counted-geo-query-counts-under-both-bounds", statement);
    }

    /// The gate of the branch cut from the candidates, its values inline.
    fn within_both_bounds(bound: u64) -> String {
        format!(
            r#"CASE WHEN ((SELECT "counted" FROM "candidates_rows_count") > {BUCKET_ROW_WORK_BOUND}) THEN FALSE ELSE (SELECT "counted" FROM "candidates_count") <= {bound} END"#
        )
    }

    /// The gate of the full walk, its values inline.
    fn beyond_either_bound(bound: u64) -> String {
        format!(
            r#"CASE WHEN ((SELECT "counted" FROM "candidates_rows_count") > {BUCKET_ROW_WORK_BOUND}) THEN TRUE ELSE (SELECT "counted" FROM "candidates_count") > {bound} END"#
        )
    }

    /// The rows are read up to one past the work bound and stored ahead of
    /// the candidates, which read each stream once, each Evolution once, test
    /// its recorded types and stop one past the candidate bound.
    #[test]
    fn the_bucket_read_counts_distinct_evolutions_of_the_selected_types() {
        let candidates = bucket_candidates(&within_the_hour(), &HistoryBranch::live_recorded());
        assert_statement_snapshot!("bucket-candidates-the-bucket-read-counts-distinct-evolutions-of-the-selected-types", candidates);
        let page = recorded_stage1(&within_the_hour()).select.to_string(PostgresQueryBuilder);
        let rows = page.find(r#""candidates_rows" AS  MATERIALIZED"#).expect("the rows are stored");
        let rows_count = page.find(r#""candidates_rows_count" AS  MATERIALIZED"#).expect("the rows are counted");
        let stored = page.find(r#""candidates" AS  MATERIALIZED"#).expect("the candidates are stored");
        assert!(rows < rows_count && rows_count < stored, "{page}");
        assert!(page[rows..rows_count].contains(&format!("LIMIT {}", BUCKET_ROW_WORK_BOUND + 1)), "{page}");
        let candidates = candidates_of(&page);
        assert!(candidates.contains(r#"SELECT DISTINCT "stream_key" FROM "candidates_rows""#), "{candidates}");
        assert!(candidates.contains(r#""ri"."evolution_type_name_keys" @> (ARRAY[1])"#), "{candidates}");
        assert!(page[stored..].contains(&format!("LIMIT {}", BUCKET_CANDIDATE_BOUND + 1)), "{page}");
    }

    /// A selector naming no type admits every type, so a branch over recorded
    /// rows alone reads no identity row.
    #[test]
    fn an_untyped_selection_tests_no_type_before_the_bound() {
        let candidates = bucket_candidates(&untyped(within_the_hour()), &HistoryBranch::live_recorded());
        let sql = candidates.to_string(PostgresQueryBuilder);
        assert!(!sql.contains(r#""ri""#), "{sql}");
        assert_statement_snapshot!("bucket-candidates-an-untyped-selection-tests-no-type-before-the-bound", candidates);
    }

    /// The page's walk runs once the rows pass the work bound or the
    /// candidates pass theirs; the candidate branch runs only within both.
    #[test]
    fn the_gate_walks_when_either_count_passes_its_bound() {
        let page = recorded_stage1(&within_the_hour()).select.to_string(PostgresQueryBuilder);
        let walk = walk_of(&page);
        assert_eq!(walk.matches(&beyond_either_bound(BUCKET_CANDIDATE_BOUND)).count(), 1, "{walk}");
        assert_eq!(walk.matches(&within_both_bounds(BUCKET_CANDIDATE_BOUND)).count(), 0, "{walk}");
        assert_eq!(page.matches(&within_both_bounds(BUCKET_CANDIDATE_BOUND)).count(), 1, "{page}");
    }
}
