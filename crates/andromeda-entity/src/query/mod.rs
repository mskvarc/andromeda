//! Reading entities: clause 5.7.2 query, clause 5.6.3 retrieval, and the
//! compilation that turns request parameters into a query a store can run.

/// The list a query answers its merged Entities by (clauses 4.21, 5.7.2.4
/// and 5.7.2.5).
pub mod answer_list;
/// What a source answered of a linked entity beside others, over the tenant of the
/// hop tests.
#[cfg(test)]
mod answered_parts_tests;
/// The whole Entities a request has asked the context sources for.
pub(crate) mod asked_targets;
/// The hops of a filter over linked entities held in parts.
#[cfg(test)]
mod assembled_hops_tests;
/// Expanding, once per request, the attribute member names a response carries.
pub mod attribute_expansion;
/// Filtering an entity's attributes down to what the client asked for.
pub mod attribute_projection;
/// Compiling request parameters into a [`CompiledEntityQuery`].
pub mod compilation;
/// Where a join reads whole Linked Entities from (clause 4.5.23).
pub(crate) mod core_linked_source;
/// The whole Entities a hop names that a context source is registered for.
pub(crate) mod covered_targets;
/// Narrowing an entity's attribute instances by `datasetId`.
pub mod dataset_filter;
/// Both ways to decide a filter over split entities, for the tests.
#[cfg(test)]
pub(crate) mod decided_filter_fixture;
/// The types Relationships declare linked entities to be of (clause 4.5.23.1).
pub(crate) mod declared_types;
/// The filters `splitEntities` holds back, decided on the merged entities
/// (clause 5.7.2.4).
pub mod deferred_filters;
/// Locally held entities as versions to merge, and merged versions compacted.
pub mod entity_versions;
/// Expanded entities the tests over split linked entities hold.
#[cfg(test)]
pub(crate) mod expanded_fixture;
/// Merging locally held entities with those a context source returned.
pub mod forwarded_merge;
/// The tenant the tests following the hops of a filter are built on.
#[cfg(test)]
pub(crate) mod hop_tenant_test_double;
/// The split Entities a filter has had the context sources asked for, and the
/// types they are known by.
pub(crate) mod known_targets;
/// Gathering the entity states the hops of an in-memory filter cross into
/// (clause 4.9).
pub mod linked_filter_states;
/// The Linked Entities a join reaches (clause 4.5.23).
pub mod linked_graph;
/// The query a read of the entities this broker holds runs (clause 5.7.2.4).
pub mod local_read;
/// The Linked Entities a subscription's `join` reaches from the entities of
/// one notification (clause 4.5.23).
pub mod notification_join;
/// A context source holding a part of one entity, for the tests of a join.
#[cfg(feature = "test-support")]
pub mod one_part_source;
/// Reading one page of an entity query: its heads, then the Entities of the
/// heads kept.
pub mod page_read;
/// The hops of a filter that left types out of their listing, for the join after it.
pub(crate) mod partly_listed_hops;
/// The objects the hops of a filter name, each still to be read.
pub(crate) mod pending_step;
/// Continuing a page cut from a prefix of the spatial index's candidates
/// past its last candidate.
pub(crate) mod prefix_continuation;
/// A page cut from a prefix of the spatial index's candidates, continued from
/// the index.
#[cfg(test)]
mod prefix_continuation_tests;
/// Compiling raw `pick`/`omit` terms into the clause 4.21 projection.
pub mod projection_compilation;
/// What a clause 4.21 projection leaves of an entity.
pub mod projection_remainder;
/// The split linked Entities the hops of a filter have reached, each assembled
/// from the parts of its holders (clauses 4.3.6.7 and 5.7.2.4).
pub mod reached_entities;
/// Resolving a Linked Entity the local store does not hold (clause 4.5.23.1).
pub mod remote_linked;
/// The read operations themselves.
pub mod retrieval;
/// Clause 5.6.3 retrieval over a store holding one entity.
#[cfg(test)]
mod retrieval_tests;
/// Compiling a query's entity selectors (clause 5.2.33) against the context.
/// The service the read-path unit tests are built on.
#[cfg(test)]
pub(crate) mod service_test_double;
/// The Attribute names the clause 4.5.4 simplified representation renders.
pub mod simplified_names;
/// The entities context sources hold, or hold a part of, that the hops of a
/// stored query reach (clauses 4.3.6.7 and 4.5.23.1).
pub mod source_held_hops;
/// The hops of a filter followed to a context source, from a stored query and
/// from entities in memory.
#[cfg(test)]
mod source_held_hops_tests;
/// Narrowing a geo-query to an identifier set through the spatial index.
pub mod spatial_prefilter;
/// Gathering the split Entities the hops of an in-memory filter cross into.
pub(crate) mod split_filter_states;
/// Following the hops of a stored query to the split Entities context sources
/// hold a part of.
pub(crate) mod split_hops;
/// Where a join reads split Linked Entities from (clauses 4.3.6.7 and 4.5.23).
pub(crate) mod split_linked_source;
/// The join of split Linked Entities, over the tenant of the hop tests.
#[cfg(test)]
mod split_linked_source_tests;
/// Listing the split Entities a hop of a stored query names.
pub(crate) mod split_listing;
/// Narrowing a stored state to what a read selected, before compaction.
pub(crate) mod state_projection;
/// Answering a page of an entity query one Entity at a time.
pub mod streamed_page;
/// A page of an entity query answered one Entity at a time.
#[cfg(test)]
mod streamed_page_tests;
/// What bounds the targets the hops of one filter have the context sources asked
/// for.
pub(crate) mod target_limit;
/// Following the hops of a stored query to the whole Entities context sources
/// hold.
pub(crate) mod whole_hops;

use crate::{
    compiled_cache::CompiledQueryCache,
    port::{query::EntityQueryStore, retrieved_entity_reader::RetrievedEntityReader},
    query::remote_linked::RemoteLinkedEntitySource,
    spatial_acceleration::SpatialAcceleration,
};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_query::{
    filter::{compilation::FilterAdmission, complexity::FilterComplexityLimits, language_targeting::LanguageTargeting},
    geo::admission::GeoQueryAdmission,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use std::sync::Arc;
use typed_builder::TypedBuilder;

/// Service for querying and retrieving NGSI-LD entities.
///
/// Built with [`EntityQueryService::builder`]; `remote_linked` is the source
/// consulted for an `objectType`-annotated Linked Entity the store does not
/// hold, `None` resolving links against the local store alone.
#[derive(TypedBuilder)]
pub struct EntityQueryService {
    /// The store entities are retrieved from, each with its system times: one
    /// for a retrieval, many for the Linked Entities a query follows.
    retrieved_entities: Arc<dyn RetrievedEntityReader>,
    /// The store queries are answered from.
    query_store: Arc<dyn EntityQueryStore>,
    /// The JSON-LD engine every term is expanded and compacted with.
    engine: JsonLdEngine,
    /// The compiled queries the service reuses, empty when it is built.
    #[builder(default = CompiledQueryCache::new(), setter(skip))]
    compiled_cache: CompiledQueryCache,
    /// Which spatial index, if any, a geo query may be narrowed through.
    spatial: SpatialAcceleration,
    /// The tenant whose partition every read stays inside.
    tenant: TenantRef,
    /// Where a Linked Entity the local store does not hold is fetched from
    /// (clause 4.5.23.1). Absent in a composition that resolves links purely
    /// locally.
    remote_linked: Option<Arc<dyn RemoteLinkedEntitySource>>,
    /// What a query's geo-query and distance ordering are admitted under:
    /// the reference geometry limits past which the query is too complex to
    /// resolve (clause 5.5.6), and whether a `near` distance band is served.
    geo_admission: GeoQueryAdmission,
    /// What a query's target languages may be and how they select
    /// languageMap keys: the broker's `q_target_languages` level.
    language_targeting: LanguageTargeting,
    /// The most a query's `q` filter may ask of the broker before it is too
    /// complex to resolve (clause 5.5.6).
    filter_complexity: FilterComplexityLimits,
}

impl EntityQueryService {
    /// Return a reference to the underlying JSON-LD engine.
    #[must_use]
    pub const fn engine(&self) -> &JsonLdEngine {
        &self.engine
    }

    /// What a query's geo-query is admitted under.
    #[must_use]
    pub const fn geo_admission(&self) -> GeoQueryAdmission {
        self.geo_admission
    }

    /// What a query's target languages may be and how they select languageMap keys.
    #[must_use]
    pub const fn language_targeting(&self) -> LanguageTargeting {
        self.language_targeting
    }

    /// What request validation admits a query's `q` under: the complexity
    /// limits and the `q_target_languages` level of the broker.
    #[must_use]
    pub const fn filter_admission(&self) -> FilterAdmission {
        FilterAdmission {
            complexity: self.filter_complexity,
            language_targeting: self.language_targeting,
        }
    }
}
