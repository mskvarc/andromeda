//! Caller-shaped ports consumed by entity policy.

/// One information block a context source is asked by.
pub(crate) mod asked_block;
/// The part of a split Entity one context source was asked for.
pub mod asked_part;
/// Historical dataset identifiers needed by attribute deletion.
pub mod attribute_history;
/// Runtime-neutral execution of CPU-bound policy work.
pub mod blocking_executor;
/// The reads that let a deletion skip the payload it removes.
pub mod deletion_outline;
/// Entity discovery reads.
pub mod discovery;
/// Stored states with the version token an optimistic write commits against.
pub mod entity_snapshot_reader;
/// One stored Entity state.
pub mod entity_state_reader;
/// Entity-level system times, read without their states.
pub mod entity_system_times_reader;
/// The types an entity carries, read without its payload.
pub mod entity_types;
/// Entity expiry candidates.
pub mod expiry;
/// An entity a Relationship names that a context source may hold.
pub mod linked_target;
/// The heads of a query page, and the Entities read for them one at a time.
pub mod page_heads;
/// Compiled entity queries and capability reporting.
pub mod query;
/// The Context Registry's view of possibly available types and attributes.
pub mod registry_types;
/// One entity read for a retrieval, with its clause 4.8 system times.
pub mod retrieved_entity;
/// Stored states with their system times, for a retrieval and the Linked
/// Entities a query follows.
pub mod retrieved_entity_reader;
/// The caller-owned ports entity policy is constructed over.
pub mod service_ports;
/// What an answer says of the split Entities a request named.
pub(crate) mod settled_request;
/// The wake that asks for a background spatial catch-up pass.
pub mod spatial_catch_up_signal;
/// Typed reads of the store's entity locations, for the spatial index.
pub mod spatial_snapshot;
/// What the context sources are asked of a page of split Entities, and what each
/// answer says of whom.
pub mod split_page;
/// A split Entity the context sources are asked for their parts of.
pub mod split_target;
/// One Entity of a read over many, read back or named as unreadable.
pub mod stored_entry;
/// Which targets of a Relationship a context source is registered for.
pub mod target_coverage;
/// What linked Entities are read from the context sources for.
pub mod target_reader;
