//! History as a tenant of a sealed release stored it: the observations and
//! deletions of two Entities in a chunk the columnstore holds and in a later
//! chunk the rowstore holds, and a Snapshot branch holding history of its own
//! in its plain `attribute_history`.

use crate::fixtures::{
    columnstore::{convert_history_to_columnstore, history_chunks_in_columnstore},
    current_state::{insert_entity, insert_evolving_entity, intern_attribute},
    history::{InstanceIdentity, RECORDED_AT, insert_history_row, insert_stream, insert_tombstone},
    rehearsal::at,
    snapshot_records::insert_snapshot,
    statements::name,
    test_error::UpgradeTestError,
};
use andromeda_context_space::{snapshot_branch::SnapshotBranch, snapshot_key::SnapshotKey};
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_upgrade_tests::{release_schema::SealedRelease, upgrade_database::UpgradeDatabase};
use pretty_assertions::assert_eq;
use sea_query::{Asterisk, Expr, Func, Query};
use sqlx::PgPool;
use std::collections::BTreeMap;
use uuid::Uuid;

/// The Entity whose history spans both chunks in two streams.
pub(crate) const ENTITY: &str = "urn:ngsi-ld:Sensor:001";

/// The Entity whose history spans both chunks beside [`ENTITY`]'s.
const NEIGHBOUR: &str = "urn:ngsi-ld:Sensor:002";

/// The second attribute of [`ENTITY`].
const HUMIDITY: &str = "https://example.org/humidity";

/// The Snapshot whose branch holds history of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:history";

/// When the rows of the rowstore chunk were recorded: two weeks after
/// [`RECORDED_AT`], past the seven days a chunk of history spans.
const LATER: &str = "2025-02-10T21:00:00Z";

/// The history rows of one stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StreamRows {
    /// Every row, observations and deletions alike.
    pub(crate) rows: i64,
    /// The deletions among them.
    pub(crate) deletions: i64,
}

impl StreamRows {
    /// The rows of one stream across two chunks.
    const fn with(self, later: StreamRows) -> StreamRows {
        StreamRows {
            rows: self.rows + later.rows,
            deletions: self.deletions + later.deletions,
        }
    }
}

/// What the converted chunk holds of the temperature and humidity streams of
/// [`ENTITY`] and of the neighbour's stream. Each stream holds two rows or
/// more there, one compressed batch, so removing a batch row by row
/// decompresses more than one row.
const CONVERTED: [StreamRows; 3] = [
    StreamRows { rows: 3, deletions: 1 },
    StreamRows { rows: 2, deletions: 0 },
    StreamRows { rows: 2, deletions: 0 },
];

/// What the rowstore chunk holds of the same streams.
const ROWSTORE: [StreamRows; 3] = [
    StreamRows { rows: 1, deletions: 0 },
    StreamRows { rows: 2, deletions: 1 },
    StreamRows { rows: 1, deletions: 0 },
];

/// What the Snapshot's branch holds of its one stream.
const CAPTURED: StreamRows = StreamRows { rows: 3, deletions: 1 };

/// A tenant of a sealed release, holding the history the group upgrades.
pub(crate) struct StoredHistory {
    /// The tenant database, at the release's schema until a test upgrades it.
    pub(crate) database: UpgradeDatabase,
    /// The published Snapshot whose branch holds history of its own.
    pub(crate) snapshot: SnapshotKey,
    /// The temperature and humidity streams of [`ENTITY`].
    pub(crate) entity_streams: [i64; 2],
    /// The stream of the neighbour.
    pub(crate) neighbour_stream: i64,
    /// The stream the Snapshot's branch holds.
    pub(crate) snapshot_stream: i64,
}

impl StoredHistory {
    /// The rows each stream of the live branch holds, as seeded.
    pub(crate) fn live_rows(&self) -> BTreeMap<i64, StreamRows> {
        let [temperature, humidity] = self.entity_streams;
        [temperature, humidity, self.neighbour_stream]
            .into_iter()
            .zip(CONVERTED.into_iter().zip(ROWSTORE).map(|(converted, rowstore)| converted.with(rowstore)))
            .collect()
    }

    /// The rows each stream of the Snapshot's branch holds, as seeded.
    pub(crate) fn snapshot_rows(&self) -> BTreeMap<i64, StreamRows> {
        BTreeMap::from([(self.snapshot_stream, CAPTURED)])
    }

    /// What removing every history row of [`ENTITY`]'s streams leaves of the
    /// live branch, as seeded.
    pub(crate) fn entity_removal(&self) -> EntityRemoval {
        let mut kept = self.live_rows();
        let removed: i64 = self.entity_streams.iter().filter_map(|stream| kept.remove(stream)).map(|rows| rows.rows).sum();
        EntityRemoval {
            kept,
            removed: removed.unsigned_abs(),
        }
    }
}

/// The live branch once every history row of [`ENTITY`]'s streams is removed.
pub(crate) struct EntityRemoval {
    /// The rows each other stream still holds.
    pub(crate) kept: BTreeMap<i64, StreamRows>,
    /// The rows the removal deletes, deletions included.
    pub(crate) removed: u64,
}

impl EntityRemoval {
    /// Holds the live branch of `pool` to the streams and rows the removal
    /// keeps, with the first chunk still in the columnstore and the later one
    /// in the rowstore.
    pub(crate) async fn assert_left_in(&self, pool: &PgPool) -> Result<(), UpgradeTestError> {
        assert_eq!(rows_by_stream(pool).await?, self.kept);
        assert_eq!(history_chunks_in_columnstore(pool).await?, [true, false]);
        Ok(())
    }
}

/// Records `rows` on `stream_key` at `recorded_at`, observations first, each
/// row an instance of its own.
async fn record(pool: &PgPool, stream_key: i64, recorded_at: &str, rows: StreamRows) -> Result<(), UpgradeTestError> {
    for _ in 0..rows.rows - rows.deletions {
        let instance = Uuid::new_v4().to_string();
        insert_history_row(pool, stream_key, recorded_at, &InstanceIdentity::Generated(&instance), &[]).await?;
    }
    for _ in 0..rows.deletions {
        insert_tombstone(pool, stream_key, recorded_at, &Uuid::new_v4().to_string(), Vec::new()).await?;
    }
    Ok(())
}

/// A tenant at the schema `release` sealed holding the group's history. The
/// first chunk is written and converted to the columnstore with the layout the
/// broker gives it, then the later chunk is written, so it stays in the
/// rowstore, and the Snapshot's branch is written last.
pub(crate) async fn stored_history(release: SealedRelease) -> Result<StoredHistory, UpgradeTestError> {
    let (database, keys) = at(release).await?;
    let pool = database.pool();
    let humidity = intern_attribute(pool, HUMIDITY).await?;
    let entity_key = insert_evolving_entity(pool, ENTITY, &[keys.store]).await?;
    let neighbour_key = insert_evolving_entity(pool, NEIGHBOUR, &[keys.store]).await?;
    let streams = [
        insert_stream(pool, entity_key, keys.temperature).await?,
        insert_stream(pool, entity_key, humidity).await?,
        insert_stream(pool, neighbour_key, keys.temperature).await?,
    ];
    for (stream, rows) in streams.into_iter().zip(CONVERTED) {
        record(pool, stream, RECORDED_AT, rows).await?;
    }
    convert_history_to_columnstore(pool).await?;
    for (stream, rows) in streams.into_iter().zip(ROWSTORE) {
        record(pool, stream, LATER, rows).await?;
    }
    assert_eq!(history_chunks_in_columnstore(pool).await?, [true, false]);
    let snapshot = insert_snapshot(&database, SNAPSHOT, SnapshotBranch::Published, release).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured_key = insert_entity(&branch, ENTITY).await?;
    let snapshot_stream = insert_stream(&branch, captured_key, keys.temperature).await?;
    record(&branch, snapshot_stream, RECORDED_AT, CAPTURED).await?;
    branch.close().await;
    let [temperature, humidity_stream, neighbour_stream] = streams;
    Ok(StoredHistory {
        database,
        snapshot,
        entity_streams: [temperature, humidity_stream],
        neighbour_stream,
        snapshot_stream,
    })
}

/// The history rows of each stream of the branch `pool` resolves to. Only a
/// deletion carries `deleted_at`, so its count is the stream's deletions.
pub(crate) async fn rows_by_stream(pool: &PgPool) -> Result<BTreeMap<i64, StreamRows>, UpgradeTestError> {
    let select = Query::select()
        .column(name("stream_key"))
        .expr(Func::count(Expr::col(Asterisk)))
        .expr(Func::count(Expr::col(name("deleted_at"))))
        .from(name("attribute_history"))
        .group_by_col(name("stream_key"))
        .to_owned();
    let rows = select.to_query_as::<(i64, i64, i64)>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|(stream, rows, deletions)| (stream, StreamRows { rows, deletions }))
        .collect())
}
