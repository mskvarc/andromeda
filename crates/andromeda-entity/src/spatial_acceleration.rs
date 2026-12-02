//! Which spatial index, if any, a geo query may be narrowed through.

use crate::{port::spatial_snapshot::EntitySpatialSnapshotSource, spatial_watermark::SpatialWatermark};
use andromeda_spatial_index::entity::index::SpatialEntityIndex;
use std::sync::Arc;
use tracing::warn;

/// How the query path consults the resident spatial index, one variant per
/// [`SpatialConsistency`](andromeda_configuration::schema::entity::spatial_index::SpatialConsistency) mode.
///
/// Cloning shares the index. Every query service of a tenant narrows through
/// the one index the tenant's commits, catch-ups and rebuilds maintain.
#[derive(Clone)]
pub enum SpatialAcceleration {
    /// No index. The store evaluates every geo query.
    StoreVerified,
    /// An index every live commit updates before it returns.
    CommitSynchronous(Arc<SpatialEntityIndex>),
    /// An index caught up from the store before it narrows a query.
    Watermark(Arc<SpatialWatermark>),
}

impl SpatialAcceleration {
    /// This acceleration, a geo query's bounded catch-up step reading the
    /// store through `queries`.
    ///
    /// The index is the same one; only that step of a `watermark` index reads
    /// through `queries`, so a query service over another pool steps over its
    /// own connections.
    #[must_use]
    pub fn through(&self, queries: Arc<dyn EntitySpatialSnapshotSource>) -> SpatialAcceleration {
        match self {
            SpatialAcceleration::StoreVerified => SpatialAcceleration::StoreVerified,
            SpatialAcceleration::CommitSynchronous(index) => SpatialAcceleration::CommitSynchronous(Arc::clone(index)),
            SpatialAcceleration::Watermark(watermark) => SpatialAcceleration::Watermark(Arc::new(watermark.through(queries))),
        }
    }

    /// Run `read` over the index a geo query arriving now may be narrowed
    /// through, or return `None` when the store must evaluate it in full.
    ///
    /// Under [`SpatialAcceleration::Watermark`] the index first takes in every
    /// change the store committed before the call, when they are few enough.
    /// An index behind the store, or one that cannot read it, hands the query
    /// to the store unnarrowed rather than narrowing it by stale entries.
    pub async fn narrow<R>(&self, read: impl FnOnce(&SpatialEntityIndex) -> R) -> Option<R> {
        match self {
            SpatialAcceleration::StoreVerified => None,
            SpatialAcceleration::CommitSynchronous(index) => Some(read(index)),
            SpatialAcceleration::Watermark(watermark) => watermark.narrow(read).await.unwrap_or_else(|error| {
                warn!(%error, "spatial index catch-up failed; the store evaluates the geo query unnarrowed");
                None
            }),
        }
    }

    /// Run `read` over the index a geo query already narrowed through, to
    /// continue its page past the candidates that narrowing named, or return
    /// `None` when there is no index.
    ///
    /// No catch-up is taken. The first narrowing found the index holding
    /// every change the store committed before the query arrived, the index
    /// only moves forward from there, and a seeded scope never unseeds, so the
    /// index still answers for the query; a scope it declines is declined
    /// again by the read.
    pub fn continue_narrowing<R>(&self, read: impl FnOnce(&SpatialEntityIndex) -> R) -> Option<R> {
        match self {
            SpatialAcceleration::StoreVerified => None,
            SpatialAcceleration::CommitSynchronous(index) => Some(read(index)),
            SpatialAcceleration::Watermark(watermark) => Some(watermark.continue_narrowing(read)),
        }
    }
}
