//! The distributed side of subscriptions (ETSI GS CIM 009 clauses 5.8.1.4,
//! 5.8.2.4, 5.8.5.4 and 5.8.6).
//!
//! A local subscription is mirrored by a companion context source registration
//! subscription, whose notifications tell this broker which registered sources
//! match; a reduced copy of the subscription is then placed at each such
//! source, notifying back to this broker, and every notification that arrives
//! under a forwarded copy's identifier is re-assembled and delivered to the
//! local subscriber under the local subscription's identifier.

/// The companion context source registration subscription of a local subscription.
pub mod companion;
/// Placing one reduced copy, claimed before it is sent and settled by the answer.
mod copy_placement;
/// What placing one reduced copy records, routes and keeps.
#[cfg(test)]
mod copy_placement_tests;
/// Updating the reduced copy a context source holds.
mod copy_update;
/// What a copy whose source did not take an update is sent next.
#[cfg(test)]
mod copy_update_tests;
/// Failures of the distributed subscription side.
pub mod error;
/// What an expired subscription leaves at the context sources.
#[cfg(test)]
mod expiry_withdrawal_tests;
/// Whether a copy is claimed at a registration before it is sent there.
pub mod forwarded_claim;
/// Placing, updating and removing reduced copies at context sources.
pub mod forwarder;
/// The invariants the distributed subscription side relies on.
pub mod forwarding_invariant;
/// The notifications received under identifiers this broker minted.
pub mod inbound;
/// What a source whose registration starts to match is given.
#[cfg(test)]
mod late_placement_tests;
/// The lifecycle steps of one local subscription, run one after the other.
#[cfg(test)]
mod lifecycle_step_tests;
/// The identifier mappings the distributed side keeps.
pub mod mapping;
/// The identifier this broker mints for a subscription it hands to a peer.
mod minted_subscription_id;
/// Narrowing a re-assembled entity to what the local subscription delivers.
mod notification_narrowing;
/// Whether a local subscription holds a companion and forwarded copies.
mod participation;
/// Placing again the copies whose claim was abandoned before the source answered.
mod placement_resumption;
/// What placing a copy again after its claim was abandoned sends and settles.
#[cfg(test)]
mod placement_resumption_tests;
/// Re-assembling an inbound notification for the local subscriber.
pub mod reassembly;
/// The distributed subscription side wired to in-memory doubles.
#[cfg(test)]
mod reassembly_harness;
/// What the distributed subscription side does with an inbound notification.
#[cfg(test)]
mod reassembly_tests;
/// One entity of an inbound notification in the typed model.
mod received_entity;
/// The notification endpoint this broker advertises to context sources.
pub mod receiver;
/// Bringing the companions and copies that name an earlier receiver to the
/// receiver this broker serves.
mod receiver_redirect;
/// What the redirect pass sends the companions and copies owed the current
/// receiver.
#[cfg(test)]
mod receiver_redirect_tests;
/// Which companions and copies still name a receiver this broker no longer serves.
pub mod redirect_ledger;
/// Reducing a subscription to what one registration matches.
pub mod reduced_copy;
/// Tearing down the copies held at a removed registration's context source.
mod registration_removal;
/// Which entities of an inbound notification its copy keeps, and which broker
/// decides it.
mod relay_admission;
/// Relaying one notified entity as the inbound side does, for the tests.
#[cfg(test)]
mod relay_fixture;
/// What a relayed notification makes of the deletions its source reports.
#[cfg(test)]
mod relayed_deletion_tests;
/// The entities of a relayed copy beside what their source reported of the
/// change.
mod relayed_entities;
/// The Linked Entities the local subscription's `join` reaches from a relayed
/// notification.
mod relayed_join;
/// What a relayed notification carries of its Linked Entities.
#[cfg(test)]
mod relayed_join_tests;
/// What this broker takes of an entity a source notifies: the Attributes the
/// source's registration covers.
mod sender_coverage;
/// The service tying the parts together.
pub mod service;
/// Which sources a subscription's context source filter places its copies at.
#[cfg(test)]
mod source_filter_tests;
/// Tearing down what a local subscription left at the context sources.
mod teardown;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-context-space",
        "andromeda-delivery",
        "andromeda-entity",
        "andromeda-federation",
        "andromeda-http-headers",
        "andromeda-json-literal",
        "andromeda-jsonld",
        "andromeda-linked-retrieval",
        "andromeda-ngsi-ld-compaction",
        "andromeda-ngsi-ld-entity",
        "andromeda-ngsi-ld-expansion",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-model",
        "andromeda-ngsi-ld-number",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-render",
        "andromeda-ngsi-ld-representation",
        "andromeda-ngsi-ld-request",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-persistence-failure",
        "andromeda-registration",
        "andromeda-subscription",
        "andromeda-tenancy",
    ],
    allow_workspace_dev_dependencies: ["andromeda-configuration", "andromeda-context-commit"],
    allow_production_dependencies: [],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();
