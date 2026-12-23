//! What a Snapshot's branch holds of the evolutions its capture stored.

use crate::{error::TemporalError, merged_instances::SoughtInstances, staged_part::StagedInstance};
use andromeda_context_space::snapshot_target::SnapshotTarget;
use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, instance_identity::InstanceIdentity};
use async_trait::async_trait;

/// The history a capture stored so far, read back while it goes on (clause
/// 5.16.1.4).
#[async_trait]
pub trait CapturedHistory: Send + Sync {
    /// The instances `branch` holds of the Entity `entity_id` that are among
    /// `sought`: whole where an instant is looked for, and with what orders their
    /// versions where an identity is. None is handed over twice.
    #[must_use = "captured instances must be awaited"]
    async fn staged_instances(&self, branch: &SnapshotTarget, entity_id: &Identifier, sought: SoughtInstances) -> Result<Vec<StagedInstance>, TemporalError>;

    /// Every Scope event `branch` holds of the Entity `entity_id`, those of one
    /// instant in one (clause 4.18).
    #[must_use = "captured Scope events must be awaited"]
    async fn staged_scope_events(&self, branch: &SnapshotTarget, entity_id: &Identifier) -> Result<Vec<InstanceDocument>, TemporalError>;

    /// Take the instances `instances` of the Entity `entity_id` out of `branch`.
    #[must_use = "the removal of captured instances must be awaited"]
    async fn remove_staged_instances(&self, branch: &SnapshotTarget, entity_id: &Identifier, instances: &[InstanceIdentity]) -> Result<(), TemporalError>;
}
