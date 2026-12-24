//! Storage capabilities consumed by temporal policy.

/// What a Snapshot's branch holds of the evolutions its capture stored.
pub mod captured_history;
/// Looking up the versions held of the instances other holders answered.
pub mod held_version_reader;
pub mod history_reader;
pub mod mutation_barrier;
pub mod mutator;
/// The read of a page whose streams a common cut may end, over one snapshot.
pub mod paged_history;
/// What one temporal read knows of its branch before its first statement.
pub mod read_scope;
/// The caller-owned ports temporal policy is constructed over.
pub mod service_ports;
/// Applying claimed intents to history and removing them from the queue.
pub mod temporal_intent_application;
/// Notification that a commit made deferred temporal work available.
pub mod temporal_intent_publisher;
/// Durable claim and retry state for intent delivery.
pub mod temporal_intent_queue;
