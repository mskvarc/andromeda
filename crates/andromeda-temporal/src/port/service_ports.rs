//! The caller-owned ports temporal policy is constructed over.

use crate::port::{
    captured_history::CapturedHistory,
    held_version_reader::HeldVersionReader,
    history_reader::TemporalHistoryReader,
    mutation_barrier::TemporalMutationBarrier,
    mutator::TemporalMutator,
};
use andromeda_context_commit::committer::ContextCommitter;
use andromeda_entity::port::entity_snapshot_reader::EntitySnapshotReader;
use andromeda_retry::retry_delay::RetryDelay;
use std::sync::Arc;

/// The storage capabilities a temporal service answers requests through.
///
/// They are built as one set by the composition layer: reading history without
/// being able to append it, or appending without the barrier that orders an
/// immediate mutation against deferred work, is not a working service.
pub struct TemporalServicePorts {
    /// The current state of the Entity a Temporal Evolution write folds into.
    pub entity_snapshots: Arc<dyn EntitySnapshotReader>,
    /// Temporal history reads.
    pub reader: Arc<dyn TemporalHistoryReader>,
    /// The versions held of the instances other holders answered.
    pub version_reader: Arc<dyn HeldVersionReader>,
    /// Ordering of an immediate mutation against deferred temporal work.
    pub mutation_barrier: Arc<dyn TemporalMutationBarrier>,
    /// Temporal history mutations.
    pub mutator: Arc<dyn TemporalMutator>,
    /// What a Snapshot's branch holds while its capture goes on.
    pub captured_history: Arc<dyn CapturedHistory>,
    /// Durable context commits carrying atomic append composition.
    pub writes: Arc<dyn ContextCommitter>,
    /// The wait between two attempts of a write a concurrent writer superseded.
    pub retry_delay: Arc<dyn RetryDelay>,
}
