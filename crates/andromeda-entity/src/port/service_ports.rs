//! The caller-owned ports entity policy is constructed over.

use crate::port::{
    attribute_history::AttributeDatasetHistory,
    deletion_outline::DeletionOutlineReader,
    entity_snapshot_reader::EntitySnapshotReader,
    entity_state_reader::EntityStateReader,
};
use andromeda_context_commit::committer::ContextCommitter;
use andromeda_retry::retry_delay::RetryDelay;
use std::sync::Arc;

/// The ports entity policy reaches storage and the runtime through.
///
/// The composition layer builds them as one set and they never vary
/// independently: policy that can read entities but cannot commit them, or can
/// commit but cannot wait between contended attempts, is not a working service.
pub struct EntityServicePorts {
    /// One stored state, read for a merge and for the Attributes an untyped
    /// geometry check compares against.
    pub states: Arc<dyn EntityStateReader>,
    /// Stored states with the version token each optimistic write commits
    /// against.
    pub snapshots: Arc<dyn EntitySnapshotReader>,
    /// Runtime-neutral waiting between contended write attempts.
    pub retry_delay: Arc<dyn RetryDelay>,
    /// Historical dataset identifiers needed by attribute deletion.
    pub attribute_history: Arc<dyn AttributeDatasetHistory>,
    /// Durable context commits.
    pub writes: Arc<dyn ContextCommitter>,
    /// What a deletion reads in place of the payload it removes.
    pub deletion_outline: Arc<dyn DeletionOutlineReader>,
}
