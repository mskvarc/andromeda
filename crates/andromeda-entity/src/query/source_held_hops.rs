//! The entities context sources hold, or hold a part of, that the hops of a
//! stored query reach (clauses 4.9, 4.3.6.7 and 4.5.23.1).
//!
//! The store compiles a `rel{…}` hop to a read of the entities it holds. A
//! Relationship annotated with an `objectType` may name one it does not hold,
//! which clause 4.5.23.1 makes retrievable all the same, and with split
//! Entities a source may hold a further part of one it does. Those targets are
//! listed and fetched before the query runs, what the filter asks past the hop
//! is judged on them in memory, and the query is handed the ones that hold. The
//! store then selects, counts, orders and pages the entities of both kinds in
//! one statement.
//!
//! Whether Entities are whole or split decides what a hop reads, so each reading
//! is a module of its own and hands its verdicts to this one.
//!
//! A filter that follows no Relationship and a tenant without a registered
//! context source are answered before anything is read.

use crate::{
    error::EntityError,
    query::{EntityQueryService, covered_targets::StoredQuery, local_read::LocalRead, reached_entities::ReachedEntities},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::split_entities::SplitEntities;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    entity::compiled::CompiledEntityQuery,
    filter::{
        Filter,
        compiled_filter::CompiledFilter,
        reading::{hop::Hop, source_held_targets::JudgedTargets, term_reading::TermReading},
    },
    standing_instant::StandingInstant,
};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use chrono::Utc;
use std::sync::Arc;

/// What the hops of a query reach at context sources.
#[derive(Debug, Default)]
pub struct SourceHeldHops {
    /// The filter naming the entities that hold and passing over those judged
    /// here, `None` when the sources hold no part of any and the query runs as
    /// it is.
    q: Option<CompiledFilter>,
    /// What the context sources warned of. The hops reach nothing through a
    /// target one left unanswered.
    failures: Vec<LinkedResolutionFailure>,
    /// The split Entities the hops reached, `None` where Entities are whole or
    /// nothing was followed.
    reached: Option<ReachedEntities>,
}

/// The verdicts on the targets the hops of a query land on.
#[derive(Default)]
pub(crate) struct JudgedHops {
    /// The verdict for each hop of each term, none for one that lands on nothing at
    /// a context source.
    pub(crate) hops: Vec<JudgedHop>,
    /// What the context sources left unanswered.
    pub(crate) failures: Vec<LinkedResolutionFailure>,
    /// The split Entities the hops reached, `None` where Entities are whole.
    pub(crate) reached: Option<ReachedEntities>,
}

/// What judging the targets of one hop of one term came to.
pub(crate) struct JudgedHop {
    /// The term.
    pub(crate) term: TermReading,
    /// The depth of the hop, counted from zero.
    pub(crate) depth: usize,
    /// The verdict.
    pub(crate) targets: JudgedTargets,
}

impl SourceHeldHops {
    /// `compiled` with its filter told of the entities found.
    #[must_use]
    pub fn applied_to(&self, compiled: Arc<CompiledEntityQuery>) -> Arc<CompiledEntityQuery> {
        let Some(q) = &self.q else {
            return compiled;
        };
        // The compilation is shared by every page of the query and outlives what
        // the sources hold now, so the query that names it is a copy.
        let mut compiled = Arc::unwrap_or_clone(compiled);
        compiled.selection.q = Some(q.clone()); // clone: each read of the request names the same entities
        Arc::new(compiled)
    }

    /// The split Entities the hops reached, for the join of the same answer to go on
    /// from. They are handed over once.
    pub const fn take_reached(&mut self) -> Option<ReachedEntities> {
        self.reached.take()
    }

    /// What the context sources warned of: the targets they left unanswered, and
    /// the answers reused from a cache.
    #[must_use]
    pub const fn failures(&self) -> &[LinkedResolutionFailure] {
        self.failures.as_slice()
    }
}

impl EntityQueryService {
    /// What the hops of the query `read` runs reach at context sources, its
    /// Entities split as `split` says: nothing for a read that leaves its
    /// filters to the merged entities, or is confined to this broker (clause
    /// 6.3.18 `local`).
    ///
    /// # Errors
    ///
    /// As [`EntityQueryService::source_held_hops`], and the failures of
    /// compiling the query.
    pub async fn source_held_hops_of(&self, target: &ContextTarget, read: LocalRead<'_>, split: SplitEntities) -> Result<SourceHeldHops, EntityError> {
        let follows = read.query.q.as_ref().is_some_and(Filter::contains_linked_hop);
        if !follows || read.filters == CandidateFilters::Deferred || read.query.is_local() || !self.consults_sources(target) {
            return Ok(SourceHeldHops::default());
        }
        let compiled = self.compile_query_cached(read.query, read.context, read.language_targeting).await?;
        self.source_held_hops(target, &compiled, split).await
    }

    /// What the hops of `compiled` reach at context sources from the entities
    /// the branch `target` holds, Entities split as `split` says.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when the hops reach more entities
    /// than one request gathers, and the store's failure when a statement or
    /// the read of the registrations fails.
    pub(crate) async fn source_held_hops(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        split: SplitEntities,
    ) -> Result<SourceHeldHops, EntityError> {
        let Some(q) = compiled.selection.q.as_ref().filter(|q| q.filter().contains_linked_hop()) else {
            return Ok(SourceHeldHops::default());
        };
        if !self.consults_sources(target) {
            return Ok(SourceHeldHops::default());
        }
        let at = match compiled.selection.standing {
            StandingInstant::WhenRead => Utc::now(),
            StandingInstant::At(at) => at,
        };
        let query = StoredQuery { target, compiled };
        let terms = q.reading().terms();
        let JudgedHops { hops, failures, reached } = match split {
            SplitEntities::Complete => self.whole_hops(query, &terms, at).await?,
            SplitEntities::Split => self.split_hops(query, &terms, at).await?,
        };
        let undecided = JudgedTargets::default();
        let q = hops.iter().any(|hop| hop.targets != undecided).then(|| {
            q.reaching(&|term, depth| {
                hops.iter()
                    .find(|hop| hop.depth == depth && hop.term == *term)
                    .map_or_default(|hop| hop.targets.clone()) // clone: the filter owns the entities it names
            })
        });
        Ok(SourceHeldHops { q, failures, reached })
    }
}

/// Whether the type guard of `hop` admits `state`.
pub(crate) fn admitted_by(hop: &Hop, state: &EntityState) -> bool {
    hop.guard_types().is_empty()
        || state
            .types()
            .iter()
            .any(|held| hop.guard_types().iter().any(|guard| guard.as_str() == held.as_str()))
}
