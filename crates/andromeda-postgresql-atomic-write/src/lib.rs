//! PostgreSQL implementation of the atomic context-commit protocol.
//!
//! The crate owns the transaction that commits current entity state, native
//! PostgreSQL temporal history, notification events and durable asynchronous
//! side-effect jobs. All
//! of them share one transaction, so a failure in any of them rolls the entity
//! mutation back. PostgreSQL statement fusion remains a private implementation
//! detail.

mod attempt_failure;
/// Recording a live synchronous commit's history behind its Entities' queued
/// history.
mod behind_queue;
/// Whether a fenced commit stores what an exclusive or redirect registration
/// written since its write chose claims.
mod claim_standing;
mod columns;
/// What one commit attempt continues: a fresh write or a replayed job.
mod commit_continuation;
/// The lock a commit takes on the identity rows it writes, before any of its
/// entity statements run.
mod commit_lock;
mod commit_refusal;
/// Native PostgreSQL implementation of the context commit port.
pub mod committer;
mod consequences;
mod contention_retry;
mod deferred_history;
mod entity_group;
/// Which Temporal Evolutions a commit's creates and updates establish, and
/// confirming them against the history it records inline.
mod evolution_establishment;
mod history;
mod history_interpretation;
/// Whether a commit records its temporal history inline or queues it.
pub mod history_mode;
/// PostgreSQL durable temporal intent queue.
pub mod intent_store;
/// Removing the side-effect job a replayed commit settles.
mod job_settlement;
mod name_resolution;
/// Running a commit once more with absolute ordinals when the ordinal ceiling
/// refused it.
mod ordinal_rerun;
/// Holding a commit to the registrations its distributed write's forwarding
/// chose.
mod registration_fence_check;
/// The outcomes of the writes that change no current state, read from the
/// rows the commit locked before its writes.
mod untouched_writes;
mod write_isolation;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-configuration",
        "andromeda-context-commit",
        "andromeda-context-space",
        "andromeda-ngsi-ld-entity",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-model",
        "andromeda-persistence-failure",
        "andromeda-postgresql-attribute-instance",
        "andromeda-postgresql-branch",
        "andromeda-postgresql-context-store",
        "andromeda-postgresql-name-dictionary",
        "andromeda-postgresql-pool",
        "andromeda-postgresql-schema",
        "andromeda-postgresql-seaquery",
        "andromeda-postgresql-stored-values",
        "andromeda-postgresql-temporal-store",
        "andromeda-registration",
        "andromeda-retry",
        "andromeda-telemetry",
        "andromeda-temporal",
    ],
    allow_workspace_dev_dependencies: [
        "andromeda-ngsi-ld-number",
        "andromeda-postgresql-seaquery",
    ],
    // `tokio` for the backoff between runs of a commit PostgreSQL rolled back
    // as a deadlock or serialization victim (`contention_retry`).
    allow_production_dependencies: ["sea-query", "sqlx", "tokio"],
}

#[cfg(test)]
mod port_contract_tests {
    use crate::intent_store::PostgresTemporalIntentStore;
    use andromeda_temporal::port::{temporal_intent_application::TemporalIntentApplication, temporal_intent_queue::TemporalIntentQueue};

    fn assert_application<T: TemporalIntentApplication>() {}

    fn assert_intent_queue<T: TemporalIntentQueue>() {}

    #[test]
    fn postgres_anchor_implements_temporal_intent_ports_directly() {
        assert_application::<PostgresTemporalIntentStore>();
        assert_intent_queue::<PostgresTemporalIntentStore>();
    }
}
