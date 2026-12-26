//! Context-source federation policy, forwarding, and response combination.

/// The error answer a forwarded operation acts on as a step of its own.
mod acted_on_answer;
/// How a distributed aggregated temporal query gathers the instances of entities held in more than one part.
pub mod aggregation_gathering;
/// The reads of one fan-out that a context source can't tell apart.
mod alike_reads;
/// The body a context source answered a forwarded write with.
pub mod answer_body;
/// Whether what a context source answered a read with is all it holds of it.
mod answer_extent;
/// What the pages of a context source's answer are of.
mod answer_pages;
/// How far a walk has read into a source's paged answer (clauses 5.5.9.1 and 6.3.10).
mod answer_position;
/// Reading a context source's answer of entities into the model.
mod answer_reading;
/// How a context source stands after a forwarded read.
mod answer_standing;
/// Whether a context source's error answer is its verdict on the request as sent.
pub mod answer_verdict;
/// Reading every source's answer of Temporal Evolutions into the model.
mod answered_temporal;
/// What the sources asked about an Attribute make of aggregating it.
pub mod asked_source;
/// Which attributes of an entity a registration covers, for a forwarded write and for a relayed notification.
pub mod attribute_coverage;
/// An answer to a forwarded query says which information blocks it is for.
#[cfg(test)]
mod block_answer_forwarding_tests;
/// Cached forwarded GET responses (clause 6.3.17).
pub mod cache;
/// Several purges at one source that delete what the client's filters read.
#[cfg(test)]
mod contended_purge_forwarding_tests;
/// Cooldown windows after failed forwarded requests, by endpoint and by registration (Table 5.2.34-1).
pub mod cooldown;
/// A failed read's cooldown, seen by the write that follows it.
#[cfg(test)]
mod cooldown_forwarding_tests;
/// The broker's own cooldown after a failed forwarded request (Table 5.2.34-1, clause 6.3.17).
pub mod cooldown_policy;
/// What a source names in an answer that stops short of the window.
#[cfg(test)]
mod cut_answer_forwarding_tests;
/// Who keeps the instances of the datasets a temporal query names.
pub mod dataset_keeping;
/// Context-source discovery request execution.
pub mod discovery;
/// The warnings of a discovery answer that is not merged in full.
mod discovery_answer_failure;
/// Discovery response merging.
pub mod discovery_result;
/// The entities of one source's answer that are left out, reported once for the source.
mod dropped_entities;
/// The path of an endpoint, which resource paths are appended to.
pub mod endpoint_path;
/// EntityMap creation forwarding (clauses 5.14.4 and 5.14.5).
pub mod entity_map;
/// A forwarded EntityMap creation names only what each registration covers.
#[cfg(test)]
mod entity_map_forwarding_tests;
/// Current-entity query and retrieve execution.
pub mod entity_read;
/// Why one entity a source answered is not read into the model.
mod entity_reading;
/// Current-entity response merging.
pub mod entity_result;
/// Federation policy failures.
pub mod error;
/// A query's entity selectors with their type selections expanded.
mod expanded_constraints;
/// The filters a query places on registrations, expanded under its context.
pub mod expanded_registration_filters;
/// One explicit page of a source's answer to a temporal query.
mod explicit_page;
/// The invariants federation relies on.
pub mod federation_invariant;
/// The concrete reasons a single registered source cannot serve an operation.
pub mod federation_operation_unsupported;
/// A fixed in-memory registration store for the forwarding tests.
#[cfg(test)]
mod fixed_registration_store;
/// How long a forward waits for the answer of a context source.
pub mod forward_deadline;
/// The query a forwarded batch entity query sends (clause 6.23).
mod forwarded_batch_query;
/// What a forwarded write carries: the admitted content.
pub mod forwarded_content;
/// Spelling the names a forwarded request carries in its forwarding context.
mod forwarded_names;
/// The parameter vocabulary of a forwarded read request.
pub mod forwarded_parameter;
/// The representation a forwarded request carries.
pub mod forwarded_payload;
/// Per-registration narrowing of a client's query parameters.
pub mod forwarded_query;
/// Spelling the name-bearing parameters of a forwarded query string.
mod forwarded_query_string;
/// Spelling a reduced subscription in a forwarding context.
mod forwarded_subscription;
/// Sending forwarded writes and classifying their answers.
mod forwarded_write;
/// The query string a write is forwarded with.
pub mod forwarded_write_query;
/// The HTTP client forwarded requests are sent with.
mod forwarding_client;
/// The one context a forwarded request is expressed against.
mod forwarding_context;
/// Forwarded URL construction.
pub mod forwarding_url;
/// How many instances of a page a walk has not gathered yet.
mod fresh_instances;
/// Why a single forwarded request failed as a bad gateway.
pub mod gateway_failure;
/// Sending a built request through the pre-send guard.
mod guarded_send;
/// Asking a source for the Scope a split temporal query's scope filter reads
/// in force when its window opens.
pub mod in_effect_probe;
/// The warning of a paged answer the walk could not read to its end.
pub mod incomplete_answer;
/// The most attribute instances one forwarded temporal query may gather.
pub mod instance_budget;
/// How a read's `q` target languages are matched across the sources it reaches.
pub mod language_negotiation;
/// An identifier list over the URL budget is forwarded as several requests.
#[cfg(test)]
mod large_id_list_forwarding_tests;
/// The whole Scope of the entities a source first answers over the rest of a window.
pub mod late_scopes;
/// Which context sources a Linked Entity a join shows is read from, and how.
pub mod linked_entity_read;
/// A forwarded query links a source's map only for a registration read once.
#[cfg(test)]
mod linked_map_forwarding_tests;
/// The next pages the sources of a read of one explicit page named.
pub mod linked_pages;
/// Resolving a locally-held entity's type for federated-write coverage.
pub mod local_entity_type;
/// This broker as a Context Source, seen from the tenant a service serves.
pub mod local_source;
/// The registrations a read matched, read once and split by forwarding phase.
pub mod matched_registrations;
/// What the sources of a forwarded read say as a whole.
pub mod matched_sources;
/// A mock Context Source answering the forwarding tests.
#[cfg(test)]
mod mock_source;
/// What a 207 answer to a forwarded single-entity write carries (clause 6.3.6).
mod multi_status_body;
/// What the 404 of a forwarded read says of the data its source holds (clause 6.3.17).
mod not_found_answer;
/// NGSI-LD operation capability matching.
pub mod operation;
/// Whether a read's answer may be ordered (clauses 4.23.1, 5.7.2.4, 5.7.4.4).
pub mod ordering_admission;
/// Typed forwarding outcomes.
pub mod outcome;
/// A registration naming this broker is never contacted.
#[cfg(test)]
mod own_alias_forwarding_tests;
/// How a Context Source said a page of its temporal answer was cut short.
pub mod partial_page;
/// Which registrations take part in a read.
pub mod participating_read;
/// The two forwarding phases of a query read the registrations once.
#[cfg(test)]
mod phased_read_tests;
/// What the sources contacted first are asked when an auxiliary one follows them.
pub mod primary_request;
#[cfg(test)]
mod private_ip_forwarding_tests;
/// Single-entity provision forwarding.
pub mod provision;
/// Batch provision forwarding.
pub mod provision_batch;
/// Which registrations a single-entity provision is forwarded to.
pub mod provision_plan;
/// How the `datasetId` of a Delete Attribute narrows the registrations it is
/// forwarded to.
#[cfg(test)]
mod provision_plan_dataset_tests;
/// What a provision plan records the registrations stood at.
#[cfg(test)]
mod provision_plan_fence_tests;
/// How the type selector of a write narrows the registrations it is forwarded to.
#[cfg(test)]
mod provision_plan_selector_tests;
/// Purge forwarding.
pub mod provision_purge;
/// Which purges the sources of one client purge are sent, and in which order.
pub mod purge;
/// Why a forwarded entity query produced no answer.
pub mod query_forwarding_error;
/// Purge and EntityMap creation select their registrations as a read does.
#[cfg(test)]
mod query_selection_forwarding_tests;
/// Choosing how a forwarded current-entity read reaches one registration.
pub mod read_binding;
/// The fan-out shared by forwarded reads.
pub mod read_fan_out;
/// Entity versions in the model, for the merge tests.
#[cfg(test)]
mod received_fixture;
/// A context source's answer of Temporal Evolutions, decoded.
mod received_temporal_answer;
/// What becomes of a source's refusal to aggregate its part of a history.
pub mod refused_aggregate;
/// A tenant holding no registration reads none for a single-entity read or write.
#[cfg(test)]
mod registration_census_forwarding_tests;
/// The forwarded queries one registration receives.
mod registration_narrowing;
/// The context and representation one registration receives.
mod registration_payload;
/// Which registrations a forwarded operation contacts.
mod registration_selection;
/// What a context source answered a forwarded request with when it failed it.
pub mod remote_answer;
/// What a forwarded write that did not complete may have left at its source.
pub mod remote_effect;
/// Typed forwarding inputs.
pub mod request;
/// What a context source sees of a request.
mod request_identity;
/// The distinct entities and source rows one forwarded query may gather.
pub mod result_budget;
/// What a source answers a forwarded Retrieve Entity with.
mod retrieval_answer;
/// Which registrations may hold a part of the entity a temporal retrieval names.
pub mod retrieval_holders;
/// The history of a retrieved entity, read under a bound on its instances.
pub mod retrieved_history;
/// Reading a filtered history past the first answer of its source.
mod selected_history;
/// One answer read by every registration whose request a context source can't tell apart.
mod shared_answers;
/// A source several registrations lead to is asked a read once.
#[cfg(test)]
mod shared_read_forwarding_tests;
/// The registrations that gave one reading of Linked Entities no response.
pub mod silent_registrations;
/// Clause 6.3.17 single-source failure classification.
pub mod single_source_failure;
/// The warnings of a source's answer that is not read in full.
mod source_answer_failure;
/// Where a source's answer to a forwarded read continues.
mod source_continuation;
/// Sending one forwarded request and reading its answer's headers.
mod source_exchange;
/// What a registered Context Source says about its own configuration.
pub mod source_identity;
/// What tells one Context Source from another among registrations.
mod source_key;
/// How much of each source's answer a forwarded temporal read asks for.
pub mod source_paging;
/// Whether the answers of a source to the passes over a history lead on.
pub mod source_progress;
/// Which of the registrations matching a forwarded read it contacts.
pub mod source_reach;
/// Reads forwarded to one registration and how their answers are read back.
mod source_read;
/// The warnings of a forwarded read that failed or came back partial.
mod source_read_warning;
/// Walking every page of a source's answer to a forwarded query.
pub mod source_walk;
pub mod split_entities;
/// A split read reaches a source declaring no scope.
#[cfg(test)]
mod split_scope_forwarding_tests;
/// Subscription forwarding to registered context sources (clause 5.8).
pub mod subscription;
/// Why a context source did not complete a forwarded subscription operation.
pub mod subscription_forward_failure;
/// Temporal query and retrieve execution.
pub mod temporal;
/// Reading each Temporal Evolution a source answered under the context it was written in.
mod temporal_answer_reading;
/// Reading a source's temporal history to the end of its clause 6.3.10 pages.
mod temporal_history_walk;
#[cfg(test)]
mod temporal_hop_forwarding_tests;
/// Temporal response merging.
pub mod temporal_result;
/// Whom a temporal query is sent to, and whose source would refuse its `q`.
mod temporal_targets;
/// Expanding NGSI-LD names against one operation's inbound `@context`.
mod term_resolver;
/// Shared forwarding HTTP transport.
pub mod transport;
/// Reading what a context source answered a forwarded write with.
mod write_answer;
/// What a forwarded write addresses below the entity it names.
pub mod written_part;
/// The resource a forwarded write reaches at its source.
#[cfg(test)]
mod written_part_forwarding_tests;

use crate::{
    aggregation_gathering::AggregationGathering,
    cache::ForwardedGetCache,
    cooldown::CooldownRegistry,
    cooldown_policy::CooldownPolicy,
    error::FederationError,
    federation_invariant::FederationInvariant,
    forwarding_client::ForwardingClient,
    local_entity_type::LocalEntityTypeResolver,
    local_source::LocalSource,
    result_budget::ResultLimits,
    source_identity::SourceIdentityCache,
};
use andromeda_configuration::schema::federation::{FederationConfig, query::SplitEntitiesDefault};
use andromeda_http_headers::received_protocol::ReceivedProtocol;
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_registration::{
    registration_census::RegistrationCensus,
    store::{registration_directory::RegistrationDirectory, registration_routing::RegistrationRouting},
};
use std::{
    num::{NonZeroU32, NonZeroUsize},
    sync::Arc,
    time::Duration,
};

/// Service for forwarding NGSI-LD operations to registered context sources.
pub struct FederationService {
    /// Sends every request to a Context Source.
    client: ForwardingClient,
    /// Reads a registration back by identifier, and every active one for
    /// discovery.
    directory: Arc<dyn RegistrationDirectory>,
    /// The registrations forwarded operations are matched against, fenced by
    /// and accounted on.
    routing: Arc<dyn RegistrationRouting>,
    /// How many registrations the tenant holds; an operation in a tenant
    /// holding none reads no registration.
    census: RegistrationCensus,
    /// Resolves a locally-held entity's type so an attribute-level write whose
    /// request carries no `type` is matched against registrations by the type
    /// the entity actually has, rather than treated as covering every type.
    local_entity_types: Arc<dyn LocalEntityTypeResolver>,
    /// Expands and compacts the names forwarded requests and answers carry.
    engine: JsonLdEngine,
    /// This broker in the tenant the service serves: the `Via` pseudonym
    /// (clause 6.3.18) and the loops it recognises (clause 4.3.6.4).
    local: LocalSource,
    /// Protocol token appended with the local alias to every forwarded request.
    received_protocol: ReceivedProtocol,
    /// Maximum number of parallel CSR fan-out HTTP requests per operation.
    csr_concurrency: NonZeroUsize,
    /// The deadline a forwarded request gets when its registration sets none.
    default_timeout: Duration,
    /// The open cooldown windows that decline forwarded requests (clause 6.3.17).
    cooldowns: CooldownRegistry,
    /// Forwarded GET responses reused within a registration's `cacheDuration`.
    cache: ForwardedGetCache,
    /// What registered sources said about their own configuration.
    source_identities: SourceIdentityCache,
    /// What an unset `splitEntities` means in this deployment.
    split_entities_default: SplitEntitiesDefault,
    /// Most distinct entities, and most source rows, one federated query
    /// gathers (clause 4.12).
    result_limits: ResultLimits,
    /// Most attribute instances one federated temporal query gathers when it
    /// reads its sources' history to the end (clause 4.12).
    max_query_instances: NonZeroU32,
    /// How a distributed aggregated temporal query gathers the instances of
    /// the entities held in more than one part (clause 5.7.4.4).
    aggregation_gathering: AggregationGathering,
}

impl FederationService {
    /// Create a forwarding service reading registrations through `directory`
    /// and routing operations through `routing`, with its validated `Via`
    /// identity.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Internal`] when the forwarding HTTP client
    /// cannot be built from `config`, when the `Received-Protocol` token the
    /// forwarded `Via` header carries cannot be constructed, or when the
    /// cooldown policy of `config` does not validate.
    pub fn new(
        directory: Arc<dyn RegistrationDirectory>,
        routing: Arc<dyn RegistrationRouting>,
        census: RegistrationCensus,
        local_entity_types: Arc<dyn LocalEntityTypeResolver>,
        engine: JsonLdEngine,
        local: LocalSource,
        config: &FederationConfig,
    ) -> Result<FederationService, FederationError> {
        let client = ForwardingClient::configured(&config.forwarding)?;
        let received_protocol = ReceivedProtocol::try_from("1.1").map_err(|error| FederationError::from(FederationInvariant::ForwardingProtocol(error)))?;
        Ok(FederationService {
            client,
            directory,
            routing,
            census,
            local_entity_types,
            engine,
            local,
            received_protocol,
            csr_concurrency: config.forwarding.max_concurrent,
            default_timeout: config.forwarding.request_timeout(),
            cooldowns: CooldownRegistry::new(
                CooldownPolicy::try_from(&config.cooldown).map_err(|error| FederationError::from(FederationInvariant::CooldownPolicy(error)))?,
            ),
            cache: ForwardedGetCache::new(config.response_cache.max_entries.get()),
            source_identities: SourceIdentityCache::default(),
            split_entities_default: config.query.split_entities,
            result_limits: ResultLimits {
                distinct_entities: config.query.max_entities,
                source_rows: config.query.max_source_rows,
            },
            max_query_instances: config.query.max_instances,
            aggregation_gathering: AggregationGathering::configured(config.query.aggregation),
        })
    }

    /// The most forwarded requests one operation has in flight at once
    /// (`federation.forwarding.max_concurrent`).
    #[must_use]
    pub const fn forwarding_concurrency(&self) -> NonZeroUsize {
        self.csr_concurrency
    }

    /// The limits one federated query is held to before it is refused with
    /// `TooManyResults` (clause 4.12): the distinct entities it gathers from
    /// the local store and its context sources together, and the rows its
    /// sources send, duplicates included.
    #[must_use]
    pub const fn result_limits(&self) -> ResultLimits {
        self.result_limits
    }

    /// Most attribute instances one federated temporal query gathers from the
    /// context sources whose history it reads to the end, before it is refused
    /// with `TooManyResults` (clause 4.12).
    #[must_use]
    pub const fn max_query_instances(&self) -> NonZeroU32 {
        self.max_query_instances
    }

    /// How a distributed temporal query asking for an aggregated
    /// representation gathers the instances of the entities held in more than
    /// one part (clause 5.7.4.4).
    #[must_use]
    pub const fn aggregation_gathering(&self) -> AggregationGathering {
        self.aggregation_gathering
    }

    /// The JSON-LD engine forwarding expands and compacts with.
    #[must_use]
    pub const fn engine(&self) -> &JsonLdEngine {
        &self.engine
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-configuration",
        "andromeda-context-commit",
        "andromeda-context-space",
        "andromeda-entity-map",
        "andromeda-extensions",
        "andromeda-fan-out",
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
        "andromeda-ngsi-ld-problem-details",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-render",
        "andromeda-ngsi-ld-representation",
        "andromeda-ngsi-ld-request",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-outbound-http",
        "andromeda-registration",
        "andromeda-retry",
        "andromeda-telemetry",
        "andromeda-tenancy",
    ],
    allow_workspace_dev_dependencies: [
        "andromeda-ngsi-ld-geometry",
    ],
    allow_production_dependencies: ["reqwest", "tokio"],
}
