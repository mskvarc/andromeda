//! Every branch fills one bucket per stream and fifteen-minute step of
//! `observedAt` from the geometries its history recorded, in a chunk the
//! columnstore holds and in one the rowstore holds: a static geometry keeps its
//! own box, geometries with different boxes widen it outwards to the grid of
//! 0.01 degree, a geometry with altitude is boxed flat, a recorded reach boxes
//! its geometry, and a row without `observedAt`, an empty geometry, a deletion
//! and a stream holding no geometry fill no bucket.

use crate::fixtures::{
    columnstore::{convert_history_to_columnstore, history_chunks_in_columnstore},
    current_state::{insert_entity, insert_evolving_entity, intern_attribute},
    database_catalog::index_definition_in,
    history::{GeometryObservation, InstanceIdentity, RECORDED_AT, insert_geometry_history_row, insert_history_row, insert_stream, insert_tombstone},
    rehearsal::{Keys, at},
    snapshot_records::insert_snapshot,
    statements::{count_rows, instant, name},
    test_error::UpgradeTestError,
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_postgresql_branch::snapshot_schema_name;
use andromeda_postgresql_seaquery::{
    postgis_envelope::{st_xmax, st_xmin, st_ymax, st_ymin},
    statement::Statement,
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, Query};
use sqlx::PgPool;
use uuid::Uuid;

/// The Snapshot whose branch holds history of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:buckets";

/// The `GeoProperty` the parked and the moving streams record.
const POSITION: &str = "https://example.org/position";

/// The `GeoProperty` the stream recording a reach records.
const AREA: &str = "https://example.org/area";

/// The `GeoProperty` the Snapshot's stream records.
const CAPTURED_POSITION: &str = "https://example.org/captured-position";

/// How far a widened side may lie from its grid line: a side is a whole
/// number of cells of 0.01 degree computed in double precision.
const GRID_TOLERANCE: f64 = 1e-9;

/// A static position observed twice in one bucket, the second time recorded
/// twenty minutes after [`RECORDED_AT`], a later step of the write clock.
const PARKED: [GeometryObservation<'static>; 2] = [
    GeometryObservation {
        recorded_at: RECORDED_AT,
        observed_at: Some("2025-01-27T21:01:00Z"),
        wkt: "POINT(10 45)",
        reach: None,
    },
    GeometryObservation {
        recorded_at: "2025-01-27T21:20:00Z",
        observed_at: Some("2025-01-27T21:05:00Z"),
        wkt: "POINT(10 45)",
        reach: None,
    },
];

/// Two positions of one bucket, the second with altitude, a position without
/// `observedAt` and an empty geometry in a bucket of its own, all in the chunk
/// the columnstore takes.
const MOVING_CONVERTED: [GeometryObservation<'static>; 4] = [
    GeometryObservation {
        recorded_at: RECORDED_AT,
        observed_at: Some("2025-01-27T21:01:00Z"),
        wkt: "POINT(10.001 45.002)",
        reach: None,
    },
    GeometryObservation {
        recorded_at: RECORDED_AT,
        observed_at: Some("2025-01-27T21:02:00Z"),
        wkt: "POINT Z (10.004 45.006 120)",
        reach: None,
    },
    GeometryObservation {
        recorded_at: RECORDED_AT,
        observed_at: None,
        wkt: "POINT(50 50)",
        reach: None,
    },
    GeometryObservation {
        recorded_at: RECORDED_AT,
        observed_at: Some("2025-01-27T21:40:00Z"),
        wkt: "POINT EMPTY",
        reach: None,
    },
];

/// A position recorded two weeks after [`RECORDED_AT`], past the seven days a
/// chunk of history spans, so it stays in the rowstore.
const MOVING_IN_THE_ROWSTORE: [GeometryObservation<'static>; 1] = [GeometryObservation {
    recorded_at: "2025-02-10T21:00:00Z",
    observed_at: Some("2025-02-10T20:59:00Z"),
    wkt: "POINT(12 46)",
    reach: None,
}];

/// A position recorded beside its great-circle reach.
const ZONE: [GeometryObservation<'static>; 1] = [GeometryObservation {
    recorded_at: RECORDED_AT,
    observed_at: Some("2025-01-27T21:03:00Z"),
    wkt: "POINT(10 45)",
    reach: Some("POLYGON((9 44, 11 44, 11 46, 9 46, 9 44))"),
}];

/// The position the Snapshot's branch recorded.
const CAPTURED: [GeometryObservation<'static>; 1] = [GeometryObservation {
    recorded_at: RECORDED_AT,
    observed_at: Some("2025-01-27T21:01:00Z"),
    wkt: "POINT(20 50)",
    reach: None,
}];

/// One bucket the upgrade fills: its stream, its start, the end of the step of
/// the write clock its latest row was recorded in, its attribute, and its box
/// as `[xmin, ymin, xmax, ymax]`.
struct FilledBucket {
    /// The stream the bucket summarises.
    stream: i64,
    /// The first instant of the bucket.
    start: &'static str,
    /// The end of the fifteen-minute step holding the latest `recorded_at`.
    recorded_through: &'static str,
    /// The stream's attribute key.
    attribute: i32,
    /// The bucket's box.
    bounds: [f64; 4],
}

/// The geometry streams of the live branch and their attributes.
struct LiveStreams {
    /// The stream of the parked vehicle's position.
    parked: i64,
    /// The stream of the moving vehicle's position.
    moving: i64,
    /// The stream of the zone's area.
    zone: i64,
    /// The key of [`POSITION`].
    position: i32,
    /// The key of [`AREA`].
    area: i32,
}

impl LiveStreams {
    /// Every bucket the upgrade fills in the live branch. The moving stream's
    /// two positions of one bucket widen it to the grid, 10.001 down to 10 and
    /// 45.006 up to 45.01.
    fn buckets(&self) -> Vec<FilledBucket> {
        vec![
            FilledBucket {
                stream: self.parked,
                start: "2025-01-27T21:00:00Z",
                recorded_through: "2025-01-27T21:30:00Z",
                attribute: self.position,
                bounds: [10.0, 45.0, 10.0, 45.0],
            },
            FilledBucket {
                stream: self.moving,
                start: "2025-01-27T21:00:00Z",
                recorded_through: "2025-01-27T21:15:00Z",
                attribute: self.position,
                bounds: [10.0, 45.0, 10.01, 45.01],
            },
            FilledBucket {
                stream: self.moving,
                start: "2025-02-10T20:45:00Z",
                recorded_through: "2025-02-10T21:15:00Z",
                attribute: self.position,
                bounds: [12.0, 46.0, 12.0, 46.0],
            },
            FilledBucket {
                stream: self.zone,
                start: "2025-01-27T21:00:00Z",
                recorded_through: "2025-01-27T21:15:00Z",
                attribute: self.area,
                bounds: [9.0, 44.0, 11.0, 46.0],
            },
        ]
    }
}

/// Records `observations` on `stream`.
async fn record(pool: &PgPool, stream: i64, observations: &[GeometryObservation<'_>]) -> Result<(), UpgradeTestError> {
    for observation in observations {
        insert_geometry_history_row(pool, stream, observation).await?;
    }
    Ok(())
}

/// Writes the live branch's streams, the first chunk's rows converted to the
/// columnstore before the rowstore chunk's row is written. The moving stream
/// also holds a deletion, and the parked vehicle a stream of numbers.
async fn seed_live(pool: &PgPool, keys: Keys) -> Result<LiveStreams, UpgradeTestError> {
    let position = intern_attribute(pool, POSITION).await?;
    let area = intern_attribute(pool, AREA).await?;
    let parked = insert_evolving_entity(pool, "urn:ngsi-ld:Vehicle:parked", &[keys.store]).await?;
    let moving = insert_evolving_entity(pool, "urn:ngsi-ld:Vehicle:moving", &[keys.store]).await?;
    let zone = insert_evolving_entity(pool, "urn:ngsi-ld:Zone:reach", &[keys.store]).await?;
    let streams = LiveStreams {
        parked: insert_stream(pool, parked, position).await?,
        moving: insert_stream(pool, moving, position).await?,
        zone: insert_stream(pool, zone, area).await?,
        position,
        area,
    };
    let temperature = insert_stream(pool, parked, keys.temperature).await?;
    record(pool, streams.parked, &PARKED).await?;
    record(pool, streams.moving, &MOVING_CONVERTED).await?;
    insert_tombstone(pool, streams.moving, RECORDED_AT, &Uuid::new_v4().to_string(), Vec::new()).await?;
    record(pool, streams.zone, &ZONE).await?;
    insert_history_row(pool, temperature, RECORDED_AT, &InstanceIdentity::Generated(&Uuid::new_v4().to_string()), &[]).await?;
    convert_history_to_columnstore(pool).await?;
    record(pool, streams.moving, &MOVING_IN_THE_ROWSTORE).await?;
    assert_eq!(history_chunks_in_columnstore(pool).await?, [true, false]);
    Ok(streams)
}

/// The box of the bucket `expected` names in the branch `pool` resolves to,
/// found by its stream, start, step of the write clock and attribute alike,
/// `None` when the branch holds no such bucket.
async fn bounds_of(pool: &PgPool, expected: &FilledBucket) -> Result<Option<[f64; 4]>, UpgradeTestError> {
    let extent = || Expr::col(name("value_extent"));
    let select = Query::select()
        .expr(st_xmin(extent()))
        .expr(st_ymin(extent()))
        .expr(st_xmax(extent()))
        .expr(st_ymax(extent()))
        .from(name("temporal_stream_buckets"))
        .and_where(Expr::col(name("stream_key")).eq(expected.stream))
        .and_where(Expr::col(name("bucket_start")).eq(instant(expected.start)))
        .and_where(Expr::col(name("recorded_through")).eq(instant(expected.recorded_through)))
        .and_where(Expr::col(name("attribute_name_key")).eq(expected.attribute))
        .to_owned();
    let bounds = select.to_query_as::<(f64, f64, f64, f64)>().fetch_optional(pool).await?;
    Ok(bounds.map(|(xmin, ymin, xmax, ymax)| [xmin, ymin, xmax, ymax]))
}

/// Holds the branch `pool` resolves to to exactly the `expected` buckets.
async fn assert_buckets(pool: &PgPool, expected: &[FilledBucket]) -> Result<(), UpgradeTestError> {
    assert_eq!(
        count_rows(pool, "temporal_stream_buckets").await?,
        i64::try_from(expected.len()).expect("a handful of buckets")
    );
    for bucket in expected {
        let Some(bounds) = bounds_of(pool, bucket).await? else {
            panic!(
                "no bucket of stream {} starting {} through {}",
                bucket.stream, bucket.start, bucket.recorded_through
            );
        };
        for (side, (filled, wanted)) in bounds.iter().zip(bucket.bounds).enumerate() {
            assert!(
                (filled - wanted).abs() < GRID_TOLERANCE,
                "stream {} bucket {} side {side}: {filled} against {wanted}",
                bucket.stream,
                bucket.start
            );
        }
    }
    Ok(())
}

/// Holds the bucket index of `schema` to its definition.
async fn assert_bucket_index(pool: &PgPool, schema: &str) -> Result<(), UpgradeTestError> {
    assert_eq!(
        index_definition_in(pool, schema, "idx_temporal_stream_buckets_value_extent").await?,
        Some(format!(
            "CREATE INDEX idx_temporal_stream_buckets_value_extent ON {schema}.temporal_stream_buckets USING gist (attribute_name_key, value_extent, bucket_start)"
        ))
    );
    Ok(())
}

async fn every_branch_fills_one_bucket_per_stream_and_step_of_observed_at_from_the_geometries_it_recorded(
    release: SealedRelease,
) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let live = seed_live(database.pool(), keys).await?;
    let captured_position = intern_attribute(database.pool(), CAPTURED_POSITION).await?;
    let snapshot = insert_snapshot(&database, SNAPSHOT, SnapshotBranch::Published, release).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured = insert_entity(&branch, "urn:ngsi-ld:Vehicle:captured").await?;
    let captured_stream = insert_stream(&branch, captured, captured_position).await?;
    record(&branch, captured_stream, &CAPTURED).await?;
    branch.close().await;

    database.migrate_to_current().await?;

    assert_buckets(database.pool(), &live.buckets()).await?;
    assert_bucket_index(database.pool(), "public").await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured_bucket = FilledBucket {
        stream: captured_stream,
        start: "2025-01-27T21:00:00Z",
        recorded_through: "2025-01-27T21:15:00Z",
        attribute: captured_position,
        bounds: [20.0, 50.0, 20.0, 50.0],
    };
    assert_buckets(&branch, &[captured_bucket]).await?;
    assert_bucket_index(&branch, &snapshot_schema_name(snapshot, SnapshotBranch::Published)).await?;
    branch.close().await;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(every_branch_fills_one_bucket_per_stream_and_step_of_observed_at_from_the_geometries_it_recorded);
