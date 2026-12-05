//! PostgreSQL source of the entity locations an entity spatial index is built
//! and caught up from.
//!
//! Every read returns, in the one statement that reads the rows, the `xmax` of
//! that statement's snapshot and the transactions still in progress below it.
//! Every transaction below `xmax` and not in progress had committed or aborted
//! when the snapshot was taken, so a row it wrote is either in the read or was
//! overwritten by a later one. Every row the read could not see carries a
//! `written_xid` at or above `xmax` or among those in progress. Reading the rows
//! written at or above the previous read's `xmax`, or by one of its in-progress
//! transactions, therefore misses no change the previous read did not already
//! hold, whichever broker process committed it, and reads none it held. A
//! transaction left open somewhere in the cluster stays in the list and costs
//! one index probe, rather than holding a lower bound back.
//!
//! A change read also stops below the `xmax` of its own snapshot. Every row the
//! snapshot sees was written by a transaction below that `xmax`, so the bound
//! drops no change. It drops a row restored from a dump of another cluster,
//! whose `written_xid` may lie ahead of this cluster's counter. The full read
//! that seeds the index holds such a row already, and without the bound every
//! change read would return it again until the counter passed it. A later
//! write restamps the row with this cluster's identifier.
//!
//! A full read and an unbounded change read each run in a transaction of their
//! own on an idle connection of the pool. A bounded change read runs as one
//! statement on a connection of the read share, as a page of a query does: on
//! an idle session of the share opened with its planning, with no transaction,
//! and otherwise on a connection of the pool in a transaction of its own that
//! sets the planning. One statement takes one snapshot either way, so its
//! horizon row and its changed rows agree.
//!
//! A full read returns a row per located entity, millions for a large tenant.
//! Its rows are fetched as a stream and handed to the sink a batch at a time,
//! each batch decoded and taken in on the blocking pool, so neither the rows
//! nor the decoded locations are ever held whole, and the decode holds no async
//! worker the tenant's requests run on. An unbounded change read returns a row
//! per entity changed above its horizon and is decoded on the blocking pool in
//! one piece. A bounded change read returns at most a few thousand rows and is
//! decoded inline, where a thread hand-off would cost more than the decode.

/// The rows a location read returns, and what they decode to.
mod location_rows;
/// The statements a location read runs, and how each reaches the store.
mod location_statements;

use crate::{
    entity::{
        port::spatial_snapshot::{
            location_rows::{DecodedRows, LocationRow, decode_batch, decode_bounded_rows, decode_rows, location_rows_of, record_horizon},
            location_statements::{BOUNDED_CHANGE_PLANNING, BoundHorizon, LocationFilter, bounded_changes_statement, locations_statement, read_transaction},
        },
        repo::EntityRepository,
    },
    store_fault::{contract_broken, persistence_failure},
};
use andromeda_entity::{
    entity_invariant::EntityInvariant,
    error::EntityError,
    port::spatial_snapshot::{BoundedChangeRead, ChangeHorizon, EntitySpatialSnapshotSource, LocationRead, LocationSink},
};
use andromeda_postgresql_pool::{idle_checkout::read_idle, pool_share::PoolLane};
use andromeda_postgresql_seaquery::statement::Statement;
use async_trait::async_trait;
use futures::{TryStreamExt, stream::TryChunksError};
use std::{num::NonZeroUsize, sync::Arc};
use tokio::task::spawn_blocking;
use tracing::error;

/// How many rows of a full read are decoded and handed to the sink together.
///
/// A batch costs one hand-off to the blocking pool, little beside its decode,
/// and a batch of large polygons stays a few MiB.
const FULL_READ_BATCH: usize = 1_024;

impl EntityRepository {
    /// Run one location read, in a transaction of its own begun as
    /// [`read_transaction`] sets out, on an idle connection of the pool, and
    /// once more on a probed one when the idle connection was lost.
    async fn location_rows(&self, filter: LocationFilter<'_>) -> Result<Vec<LocationRow>, sqlx::Error> {
        let start = &read_transaction();
        let statement = &locations_statement(filter);
        read_idle(&self.pool, |mut connection| async move {
            let mut transaction = start.begin_on(&mut connection).await?;
            let rows = statement.to_query_as::<LocationRow>().fetch_all(&mut *transaction).await?;
            transaction.commit().await?;
            Ok(rows)
        })
        .await
    }

    /// Run one location read of every row it covers, and decode the rows on
    /// the blocking pool.
    async fn read_locations(&self, filter: LocationFilter<'_>) -> Result<LocationRead, EntityError> {
        let rows = self.location_rows(filter).await.map_err(|error| read_failure(&error))?;
        on_blocking_pool(move || decode_rows(rows)).await
    }

    /// Run a change read bounded to `at_most` entities above `horizon` as one
    /// statement, on a connection of the read share planned as
    /// [`BOUNDED_CHANGE_PLANNING`] asks.
    async fn bounded_change_rows(&self, horizon: &BoundHorizon, at_most: NonZeroUsize) -> Result<Vec<LocationRow>, sqlx::Error> {
        let statement = bounded_changes_statement(horizon, at_most);
        let rows = self
            .reads
            .acquire_planned(PoolLane::Reads, BOUNDED_CHANGE_PLANNING)
            .await?
            .fetch(&statement)
            .await?;
        location_rows_of(&rows)
    }

    /// Read every located entity, fetching the rows as a stream and handing
    /// them to `sink` a batch at a time, and return the read's horizon.
    ///
    /// Each batch is decoded and taken in on the blocking pool before the next
    /// is fetched, so the read holds one batch at a time, and the server waits
    /// on the connection meanwhile.
    async fn stream_located(&self, sink: Arc<dyn LocationSink>) -> Result<ChangeHorizon, EntityError> {
        let mut transaction = read_transaction().begin_in(&self.pool).await.map_err(|error| read_failure(&error))?;
        let mut horizon = None;
        let mut batches = locations_statement(LocationFilter::Located)
            .to_query_as::<LocationRow>()
            .fetch(&mut *transaction)
            .try_chunks(FULL_READ_BATCH)
            .map_err(|TryChunksError(_, error)| read_failure(&error));
        while let Some(rows) = batches.try_next().await? {
            let sink = Arc::clone(&sink);
            let found = on_blocking_pool(move || {
                let DecodedRows { horizon, locations } = decode_batch(rows)?;
                sink.take(locations);
                Ok(horizon)
            })
            .await?;
            if let Some(found) = found {
                record_horizon(&mut horizon, found)?;
            }
        }
        drop(batches);
        transaction.commit().await.map_err(|error| read_failure(&error))?;
        horizon.ok_or_else(|| EntityError::from(contract_broken()))
    }
}

/// The failure of a statement that reads locations.
fn read_failure(error: &sqlx::Error) -> EntityError {
    EntityError::from(persistence_failure(error))
}

/// Run `decode` on the blocking pool, so it holds no async worker the tenant's
/// requests run on.
async fn on_blocking_pool<T: Send + 'static>(decode: impl FnOnce() -> Result<T, EntityError> + Send + 'static) -> Result<T, EntityError> {
    spawn_blocking(decode).await.unwrap_or_else(|failure| {
        error!(%failure, "decoding a spatial location read did not complete");
        Err(EntityInvariant::BlockingTaskFailed.into())
    })
}

#[async_trait]
impl EntitySpatialSnapshotSource for EntityRepository {
    async fn locations(&self, sink: Arc<dyn LocationSink>) -> Result<ChangeHorizon, EntityError> {
        self.stream_located(sink).await
    }

    async fn locations_changed_since(&self, horizon: &ChangeHorizon) -> Result<LocationRead, EntityError> {
        let horizon = BoundHorizon::try_from(horizon)?;
        self.read_locations(LocationFilter::ChangedSince(&horizon)).await
    }

    async fn locations_changed_within(&self, horizon: &ChangeHorizon, bound: NonZeroUsize) -> Result<BoundedChangeRead, EntityError> {
        let horizon = BoundHorizon::try_from(horizon)?;
        let rows = self.bounded_change_rows(&horizon, bound).await.map_err(|error| read_failure(&error))?;
        decode_bounded_rows(rows, bound)
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::repo::EntityRepository;
    use andromeda_entity::port::spatial_snapshot::EntitySpatialSnapshotSource;

    fn assert_spatial_source<T: EntitySpatialSnapshotSource>() {}

    #[test]
    fn entity_repository_directly_implements_the_spatial_snapshot_source() {
        assert_spatial_source::<EntityRepository>();
    }
}
