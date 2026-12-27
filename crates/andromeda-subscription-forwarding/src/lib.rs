//! The distributed side of subscriptions (ETSI GS CIM 009 clauses 5.8.1.4,
//! 5.8.2.4, 5.8.5.4 and 5.8.6).
//!
//! A local subscription is mirrored by a companion context source registration
//! subscription, whose notifications tell this broker which registered sources
//! match; a reduced copy of the subscription is then placed at each such
//! source, notifying back to this broker, and every notification that arrives
//! under a forwarded copy's identifier is re-assembled and delivered to the
//! local subscriber under the local subscription's identifier.

/// What becomes of a copy its source assigned an identifier of its own.
#[cfg(test)]
mod assigned_identifier_tests;
/// The filters a copy carries to its source, and which broker decides them.
pub mod carried_filters;
/// The companion context source registration subscription of a local subscription.
pub mod companion;
/// The comparison of the companions with the registrations that may have started to match them.
pub mod companion_comparison;
/// What placing one reduced copy records, routes and keeps.
#[cfg(test)]
mod companion_comparison_tests;
/// The members of a subscription a source may hold in its copy.
pub mod copy_members;
/// Placing one reduced copy, claimed before it is sent and settled by the answer.
mod copy_placement;
#[cfg(test)]
mod copy_placement_tests;
/// Which registrations are given a copy of a subscription.
mod copy_rule;
/// Who sends a context source what a copy owes it.
mod copy_sender;
/// What one step does about the copy at one registration.
mod copy_step;
/// Updating the reduced copy a context source holds, or replacing it.
mod copy_update;
/// What a copy whose source did not take an update is sent next.
#[cfg(test)]
mod copy_update_tests;
/// Withdrawing copies from their context sources.
mod copy_withdrawal;
/// One step of a subscription across every source that is to hold a copy.
mod distribution_step;
/// Completing the part a source notified of an entity that may be split.
mod entity_completion;
/// Failures of the distributed subscription side.
pub mod error;
/// What an expired subscription leaves at the context sources.
#[cfg(test)]
mod expiry_withdrawal_tests;
/// The placement of a copy, claimed before it is sent and settled by the answer.
pub mod forwarded_claim;
/// What every copy is written with, and the companion's notifications.
pub mod forwarder;
/// The invariants the distributed subscription side relies on.
pub mod forwarding_invariant;
/// The notifications received under identifiers this broker minted.
pub mod inbound;
/// What a source whose registration starts to match is given.
#[cfg(test)]
mod late_placement_tests;
/// The copies a source is still asked to delete that its registration names no
/// more.
mod left_copies;
/// The lifecycle of a local subscription as the distributed side follows it.
mod lifecycle_hook;
/// The lifecycle steps of one local subscription, run one after the other.
#[cfg(test)]
mod lifecycle_step_tests;
/// What a source registered with `localOnly` is sent of a subscription.
#[cfg(test)]
mod local_only_source_tests;
/// The identifier mappings the distributed side keeps.
pub mod mapping;
/// The identifier this broker mints for a subscription it hands to a peer.
mod minted_subscription_id;
/// Deleting the copies held at a context source its registration names no more.
mod moved_registration;
/// What a step does when a change overtakes it or the one before it ended early.
#[cfg(test)]
mod moved_registration_tests;
/// Narrowing a re-assembled entity to what the local subscription delivers.
mod notification_narrowing;
/// The background pass over what subscriptions owe their context sources.
mod overdue_updates;
#[cfg(test)]
mod overtaken_step_tests;
/// Whether a local subscription holds a companion and forwarded copies.
mod participation;
/// What placing a copy again after its claim was abandoned sends and settles.
#[cfg(test)]
mod placement_resumption_tests;
/// The deployment settings every companion and copy is placed under.
pub mod placement_terms;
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
/// What the background pass sends the companions and copies placed under other
/// settings.
#[cfg(test)]
mod receiver_redirect_tests;
/// Which companions and copies are owed an update.
pub mod redirect_ledger;
/// Reducing a subscription to what one registration matches.
pub mod reduced_copy;
/// Which updates of a registration the copies at its source follow.
pub mod registration_change;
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
/// What becomes of a subscription that came back to a tenant it had passed
/// through.
#[cfg(test)]
mod returning_subscription_tests;
/// What this broker takes of an entity a source notifies: the Attributes the
/// source's registration covers.
mod sender_coverage;
/// The service tying the parts together.
pub mod service;
/// Which sources a subscription's context source filter places its copies at.
#[cfg(test)]
mod source_filter_tests;
/// Going from one source with work due to the next, each for a bounded time.
mod source_round;
/// Whether a source ruled on what a step sent it.
mod source_verdict;
/// The work due at the context sources, found source by source.
pub mod source_worklist;
/// Running a step apart from the request or notification that called for it.
pub mod step_runner;
/// What becomes of a copy at a source that cannot be reached or changed.
#[cfg(test)]
mod unreached_source_tests;
/// What becomes of a copy a step sent and nothing records any more.
mod unrecorded_copy;
/// What becomes of a copy whose registration is changed while it is sent.
#[cfg(test)]
mod unrecorded_copy_tests;
/// When what failed is tried again.
pub mod update_retry;
/// The copies owed their deletion at a source.
pub mod withdrawal_ledger;
/// What becomes of a withdrawn copy by the answer of its source.
#[cfg(test)]
mod withdrawal_tests;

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
        "andromeda-retry",
        "andromeda-subscription",
        "andromeda-tenancy",
    ],
    allow_workspace_dev_dependencies: ["andromeda-configuration", "andromeda-context-commit", "andromeda-entity"],
    allow_production_dependencies: [],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();
