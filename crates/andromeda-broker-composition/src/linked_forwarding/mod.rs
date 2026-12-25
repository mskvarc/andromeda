//! Resolving a Linked Entity this broker does not hold through the registered
//! context sources (clause 4.5.23.1).
//!
//! Clause 4.5.23.1 lets a Relationship annotate its object with an
//! `objectType`, which declares that object an Internal Linked Entity: an
//! entity of the declared type that exists in the distributed system, whether
//! or not this broker holds it. The Core traversal and the temporal traversal
//! answer for what this broker holds and ask a remote source for the rest;
//! [`LinkedForwarding`] is that source for both. Fetching one Linked Entity is
//! the same forwarded retrieval whichever traversal asks: the same
//! registrations are reached, a source warning means the same unresolved
//! entity, and an unreachable forwarding degrades the join the same way. What
//! the two differ in is the retrieval's parameters and how the answers of
//! several sources are gathered, which each port implementation states.

mod entity;
mod filter_targets;
mod linked_requests;
mod resolution_failure;
mod split_targets;
#[cfg(test)]
mod split_targets_tests;
mod temporal;
mod traversal_parameters;

use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::{
    FederationService,
    forwarded_query::client_query::ClientQuery,
    request::{CsrModeFilter, EntityMapInUse, ForwardRetrieveRequest, TriggeringRequest},
    source_reach::SourceReach,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::sync::Arc;

/// Fetches `objectType`-annotated Linked Entities, and their temporal
/// evolution, from the context sources registered for them (clause
/// 4.5.23.1).
#[derive(derive_more::Debug)]
pub(crate) struct LinkedForwarding {
    /// The forwarding service that owns registration matching and transport.
    #[debug(skip)]
    federation: Arc<FederationService>,
    /// The tenant's live branch, which every linked retrieval reads.
    live_target: ContextTarget,
}

impl LinkedForwarding {
    /// Resolve Linked Entities through the given forwarding service.
    pub(crate) const fn new(federation: Arc<FederationService>, live_target: ContextTarget) -> LinkedForwarding {
        LinkedForwarding { federation, live_target }
    }
}

/// The forwarded retrieval of the Linked Entity `id`, asking each source what
/// `client_query` states under `context`.
fn linked_request<'a>(id: &'a Identifier, client_query: ClientQuery<'a>, context: &'a ContextSpec) -> ForwardRetrieveRequest<'a> {
    ForwardRetrieveRequest {
        entity_id: id,
        reach: SourceReach::Every,
        client_query,
        context,
        // A linked retrieval starts at this broker rather than being a hop of
        // an inbound one, so there is no `Via` chain to extend and no headers
        // to pass through.
        triggering: TriggeringRequest::default(),
        // Clause 4.3.6.2: an auxiliary context source only supplements an
        // entity that already exists, never supplies a missing one.
        mode_filter: CsrModeFilter::ExcludeAuxiliary,
        entity_map: EntityMapInUse::None,
    }
}
