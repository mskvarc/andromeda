//! Fetching the parts context sources hold of the split entities the hops of a
//! `q` filter name (clauses 4.3.6.7, 4.5.23.1 and 5.7.2.4).
//!
//! They are asked for in pages, as whole entities are, and each page goes through
//! the two phases of a query (clause 4.3.6.2): the auxiliary sources are asked
//! once the others have answered. Which source is asked for which target, and
//! which part of an answer is whose, is the page's to say.

use crate::linked_forwarding::{
    LinkedForwarding,
    filter_targets::{TARGETS_PER_REQUEST, query_for, request_for, unanswered},
};
use andromeda_entity::{
    error::EntityError,
    port::{
        split_page::{PartsRequest, SplitPage},
        split_target::{SplitTarget, TargetAnswers},
    },
};
use andromeda_federation::{outcome::ForwardedEntities, result_budget::ResultBudget, split_entities::SplitEntities};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;
use futures::stream;

impl LinkedForwarding {
    /// Fetch the parts the sources hold of `targets`, under one budget for the
    /// call (clause 4.12).
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when the sources answer more than
    /// the budget admits, and [`EntityError::Persistence`] when the
    /// registrations cannot be read. A source that cannot be reached leaves its
    /// parts out and is reported.
    pub(super) async fn parts_of_targets(&self, targets: &[SplitTarget]) -> Result<TargetAnswers, EntityError> {
        let budget = ResultBudget::new(self.federation.result_limits());
        // The names are written as the IRIs they are, so no `@context` of the
        // request is needed to read them.
        let context = ContextSpec::core_only();
        let pages = targets.chunks(TARGETS_PER_REQUEST);
        // Collected, since a stream that maps borrowed pages itself is not `Send`.
        let asked: Vec<_> = pages.clone().map(|page| self.page_of_parts(SplitPage::new(page), &context, &budget)).collect();
        let firsts = pages.filter_map(|page| page.first()).map(|target| &target.id);
        let (answers, failures) = self.gathered(stream::iter(asked), firsts).await?;
        Ok(TargetAnswers { answers, failures })
    }

    /// Ask the sources for their parts of the targets of `page`.
    async fn page_of_parts(&self, page: SplitPage<'_>, context: &ContextSpec, budget: &ResultBudget) -> Result<Vec<ForwardedEntities>, EntityError> {
        let query = parts_query(page.targets().iter());
        // Both phases match the same registrations, so they are read once.
        let matched = self
            .federation
            .match_query(&self.live_target, &request_for(&query, SplitEntities::Split, context, budget))
            .await;
        let phases = match matched {
            Ok(matched) => matched.into_phases(),
            Err(error) => return unanswered(error),
        };
        let mut answers = self.parts(page.asked_of_holders(phases.primary), context, budget).await?;
        let supplements = page.asked_of_supplements(phases.auxiliary, &answers);
        answers.extend(self.parts(supplements, context, budget).await?);
        Ok(answers)
    }

    /// The parts the sources answer `request` with, none where it asks nothing.
    async fn parts(&self, mut request: PartsRequest<'_>, context: &ContextSpec, budget: &ResultBudget) -> Result<Vec<ForwardedEntities>, EntityError> {
        if request.targets().is_empty() {
            return Ok(Vec::new());
        }
        let query = parts_query(request.targets().iter().copied());
        let registrations = request.take_registrations();
        let answers = self
            .answers_to(request_for(&query, SplitEntities::Split, context, budget), registrations)
            .await?;
        Ok(request.parts_of(answers))
    }
}

/// The query naming `targets`, of any of their types.
fn parts_query<'t>(targets: impl Iterator<Item = &'t SplitTarget> + Clone) -> EntityQueryParameters {
    query_for(targets.map(|target| (&target.id, target.types.as_slice())))
}
