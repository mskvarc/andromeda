//! Selection of one tenant's temporal history commit mode and read path.

use crate::tenant_factory::{
    background_pacer::BackgroundPacer,
    error::TenantAssemblyError,
    storage::TenantStorage,
    temporal_intent_task::{TemporalIntentRegistration, register_temporal_intent_drain},
};
use andromeda_configuration::schema::temporal::history::TemporalHistoryConfig;
use andromeda_postgresql_atomic_write::{history_mode::TemporalHistoryCommitMode, intent_store::PostgresTemporalIntentStore};
use andromeda_postgresql_temporal_store::recorder::TemporalRecorder;
use andromeda_task_runtime::supervisor::TaskSupervisor;
use andromeda_temporal::port::{
    history_reader::TemporalHistoryReader,
    mutation_barrier::TemporalMutationBarrier,
    temporal_intent_application::TemporalIntentApplication,
    temporal_intent_queue::TemporalIntentQueue,
};
use std::{sync::Arc, time::Duration};

/// The temporal history capabilities one tenant's commits and reads share.
pub(super) struct TemporalComposition {
    /// How an entity commit on the serving pool records attribute history
    /// for this tenant.
    pub(super) serving_history: TemporalHistoryCommitMode,
    /// How an entity commit on the background pool records attribute history
    /// for this tenant, as a serving commit does.
    pub(super) background_history: TemporalHistoryCommitMode,
    /// The ports the request-facing temporal path is answered through.
    pub(super) ports: TemporalPorts,
}

/// The ports the request-facing temporal path reads history through and gates
/// its mutations on.
///
/// The two belong together because queued history couples them: the barrier
/// is what an immediate mutation waits on until the intents a respond-async
/// commit queued have been applied to the history the reader reads.
pub(super) struct TemporalPorts {
    /// The reader temporal reads go through.
    pub(super) reader: Arc<dyn TemporalHistoryReader>,
    /// The barrier an immediate temporal mutation waits on.
    pub(super) mutation_barrier: Arc<dyn TemporalMutationBarrier>,
}

/// Register the intent drain, its mutation barrier bounded by the HTTP
/// `request_timeout`, and select the tenant's history mode for the commits of
/// either pool of `storage`.
///
/// The drain always runs, because every respond-async commit queues its
/// live-branch history as intents for it to apply. One drain serves its own
/// background pass and the barrier an immediate temporal mutation waits on,
/// never both at once, so its queue is read through the serving stores the
/// barrier's request is served by.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when the configured intent batch size,
/// stuck-attempt threshold, retry policy or fallback cadence is out of range,
/// or when the supervisor refuses the drain registration.
pub(super) fn compose_temporal_history(
    storage: &TenantStorage,
    config: &TemporalHistoryConfig,
    request_timeout: Duration,
    supervisor: &TaskSupervisor,
    pacer: &Arc<BackgroundPacer>,
) -> Result<TemporalComposition, TenantAssemblyError> {
    let intent_store = Arc::new(PostgresTemporalIntentStore::new(&storage.serving.pool));
    let TemporalIntentRegistration { publisher, mutation_barrier } = register_temporal_intent_drain(
        config,
        request_timeout,
        supervisor,
        Arc::clone(&intent_store) as Arc<dyn TemporalIntentQueue>,
        intent_store as Arc<dyn TemporalIntentApplication>,
        Arc::clone(pacer),
    )?;
    // The recorder writes on the commit's own transaction and resolves names
    // there, so one recorder serves the commits of both pools.
    let recorder = Arc::new(TemporalRecorder::new(Arc::clone(&storage.serving.temporal_repo)));
    Ok(TemporalComposition {
        serving_history: TemporalHistoryCommitMode::new(Arc::clone(&recorder), Arc::clone(&publisher)),
        background_history: TemporalHistoryCommitMode::new(recorder, publisher),
        ports: TemporalPorts {
            reader: Arc::clone(&storage.serving.temporal_repo) as Arc<dyn TemporalHistoryReader>,
            mutation_barrier,
        },
    })
}
