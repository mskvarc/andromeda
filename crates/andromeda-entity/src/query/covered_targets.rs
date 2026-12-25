//! The whole Entities a hop names that a context source may be asked for
//! (clauses 4.5.23.1 and 5.12).
//!
//! A Relationship may name an entity nobody holds. What the registrations of the
//! tenant do not match is asked of no source and counts towards no limit, so a
//! query is not refused for it (clause 4.12).

use crate::{
    error::EntityError,
    port::{
        linked_target::{LinkedTarget, TargetListing},
        target_coverage::TargetCoverage,
    },
    query::{EntityQueryService, target_limit::ListingPages},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName};
use andromeda_ngsi_ld_query::{entity::compiled::CompiledEntityQuery, filter::listed_holders::ListedHolders};
use std::sync::Arc;

/// A query the store decides, whose hops are followed to the context sources.
#[derive(Clone, Copy)]
pub(crate) struct StoredQuery<'q> {
    /// The branch it reads.
    pub(crate) target: &'q ContextTarget,
    /// The query.
    pub(crate) compiled: &'q CompiledEntityQuery,
}

impl EntityQueryService {
    /// The targets the last Relationship of `chain` names that the store does
    /// not hold and a context source is registered for, read from the entities
    /// `query` selects by what their own state decides.
    ///
    /// The targets are listed a page at a time. The types a page shows no source
    /// is registered for are left out of the pages after it, so targets nobody
    /// holds cost one page for each type rather than one for each ten thousand.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when they are more than one
    /// request gathers, and the store's failure when a statement or the read of
    /// the registrations fails.
    pub(crate) async fn listed_targets(&self, query: StoredQuery<'_>, chain: &[&AttributeIri]) -> Result<Vec<LinkedTarget>, EntityError> {
        let mut pages = ListingPages::within(self.target_limit());
        let mut covered: Vec<LinkedTarget> = Vec::new();
        let mut uncovered: Vec<EntityTypeName> = Vec::new();
        loop {
            let listing = TargetListing {
                chain,
                holders: ListedHolders::SourcesAlone,
                uncovered: &uncovered,
                unsupplemented: &[],
                from: pages.start(),
            };
            let page = self.query_store.linked_targets(query.target, query.compiled, &listing).await?;
            let coverage = self.coverage_of(&page.targets).await?;
            for object_type in page.targets.iter().flat_map(|target| &target.types) {
                if !coverage.names(object_type) && !uncovered.contains(object_type) {
                    uncovered.push(object_type.clone()); // clone: the target is handed to the sources
                }
            }
            covered.extend(page.targets.into_iter().filter(|target| coverage.covers(target)));
            if pages.turn(covered.len(), page.continues_from)?.is_break() {
                return Ok(covered);
            }
        }
    }

    /// Those of `targets` a context source is registered for.
    ///
    /// # Errors
    ///
    /// Returns the store's failure when the registrations cannot be read.
    pub(crate) async fn covered_targets(&self, targets: Vec<LinkedTarget>) -> Result<Vec<LinkedTarget>, EntityError> {
        let coverage = self.coverage_of(&targets).await?;
        Ok(targets.into_iter().filter(|target| coverage.covers(target)).collect())
    }

    /// What the context sources a linked Entity is read from register of the types of
    /// `targets`.
    ///
    /// # Errors
    ///
    /// Returns the store's failure when the registrations cannot be read.
    pub(crate) async fn coverage_of(&self, targets: &[LinkedTarget]) -> Result<Arc<TargetCoverage>, EntityError> {
        let mut types: Vec<EntityTypeName> = targets.iter().flat_map(|target| &target.types).cloned().collect(); // clone: a list of the types the targets keep
        types.sort_unstable();
        types.dedup();
        match self.remote_linked.as_ref().filter(|_| !types.is_empty()) {
            Some(remote) => remote.coverage(&types).await.map(Arc::new),
            None => Ok(Arc::default()),
        }
    }
}
