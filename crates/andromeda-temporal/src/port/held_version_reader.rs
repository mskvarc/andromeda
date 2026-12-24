//! Looking up the versions held of the instances other holders answered.

use crate::{
    error::TemporalError,
    local_versions::{HeldVersion, SoughtVersions},
    port::read_scope::TemporalReadScope,
};
use andromeda_ngsi_ld_query::temporal::{compiled::CompiledTemporalQuery, window::TemporalWindow};
use async_trait::async_trait;

/// Which of the instances held here another holder's version is settled by.
#[derive(Debug, Clone, Copy)]
pub enum SettlingVersions<'q> {
    /// Every one placed in the window: the query has no filter, and the entities
    /// looked for are ones it selected a part of here.
    InWindow(TemporalWindow),
    /// Every one placed in the window of the query, of the entities whose part here
    /// a selector of it admits. The filters are read over the merged entity.
    OfSelectedParts(&'q CompiledTemporalQuery),
    /// Of those placed in the window of the query, the ones its filters keep and the
    /// ones of a dataset it does not name. Each holder reads the filters over its own
    /// part, and a version they leave out here displaces none of another holder's.
    KeptHere(&'q CompiledTemporalQuery),
}

/// The versions a branch holds of the instances an `instanceId` names.
#[async_trait]
pub trait HeldVersionReader: Send + Sync {
    /// The instances held that `sought` names and `settling` admits, whatever their
    /// `datasetId`, in one read whatever the number of entities. No more of the
    /// history is read than the instances looked for, whatever its length.
    #[must_use = "held version reads must be awaited"]
    async fn held_versions(
        &self,
        scope: &TemporalReadScope<'_>,
        settling: SettlingVersions<'_>,
        sought: Vec<SoughtVersions>,
    ) -> Result<Vec<HeldVersion>, TemporalError>;
}
