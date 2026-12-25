//! The non-local half of Linked Entity resolution (clause 4.5.23.1).
//!
//! Clause 4.5.23.1 makes a Relationship's `objectType` annotation the statement
//! that its object is an Internal Linked Entity: an entity of the declared type
//! that exists somewhere in the distributed system, not necessarily in the
//! store the request reached. The traversal therefore has two halves, the
//! local store answers for what it holds, and whatever holds the rest answers
//! through this port.
//!
//! The port is deliberately blind to how the remainder is reached. A broker
//! composed without federation supplies no implementation at all and resolves
//! links purely locally; a federated composition supplies one that forwards to
//! the registered context sources.

use crate::{
    error::EntityError,
    port::{
        linked_target::LinkedTarget,
        split_target::{SplitTarget, TargetAnswers},
        target_coverage::TargetCoverage,
        target_reader::TargetReader,
    },
};
use andromeda_federation::split_entities::SplitEntities;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{held::HeldIdentifiers, source::RemoteResolution};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use futures::future::BoxFuture;
use std::{
    fmt,
    num::{NonZeroU32, NonZeroUsize},
};

/// Fetches an `objectType`-annotated Linked Entity that is not stored locally
/// (clause 4.5.23.1: a Relationship annotated with an `objectType` declares its
/// object to be an Internal Linked Entity).
///
/// An implementation returns the entity itself together with the linked
/// entities it resolved for the depth that remains beyond it, so one round trip
/// answers for a whole remote sub-graph rather than one hop of it.
///
/// The signature is spelled in its desugared form, the same shape
/// `#[async_trait::async_trait]` expands to, because this crate carries
/// `async-trait` only as a development dependency, exactly as the store ports
/// in [`crate::port`] do. Implementors are free to write `#[async_trait]`.
pub trait RemoteLinkedEntitySource: fmt::Debug + Send + Sync + 'static {
    /// Fetch the entity `id` names, declared to be of `types`, plus the linked entities
    /// reachable from it within the remaining depth.
    ///
    /// A source that offers the retrieval of an entity is asked for `id` whatever its
    /// type, and one that offers a query alone for `id` of one of `types`.
    ///
    /// `remaining_depth` counts the traversal levels still to be resolved
    /// *including* the level `id` itself sits on, so a value of one means the
    /// entity alone is wanted and nothing it links to.
    ///
    /// `held` yields, in traversal order, the identifiers the caller has
    /// already resolved or deliberately excluded, and never `id`. An
    /// implementation passes them on as the entities the requester already
    /// holds (clause 4.5.23 `containedBy`), which keeps a link back into the
    /// already-walked part of the graph from being fetched twice.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError`] when the remainder of the system cannot be
    /// consulted at all. A source that merely fails to produce an entity
    /// returns no entity and a failure describing why:
    /// clause 4.5.23 leaves an unresolvable Relationship as a plain URI rather
    /// than failing the retrieval.
    fn fetch_linked<'life0, 'life1, 'life2, 'life3, 'life4, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
        types: &'life2 [EntityTypeName],
        remaining_depth: NonZeroU32,
        held: HeldIdentifiers<'life3>,
        context: &'life4 ContextSpec,
    ) -> BoxFuture<'async_trait, Result<RemoteResolution<ReceivedState>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        'life4: 'async_trait,
        Self: 'async_trait;

    /// How many Linked Entities one level of a traversal may fetch through
    /// this source at once.
    fn concurrency(&self) -> NonZeroUsize;

    /// Whether any context source is registered, so a target the store does not
    /// hold may be held by one. Asking costs no read of the store.
    fn reaches_sources(&self) -> bool;

    /// What the `splitEntities` of a request or a Subscription, `explicit`, resolves
    /// to: the default of the deployment where it says nothing (clause 4.3.6.7).
    fn split_entities(&self, explicit: Option<bool>) -> SplitEntities;

    /// The most targets one filter may have fetched (clause 4.12).
    fn target_limit(&self) -> NonZeroU32;

    /// What the registrations whose sources a linked Entity of one of `types` is read
    /// from register. Asking costs one read of the registrations and no request.
    ///
    /// # Errors
    ///
    /// Returns the failure of the broker's own store when the registrations
    /// cannot be read.
    fn coverage<'life0, 'life1, 'async_trait>(&'life0 self, types: &'life1 [EntityTypeName]) -> BoxFuture<'async_trait, Result<TargetCoverage, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Fetch the whole entities `targets` name, for a filter to be decided on:
    /// every Attribute of each, whatever the filter reads. Several sources
    /// answering one each contribute their part.
    ///
    /// The targets are asked for by identifier and type, a page of them in one
    /// request to a source, so the requests grow with the pages and not with the
    /// targets. A source that takes no query is asked for one entity at a time. An
    /// auxiliary source never supplies a missing entity, so none is asked (clause
    /// 4.3.6.2).
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when the sources answer more than
    /// one request may gather (clause 4.12), and the failure of the broker's
    /// own store when the registrations cannot be read. A source that cannot
    /// be reached leaves its targets out and is reported among the failures.
    fn fetch_targets<'life0, 'life1, 'async_trait>(
        &'life0 self,
        targets: &'life1 [LinkedTarget],
    ) -> BoxFuture<'async_trait, Result<RemoteResolution<ReceivedState>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait;

    /// Fetch the parts the context sources hold of the split entities `targets`
    /// name for `reader`, asked for as those of
    /// [`RemoteLinkedEntitySource::fetch_targets`] are.
    ///
    /// A target is asked of the sources its types lead to that were not asked for it by
    /// one of them, and that answered no part of it. What a source answers of a target
    /// by the types of one beside it is reported with the rest. The auxiliary sources
    /// are asked once the others have answered, and only for the targets that exist:
    /// those stored here and those another source holds (clause 4.3.6.2).
    ///
    /// # Errors
    ///
    /// As [`RemoteLinkedEntitySource::fetch_targets`] for [`TargetReader::Filter`].
    /// Whatever keeps a page of a join from being read is reported among the
    /// failures.
    fn fetch_parts<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        targets: &'life1 [&'life2 SplitTarget],
        reader: TargetReader,
    ) -> BoxFuture<'async_trait, Result<TargetAnswers, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
}
