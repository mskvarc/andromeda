//! An entity service reading the in-memory store, for tests that drive an
//! operation against stored state rather than a recorded one.

use crate::{
    EntityService,
    batch::execution::BatchExecutionConfig,
    change_notifier::ChangeNotifier,
    configured_policy::payload_budget,
    in_memory_store::InMemoryStore,
    port::{
        attribute_history::AttributeDatasetHistory,
        blocking_executor::BlockingExecutor,
        deletion_outline::DeletionOutlineReader,
        entity_snapshot_reader::EntitySnapshotReader,
        entity_state_reader::EntityStateReader,
        service_ports::EntityServicePorts,
    },
    recording_ports::{UnusedAttributeHistory, UnusedBlockingExecutor},
    write_admission::EntityWriteAdmission,
};
use andromeda_configuration::schema::request_limits::RequestLimitsConfig;
use andromeda_context_commit::committer::ContextCommitter;
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_retry::{immediate_retry_delay::ImmediateRetryDelay, retry_delay::RetryDelay};
use std::sync::Arc;

/// An entity service reading and outlining `store`, committing through
/// `writes` and notifying through `notifier`.
///
/// A batch of the size these tests submit is one chunk, and a lost attempt is
/// retried without waiting.
pub(crate) fn in_memory_service(store: &Arc<InMemoryStore>, writes: Arc<dyn ContextCommitter>, notifier: ChangeNotifier) -> EntityService {
    let batch = BatchExecutionConfig {
        chunk_concurrency: 1,
        chunk_write_concurrency: 1,
        chunk_size: 64,
        large_threshold: 1024,
        prepare_blocking_threshold: 1024,
        async_side_effect_threshold: 1,
    };
    EntityService::new(
        EntityServicePorts {
            states: Arc::clone(store) as Arc<dyn EntityStateReader>,
            snapshots: Arc::clone(store) as Arc<dyn EntitySnapshotReader>,
            deletion_outline: Arc::clone(store) as Arc<dyn DeletionOutlineReader>,
            retry_delay: Arc::new(ImmediateRetryDelay) as Arc<dyn RetryDelay>,
            attribute_history: Arc::new(UnusedAttributeHistory) as Arc<dyn AttributeDatasetHistory>,
            writes,
        },
        EntityWriteAdmission::new(
            JsonLdEngine::builder().allow_remote(false).build().expect("the offline JSON-LD engine builds"),
            payload_budget(&RequestLimitsConfig::default()),
            Arc::new(UnusedBlockingExecutor) as Arc<dyn BlockingExecutor>,
            batch,
        ),
        Arc::new(notifier),
        batch,
    )
}
