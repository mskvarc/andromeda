//! NGSI-LD temporal lifecycle, query orchestration, mutation policy, and backend-neutral ports.

/// A Temporal Evolution the write admission let through, with its identifier.
pub mod admitted_evolution;
/// How the inputs of one aggregation group disagree in meaning.
pub mod aggregation_conflict;
/// Eligibility of attributes for aggregation methods (clause 5.7.4.4).
pub mod aggregation_eligibility;
/// The part of an entity a Context Source answered a split temporal query with.
mod answered_evolution;
/// The temporal entities a Context Source answers with, expanded, for tests.
#[cfg(test)]
mod answered_fixture;
/// The instances a Context Source answered a temporal query with, as history rows.
mod answered_history;
/// The Scope events the Context Sources answered of one Entity, placed on an axis.
pub mod answered_scope;
/// What the temporal machinery takes from its configuration.
pub mod configured_policy;

/// Typed, durable consequences for queued temporal append.
pub mod append_intent;
mod attribute_instance_mutation;
/// The `attrs` list of a query, applied to the merged Temporal Evolutions.
mod attribute_selection;
/// What a listing of the identifiers a temporal query matches holds them to.
pub mod candidate_listing;
mod compilation;
/// The `datasetId`s of a query, applied to the merged Temporal Evolutions.
pub mod dataset_narrowing;
/// Deleting the history of the Entities a query selects.
pub mod delete_by_query;
/// An Entity a concurrent deletion takes the current state of while a Temporal
/// Evolution write folds against it.
#[cfg(test)]
mod deleted_while_folding;
/// Naming the group an aggregate keys by the type of its entity.
mod entity_type_key;
/// The clause 4.8 times one instance is recorded with.
pub mod entry_times;
pub mod error;
mod evolution_write;
/// What a distributed temporal write hands to registrations and keeps locally.
pub mod forwarded_evolution;
/// The histories a read gathered, for the tests of what reduces them.
#[cfg(test)]
mod gathered_fixture;
/// Naming the groups a vocabulary term keys.
pub mod group_naming;
/// How many grouping terms nest the aggregates of a read.
mod grouping_depth;
/// This broker's part of a retrieved entity, before the other holders' parts are known.
pub mod held_part;
/// The clause 4.21 projection of the Temporal Evolutions a read gathered.
mod history_projection;
/// Narrowing the part one source holds as the source would have.
mod holder_narrowing;
/// The entities a split query's hops reach, read over its window.
mod hop_targets;
/// The Scope a split query's scope filter reads in force when its window
/// opens, merged over every part of an entity.
mod in_effect_scope;
/// The page sizes an instance-returning temporal read runs under.
pub mod instance_limits;
/// Who names an instance a write adds to a Temporal Evolution.
pub mod instance_naming;
/// When the filters of a query leave out instances of an entity held in several parts.
pub mod instance_narrowing;
/// Bounded delivery of queued temporal append intents, and the mutation
/// barrier over them.
pub mod intent_drain;
mod intent_preparation;
/// How a rejected temporal append intent is rescheduled and when it is stuck.
pub mod intent_retry_policy;
/// Where the instances that key the groups of an aggregate stand, and which of
/// them say what is in effect in a window.
pub mod key_placement;
/// The instant the Attributes of an aggregated entity end at, as the latest instance of each says.
pub mod latest_instants;
/// Clause 4.5.23 join over the temporal evolution of Linked Entities.
pub mod linked;
/// The Scope this broker holds in force for each contributed entity when a
/// split query's window opens.
pub mod local_in_effect;
/// The versions this broker holds of the instances its Context Sources answered.
pub mod local_versions;
/// Which instances an aggregate is of, where an entity has some here and some at the sources.
pub mod merged_instances;
/// The parts an entity held in more than one place is aggregated over.
pub mod merged_parts;
/// Reading one written attribute instance as the observation a history row records.
pub mod observed_instance;
pub mod outcome;
/// The names of the Attributes the pages of a `lastN` still owe instances.
pub mod owed_names;
pub mod port;
/// How the text of one temporal request is read.
pub mod query_reading;
pub mod query_warning_reason;
mod read;
/// One instance of an Attribute of a merged entity, read on its own by the leaves of a split query's filters.
mod reduced_instance;
/// The part of an entity this broker refuses to aggregate on its own.
pub mod refused_part;
/// What one reified Scope instance of a Temporal Evolution states.
mod reified_scope;
/// The reified Scopes a Temporal Evolution is written with, refused and admitted.
#[cfg(test)]
mod reified_scope_fixture;
/// The non-local half of Linked Entity resolution for the temporal API.
pub mod remote_linked;
/// Whether the identifiers a request specified narrow a listing of what it matches.
pub mod requested_identifiers;
/// The configured bounds a temporal operation is refused with `TooManyResults` over.
pub mod result_bound;
/// Whether one scope entry is an event or an assertion of the Scope in force.
pub mod scope_entry_kind;
pub mod scope_observation;
/// Whether the lists of a temporal read keep the reified Scope.
mod scope_standing;
/// The instances a source answers only for the `attrs` list to select its entity by.
mod selecting_instances;
pub mod service;
/// The bounds one temporal service applies to what a request may ask of it.
pub mod service_limits;
/// Narrowing the merged instances of every entity a source contributed to a split query.
pub mod split_narrowing;
/// Deciding a split temporal query's filters over the gathered parts of an entity.
pub mod split_settlement;
/// Settling what a capture retrieves of an Entity with what the Snapshot's branch holds of it already.
pub mod staged_part;
/// The versions of the answered instances that stand, before a split query's filters read them.
mod standing_versions;
/// The physical storage policy an operator sets for temporal history.
pub mod storage_policy;
/// A page of a temporal query answered one Entity at a time.
pub mod streamed_page;
/// A temporal service over one stubbed broker.
#[cfg(test)]
mod stub_broker;
/// The invariants temporal policy relies on.
pub mod temporal_invariant;
pub mod temporal_not_found_reason;
pub mod temporal_validation_reason;
/// The clause 5.5.4 screening of a created or updated Temporal Evolution.
pub mod temporal_write_admission;
mod unit_code_admission;
/// The aggregates of a Context Source that leave a requested attribute unjudged.
pub mod unjudged_aggregates;
/// The requested Attributes nothing gathered of an aggregated read shows to have been recorded.
pub mod unrecorded_attributes;
/// A mutation refused while its entity's queued history is held elsewhere.
pub mod unsettled_history;
/// The value keys of a grouped aggregate over the parts of an entity.
pub mod value_keys;
mod write;
/// What one temporal write is for, and what an absent evolution means for it.
pub mod write_purpose;
/// The Temporal Evolution a client writes, from its compact form to the documents its write records.
mod written_evolution;
/// What one instance a written Temporal Evolution states records: an observation or a deletion.
mod written_instance;

#[cfg(test)]
mod intent_drain_tests;
/// Answering a temporal query's page one Entity at a time.
#[cfg(test)]
mod streamed_page_tests;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-configuration",
        "andromeda-context-commit",
        "andromeda-context-space",
        "andromeda-entity",
        "andromeda-json-literal",
        "andromeda-jsonld",
        "andromeda-linked-retrieval",
        "andromeda-ngsi-ld-compaction",
        "andromeda-ngsi-ld-entity",
        "andromeda-ngsi-ld-expansion",
        "andromeda-ngsi-ld-geometry",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-model",
        "andromeda-ngsi-ld-number",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-query-evaluation",
        "andromeda-ngsi-ld-render",
        "andromeda-ngsi-ld-representation",
        "andromeda-ngsi-ld-request",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-persistence-failure",
        "andromeda-retry",
        "andromeda-telemetry",
    ],
    allow_workspace_dev_dependencies: ["andromeda-ngsi-ld-compaction"],
    allow_production_dependencies: [],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();
