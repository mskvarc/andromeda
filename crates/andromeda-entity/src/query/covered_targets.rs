//! The targets of a hop a context source may be asked for (clauses 4.5.23.1 and
//! 5.12).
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
    query::EntityQueryService,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::result_budget::ResultBudgetExceeded;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName, uri::Uri};
use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use std::num::NonZeroU32;

impl EntityQueryService {
    /// The targets the last Relationship of `chain` names that the store does
    /// not hold and a context source is registered for, read from the entities
    /// `compiled` selects by what their own state decides.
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
    pub(crate) async fn listed_targets(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        chain: &[&AttributeIri],
    ) -> Result<Vec<LinkedTarget>, EntityError> {
        let maximum = self.remote_linked.as_ref().map_or(NonZeroU32::MIN, |remote| remote.target_limit());
        let too_many = || ResultBudgetExceeded::DistinctEntities { maximum };
        let mut covered: Vec<LinkedTarget> = Vec::new();
        let mut uncovered: Vec<EntityTypeName> = Vec::new();
        let mut from: Option<Uri> = None;
        loop {
            let listing = TargetListing {
                chain,
                uncovered: &uncovered,
                from: from.as_ref(),
            };
            let page = self.query_store.unheld_targets(target, compiled, &listing).await?;
            let coverage = self.coverage_of(&page.targets).await?;
            for object_type in page.targets.iter().flat_map(|target| &target.object_types) {
                if !coverage.names(object_type) && !uncovered.contains(object_type) {
                    uncovered.push(object_type.clone()); // clone: the target is handed to the sources
                }
            }
            covered.extend(page.targets.into_iter().filter(|target| coverage.covers(target)));
            if u32::try_from(covered.len()).map_or(true, |covered| covered > maximum.get()) {
                return Err(too_many().into());
            }
            match page.continues_from {
                None => return Ok(covered),
                // A page that ends in the object it started at holds that object
                // alone, declared in more ways than one page reads.
                next if next == from => return Err(too_many().into()),
                next => from = next,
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

    /// What the context sources register of the types `targets` are declared
    /// of.
    async fn coverage_of(&self, targets: &[LinkedTarget]) -> Result<TargetCoverage, EntityError> {
        let mut types: Vec<EntityTypeName> = targets.iter().flat_map(|target| &target.object_types).cloned().collect(); // clone: a list of the types the targets keep
        types.sort_unstable();
        types.dedup();
        match self.remote_linked.as_ref().filter(|_| !types.is_empty()) {
            Some(remote) => remote.coverage(&types).await,
            None => Ok(TargetCoverage::default()),
        }
    }
}
