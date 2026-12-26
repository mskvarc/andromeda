//! Typed inputs for context-source federation operations.

use crate::{
    forwarded_query::client_query::ClientQuery,
    operation::{ForwardingOperation, ProvisionResource},
    refused_aggregate::RefusedAggregate,
    result_budget::ResultBudget,
    source_paging::SourcePaging,
    source_reach::SourceReach,
    split_entities::SplitEntities,
    written_part::WrittenPart,
};
use andromeda_entity_map::reuse::EntityMapUse;
use andromeda_http_headers::via::Via;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::entity_map::EntityMap;
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    filter::reading::filter_reading::FilterReading,
    geo::compiled_geo_query::CompiledGeoQuery,
    name_stage::Written,
    type_selection::TypeSelection,
};
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use http::HeaderMap;

/// The headers of the request that triggered a forwarding, read for the
/// `contextSourceInfo` pairs whose value is `urn:ngsi-ld:request` (clause
/// 6.3.19) and for the `Via` chain to extend (clause 6.3.18).
#[derive(Debug, Clone, Copy, Default)]
pub struct TriggeringRequest<'a> {
    /// The incoming `Via` header for loop detection; absent when this broker
    /// originates the operation.
    pub via: Option<&'a Via>,
    /// The full incoming header map, for pass-through values.
    pub headers: Option<&'a HeaderMap>,
}

/// The `EntityMap` a read runs under (clause 5.5.14).
#[derive(Debug, Clone, Copy)]
pub enum EntityMapInUse<'a> {
    /// No map: the registrations are matched by clause 5.12 and no location
    /// is forwarded.
    None,
    /// A live referenced map: only its sources are contacted, each told the
    /// map its source used before, or this map when no link is recorded yet.
    Referenced(&'a EntityMap),
    /// The map being minted for this request: the registrations are matched
    /// by clause 5.12 and every source is told the map's location, so it can
    /// join the unitary sequence from its first request.
    Minting(&'a EntityMap),
    /// A live referenced map that fixes the sources contacted and is named to
    /// none of them: a map pins the inputs of the request it was created for
    /// (clause 5.5.14), and a source refuses it on a request with others.
    Unnamed(&'a EntityMap),
}

impl<'a> From<&'a EntityMapUse> for EntityMapInUse<'a> {
    fn from(map_use: &'a EntityMapUse) -> EntityMapInUse<'a> {
        match map_use {
            EntityMapUse::Reuse { map, .. } => EntityMapInUse::Referenced(map),
            EntityMapUse::Mint(map) => EntityMapInUse::Minting(map),
            EntityMapUse::None => EntityMapInUse::None,
        }
    }
}

impl EntityMapInUse<'_> {
    /// The live map that fixes the registrations, if one is referenced.
    #[must_use]
    pub const fn referenced(&self) -> Option<&EntityMap> {
        match self {
            EntityMapInUse::Referenced(map) | EntityMapInUse::Unnamed(map) => Some(map),
            EntityMapInUse::Minting(_) | EntityMapInUse::None => None,
        }
    }

    /// The `NGSILD-EntityMap` a forwarded request to `registration` carries.
    #[must_use]
    pub fn location_for(&self, registration: &Identifier) -> Option<&Identifier> {
        match self {
            EntityMapInUse::Referenced(map) => Some(map.linked_map_for(registration).unwrap_or(&map.id)),
            EntityMapInUse::Minting(map) => Some(&map.id),
            EntityMapInUse::Unnamed(_) | EntityMapInUse::None => None,
        }
    }

    /// The map as a further request of the same read runs under it: it fixes
    /// the sources as before, and no source is told of it.
    #[must_use]
    pub const fn unnamed(self) -> Self {
        match self {
            EntityMapInUse::Referenced(map) | EntityMapInUse::Unnamed(map) => EntityMapInUse::Unnamed(map),
            EntityMapInUse::Minting(_) | EntityMapInUse::None => EntityMapInUse::None,
        }
    }
}

/// Parameters for forwarding a single-entity provision operation.
pub struct ForwardProvisionRequest<'a> {
    /// The resource the operation addresses: the entity or its temporal
    /// evolution.
    pub resource: ProvisionResource,
    /// Entity ID to target, if applicable.
    pub entity_id: &'a Identifier,
    /// The clause 4.17 selector the request names its target entity's types
    /// with, matched against each registration by clause 5.12. A request that
    /// carries a single type names it as a one-type selector; without one, the
    /// local entity's own types stand in.
    pub entity_type_selector: Option<&'a TypeSelection<Written>>,
    /// The part of the entity the operation writes: the path below the entity, and the
    /// attribute the registration information entries are filtered by.
    pub part: WrittenPart<'a>,
    /// The one `datasetId` whose Attribute instance the operation targets,
    /// named by its `datasetId` parameter (clauses 5.6.5 and 5.6.13): a
    /// registration declaring `datasetId`s is matched only when it lists it
    /// (clause 5.12). Absent for an operation that takes no such parameter,
    /// or that deletes every instance.
    pub dataset: Option<&'a DatasetSelector>,
    /// HTTP method for the forwarded request.
    pub method: reqwest::Method,
    /// The JSON-LD context the triggering request resolved to.
    pub context: &'a ContextSpec,
    /// NGSI-LD operation being forwarded.
    pub operation: ForwardingOperation,
    /// Query string appended to the forwarded URL.
    pub query_string: Option<&'a str>,
    /// The request that triggered this forwarding.
    pub triggering: TriggeringRequest<'a>,
}

/// Parameters for forwarding a temporal entity query.
#[derive(Clone, Copy)]
pub struct ForwardTemporalQueryRequest<'a> {
    /// The client's temporal query, narrowed per registration before it is
    /// forwarded (clause 4.3.6.1) and the source of the type and identifiers
    /// the registrations are matched against.
    pub client_query: &'a TemporalQueryParameters,
    /// Whether the attribute-reading filters stay with the broker (clause 5.7.4.4).
    pub split: SplitEntities,
    /// The JSON-LD context the triggering request resolved to.
    pub context: &'a ContextSpec,
    /// NGSI-LD operation being forwarded.
    pub operation: ForwardingOperation,
    /// The request that triggered this forwarding.
    pub triggering: TriggeringRequest<'a>,
    /// The reading of the expanded context source filter selecting the
    /// registrations to contact (clause 5.7.4.3), if the client sent one.
    pub csf: Option<&'a FilterReading>,
    /// The client's geoquery, compiled, which a registration's declared
    /// geometry has to admit for it to be contacted (clauses 4.3.6.1 and
    /// 5.10.2.4).
    pub geo: Option<&'a CompiledGeoQuery>,
    /// Registration modes included in this forwarding phase.
    pub mode_filter: CsrModeFilter,
    /// Which of the matching registrations are contacted: a request repeated
    /// to follow up one source's answer goes to that source alone.
    pub reach: SourceReach<'a>,
    /// The `EntityMap` the request runs under (clause 5.5.14).
    pub entity_map: EntityMapInUse<'a>,
    /// How much of each source's answer is read.
    pub paging: SourcePaging<'a>,
    /// What becomes of a source refusing the representation it is asked for.
    pub refused: RefusedAggregate,
}

/// Which HTTP binding a Query Entities request arrived on, which the forwarded
/// read prefers to mirror when the registration advertises it (clauses 4.3.6.1,
/// 6.23.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryDelivery {
    /// `GET /entities` (prefers `queryEntity`).
    Query,
    /// `POST /entityOperations/query` (prefers `queryBatch`).
    Batch,
}

/// Parameters for forwarding an entity query.
pub struct ForwardQueryRequest<'a> {
    /// The client's query, narrowed per registration before it is forwarded
    /// (clause 4.3.6.1) and the source of the type and identifiers the
    /// registrations are matched against.
    pub client_query: ClientQuery<'a>,
    /// The binding the client's query arrived on, which the forward prefers to
    /// mirror (clause 6.23.1).
    pub delivery: QueryDelivery,
    /// Whether the attribute-reading filters stay with the broker (clause 5.7.2.4).
    pub split: SplitEntities,
    /// The JSON-LD context the triggering request resolved to.
    pub context: &'a ContextSpec,
    /// The request that triggered this forwarding.
    pub triggering: TriggeringRequest<'a>,
    /// The reading of the expanded context source filter selecting the
    /// registrations to contact (Table 6.4.3.2-1 `csf`), if the client sent
    /// one.
    pub csf: Option<&'a FilterReading>,
    /// The client's geoquery, compiled, which a registration's declared
    /// geometry has to admit for it to be contacted (clauses 4.3.6.1 and
    /// 5.10.2.4).
    pub geo: Option<&'a CompiledGeoQuery>,
    /// The `EntityMap` the request runs under (clause 5.5.14).
    pub entity_map: EntityMapInUse<'a>,
    /// The entities the request may gather from every source it contacts,
    /// shared by all its forwarding phases (clause 4.12).
    pub budget: &'a ResultBudget,
}

/// Parameters for forwarding a single-entity retrieval, current or temporal.
#[derive(Clone, Copy)]
pub struct ForwardRetrieveRequest<'a> {
    /// The entity to retrieve.
    pub entity_id: &'a Identifier,
    /// Which of the matching registrations are contacted: the sender of a
    /// notification being re-assembled already supplied its part (clause
    /// 5.8.6), and a request repeated to follow up one source's answer goes
    /// to that source alone.
    pub reach: SourceReach<'a>,
    /// The client's retrieval parameters, narrowed per registration before
    /// they are forwarded (clause 4.3.6.1). Clauses 5.7.1.4 and 5.7.3.4 know
    /// no split entities, so every parameter that is not narrowed travels.
    pub client_query: ClientQuery<'a>,
    /// The JSON-LD context the triggering request resolved to.
    pub context: &'a ContextSpec,
    /// The request that triggered this forwarding.
    pub triggering: TriggeringRequest<'a>,
    /// The registration modes the request contacts, applied when its
    /// registrations are matched (clause 4.3.6.2).
    pub mode_filter: CsrModeFilter,
    /// The `EntityMap` the request runs under (clause 5.5.14).
    pub entity_map: EntityMapInUse<'a>,
}

/// What one forwarded discovery query addresses (clauses 5.7.5 to 5.7.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryTarget<'a> {
    /// `/types`: the available entity types (clauses 5.7.5 and 5.7.6).
    Types,
    /// `/types/{type}`: one entity type (clause 5.7.7).
    Type(&'a EntityTypeName),
    /// `/attributes`: the available attributes (clauses 5.7.8 and 5.7.9).
    Attributes,
    /// `/attributes/{attrId}`: one attribute (clause 5.7.10).
    Attribute(&'a AttributeName),
}

/// Parameters for forwarding a type or attribute discovery query.
pub struct ForwardDiscoveryRequest<'a> {
    /// The discovery resource the query addresses.
    pub target: DiscoveryTarget<'a>,
    /// The query string of the triggering request.
    pub query_string: &'a str,
    /// The JSON-LD context the triggering request resolved to.
    pub context: &'a ContextSpec,
    /// The discovery operation being forwarded (clauses 5.7.5 to 5.7.10).
    pub operation: ForwardingOperation,
    /// The request that triggered this forwarding.
    pub triggering: TriggeringRequest<'a>,
}

/// Registration modes included in a forwarding phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsrModeFilter {
    /// Include all registration modes.
    All,
    /// Exclude auxiliary registrations.
    ExcludeAuxiliary,
    /// Include only auxiliary registrations.
    AuxiliaryOnly,
}
