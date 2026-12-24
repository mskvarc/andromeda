//! Subscription policy for ETSI GS CIM 009 clauses 5.8 and 5.11.

/// The terms the tests of this crate admit a subscription's filters under.
#[cfg(test)]
mod admission_fixture;
/// A subscription lookup answering as a test configures it, for tests.
#[cfg(any(test, feature = "test-support"))]
pub mod answering_store;
/// The subscriptions whose `q` orders one attribute against a number, routed by
/// that number.
mod bound_routing;
/// Shared compiled subscription cache.
pub mod cache;
/// The outcome of one matching pass.
pub mod candidate_funnel;
/// The routing index over active subscriptions.
pub mod candidate_index;
#[cfg(test)]
mod candidate_index_property;
/// Subscription lifecycle change values.
pub mod change;
pub mod change_filters;
/// The states one entity change is filtered against, and their projections.
pub mod change_readings;
/// Subscription compilation policy.
pub mod compilation;
/// Compiled subscription state used by matching paths.
pub mod compiled;
/// Cooldown-window arithmetic.
pub mod cooldown;
/// What a subscription is created for.
pub mod creation_origin;
/// Context-source subscription lifecycle policy.
pub mod csource;
/// Compiled context-source-subscription cache.
pub mod csource_cache;
/// Matching context source registration subscriptions against registrations.
pub mod csource_matching;
/// When a context source registration subscription is owed a notification.
pub mod csource_notification_cadence;
/// Admitting a subscription's notification endpoint.
pub mod endpoint_admission;
/// Why the delivery bindings refused a notification endpoint.
pub mod endpoint_refusal;
/// Entity subscription lifecycle policy.
pub mod entity;
/// The filters an entity is judged by, or that none can be evaluated.
pub mod entity_filter_set;
/// Subscription policy failures.
pub mod error;
/// The `q` and `csf` of a subscription request once their terms are expanded.
pub mod expanded_terms;
pub mod expiry;
mod fields;
/// What the filters a subscription request writes are admitted under.
pub mod filter_admission;
/// The opt-in lists a subscription's `q` filter reads.
mod filter_opt_ins;
/// The distributed side of the subscription lifecycle, as a port.
pub mod forwarding_hook;
/// A subscription's `geoQ`, read once for admission and matching.
pub mod geo_filter;
/// Subscriptions, Entities and changes placed around Berlin, for tests.
#[cfg(test)]
mod geo_fixture;
/// The routing of subscriptions by the place their `geoQ` names.
pub mod geo_routing;
#[cfg(test)]
mod geo_routing_property;
/// A compiled subscription with its `geoQ` placed.
pub mod indexed_subscription;

/// The grid a periodic (`timeInterval`) subscription notifies on.
pub mod interval_schedule;

/// Subscription lifecycle orchestration shared by both subscription kinds.
pub mod lifecycle;
/// In-memory subscription matching policy.
pub mod matching;
/// The reverse map from a subscription to its index buckets.
pub mod membership;
/// The clause 5.2.12 rules a merged update is checked against.
mod merged_validation;
/// Initialising a subscription's notification `@context` from its creation context.
mod notification_context;
/// What a subscription's stored delivery instants must satisfy to notify again.
pub mod notification_slot;
/// The rules a subscription request's notification is checked against.
mod notification_validation;
/// Whether the entity a notification is about keeps a member.
pub mod notified_members;
/// Since when a Subscription may be notified of a change, and which committed
/// changes that leaves owed to it.
pub mod notifying_since;
/// The outcomes of one or more notifications that one delivery-state write
/// records.
pub mod outcome_tally;
/// Expansion of the projection lists of a subscription's notification.
mod projection_expansion;
/// Compiled subscriptions filtering on a `q`, for the tests of the matching passes.
#[cfg(test)]
mod q_fixture;
/// The order in which the reads of one cached subscription take effect.
mod refresh_order;
/// Subscription request validation.
mod request_validation;
/// Spelling a stored subscription in the terms of the reader's `@context`.
mod response_compaction;
/// What a subscription has its notifications carry of an entity.
pub mod selection_rule;
/// How selectors are placed into the candidate index.
pub mod selector_routing;
/// Subscription lifecycle status transitions.
pub mod status;
/// Subscription persistence ports and write values.
pub mod store;
/// A stored Subscription paired with its surrogate key.
pub mod stored_subscription;
/// The validation a subscription create runs before it reads or writes anything.
pub mod subscription_admission;
/// The `@context` a subscription is created or updated under.
pub mod subscription_context;
/// The invariants subscription policy relies on.
pub mod subscription_invariant;
/// One page of a subscription collection, ready for a response.
pub mod subscription_listing;
/// A Subscription's `q`, compiled and prepared.
pub mod subscription_query;
/// The typed reasons a subscription request is rejected as `BadRequestData`.
pub mod subscription_validation_reason;
/// The selections Subscriptions held before an update replaced them.
mod superseded_selection;
/// Counting a suppression window back from an instant.
mod suppression_window;
/// Expansion of a subscription request against the request `@context`.
mod term_expansion;
/// Throttling-window arithmetic.
pub mod throttle;
/// The subscriptions listening to each notification trigger.
mod trigger_buckets;
/// Whether an update fragment replaces the stored members the broker cannot read.
mod unreadable_replacement;
/// What one kind of subscription does differently from the other.
pub mod variant;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-context-commit",
        "andromeda-context-space",
        "andromeda-http-headers",
        "andromeda-json-literal",
        "andromeda-jsonld",
        "andromeda-linked-retrieval",
        "andromeda-ngsi-ld-compaction",
        "andromeda-ngsi-ld-entity",
        "andromeda-ngsi-ld-geometry",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-model",
        "andromeda-ngsi-ld-number",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-query-evaluation",
        "andromeda-ngsi-ld-representation",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-persistence-failure",
        "andromeda-retry",
        "andromeda-spatial-index",
        "andromeda-telemetry",
        "andromeda-tenancy",
    ],
    allow_workspace_dev_dependencies: [
        "andromeda-jsonld",
        "andromeda-ngsi-ld-query",
        "andromeda-retry",
    ],
    allow_production_dependencies: [],
}
