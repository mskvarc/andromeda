//! The entities context sources hold that the hops of a stored query reach
//! (clauses 4.9 and 4.5.23.1).
//!
//! The store compiles a `rel{…}` hop to a read of the entities it holds. A
//! Relationship annotated with an `objectType` may name one it does not hold,
//! which clause 4.5.23.1 makes retrievable all the same. Those targets are
//! listed and fetched before the query runs, what the filter asks past the hop
//! is judged on them in memory, and the query is handed the ones that hold.
//! The store then selects, counts, orders and pages the entities of both kinds
//! in one statement.
//!
//! A filter that follows no Relationship and a tenant without a registered
//! context source are answered before anything is read.

use crate::{
    error::EntityError,
    query::{
        EntityQueryService,
        asked_targets::AskedTargets,
        linked_filter_states::{GatheredStates, standing},
        local_read::LocalRead,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, identifier::Identifier};
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    entity::compiled::CompiledEntityQuery,
    filter::{
        Filter,
        compiled_filter::CompiledFilter,
        reading::{hop::Hop, source_held_targets::SourceHeldTargets, term_reading::TermReading},
    },
    standing_instant::StandingInstant,
};
use andromeda_ngsi_ld_query_evaluation::q::filter_run::term_holds;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use chrono::{DateTime, Utc};
use std::{collections::HashMap, sync::Arc};

/// What the hops of a query reach at context sources.
#[derive(Debug, Default)]
pub struct SourceHeldHops {
    /// The filter naming the entities that hold, `None` when no entity of a
    /// source does and the query runs as it is.
    q: Option<CompiledFilter>,
    /// What the context sources left unanswered: the hops reach nothing
    /// through it.
    failures: Vec<LinkedResolutionFailure>,
}

/// The targets every hop of a query was found to name, fetched.
#[derive(Default)]
struct FetchedTargets {
    /// Those the context sources were asked for.
    asked: AskedTargets,
    /// Those a source holds, as they stand.
    held: HashMap<Identifier, Arc<EntityState>>,
}

/// The targets of one hop, fetched.
struct FetchedHop {
    /// The Relationships crossed to reach them.
    chain: Vec<AttributeIri>,
    /// Those a context source holds, as they stand.
    states: Vec<Arc<EntityState>>,
}

/// The targets one hop of one term holds for past it.
struct HoldingTargets {
    /// The term.
    term: TermReading,
    /// The depth of the hop, counted from zero.
    depth: usize,
    /// The targets.
    targets: SourceHeldTargets,
}

impl SourceHeldHops {
    /// `compiled` with its filter also naming the entities found.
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

    /// What the context sources left unanswered.
    #[must_use]
    pub const fn failures(&self) -> &[LinkedResolutionFailure] {
        self.failures.as_slice()
    }
}

impl EntityQueryService {
    /// What the hops of the query `read` runs reach at context sources: nothing
    /// for a read that leaves its filters to the merged entities, or is confined
    /// to this broker (clause 6.3.18 `local`).
    ///
    /// # Errors
    ///
    /// As [`EntityQueryService::source_held_hops`], and the failures of
    /// compiling the query.
    pub async fn source_held_hops_of(&self, target: &ContextTarget, read: LocalRead<'_>) -> Result<SourceHeldHops, EntityError> {
        let follows = read.query.q.as_ref().is_some_and(Filter::contains_linked_hop);
        if !follows || read.filters == CandidateFilters::Deferred || read.query.is_local() || !self.consults_sources(target) {
            return Ok(SourceHeldHops::default());
        }
        let compiled = self.compile_query_cached(read.query, read.context, read.language_targeting).await?;
        self.source_held_hops(target, &compiled).await
    }

    /// What the hops of `compiled` reach at context sources from the entities
    /// the branch `target` holds.
    ///
    /// Each distinct chain of Relationships costs one statement, which lists
    /// the annotated targets the store does not hold, and the pages of a query
    /// for them. A term past a further hop is judged with the entities that hop
    /// reaches, from the store or from the sources.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when the hops reach more entities
    /// than one request gathers, and the store's failure when a statement or
    /// the read of the registrations fails.
    pub(crate) async fn source_held_hops(&self, target: &ContextTarget, compiled: &CompiledEntityQuery) -> Result<SourceHeldHops, EntityError> {
        let Some(q) = compiled.selection.q.as_ref().filter(|q| q.filter().contains_linked_hop()) else {
            return Ok(SourceHeldHops::default());
        };
        if !self.consults_sources(target) {
            return Ok(SourceHeldHops::default());
        }
        let now = match compiled.selection.standing {
            StandingInstant::WhenRead => Utc::now(),
            StandingInstant::At(at) => at,
        };
        let mut failures = Vec::new();
        let mut targets = FetchedTargets::default();
        let mut fetched: Vec<FetchedHop> = Vec::new();
        let mut holding: Vec<HoldingTargets> = Vec::new();
        for term in q.reading().terms() {
            for (depth, hop) in term.hops().iter().enumerate() {
                let chain = term.crossed(depth);
                let known = fetched.iter().position(|known| known.chain.iter().eq(chain.iter().copied()));
                let position = if let Some(position) = known {
                    position
                } else {
                    let (hop, left_out) = self.fetch_hop(target, compiled, &chain, &mut targets, now).await?;
                    failures.extend(left_out);
                    fetched.push(hop);
                    fetched.len() - 1
                };
                let states = fetched.get(position).map_or(&[][..], |hop| hop.states.as_slice());
                let (held, left_out) = self.holding_past(target, term, (depth, hop), states, now).await?;
                failures.extend(left_out);
                holding.extend(held.map(|targets| HoldingTargets {
                    term: term.clone(), // clone: the reading is rewritten while it is borrowed
                    depth,
                    targets,
                }));
            }
        }
        let q = (!holding.is_empty()).then(|| {
            q.reaching(&|term, depth| {
                holding
                    .iter()
                    .find(|held| held.depth == depth && held.term == *term)
                    .map(|held| held.targets.clone()) // clone: the filter owns the entities it names
            })
        });
        Ok(SourceHeldHops { q, failures })
    }

    /// List the targets the last Relationship of `chain` names that a context
    /// source may hold and the store does not, and fetch those not yet in
    /// `fetched`.
    async fn fetch_hop(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        chain: &[&AttributeIri],
        fetched: &mut FetchedTargets,
        now: DateTime<Utc>,
    ) -> Result<(FetchedHop, Vec<LinkedResolutionFailure>), EntityError> {
        let targets = self.listed_targets(target, compiled, chain).await?;
        let named: Vec<Identifier> = targets.iter().map(|target| target.id.clone()).collect(); // clone: the targets are handed to the sources
        let unasked = fetched.asked.admit(targets);
        let resolved = self.fetch_targets(&unasked, fetched.asked.len()).await?;
        for received in resolved.entities {
            if !received.state.expired_at(now) {
                let state = standing(Arc::new(received.state), now);
                fetched.held.insert(state.id().clone(), state); // clone: the map keys the state by the identifier it also keeps
            }
        }
        let hop = FetchedHop {
            chain: chain.iter().map(|relationship| (*relationship).clone()).collect(),
            states: named.iter().filter_map(|id| fetched.held.get(id)).map(Arc::clone).collect(),
        };
        Ok((hop, resolved.failures))
    }

    /// The entities among `states`, which the hop of `term` at `depth` lands
    /// on, that its type guard admits and the rest of the term holds for.
    async fn holding_past(
        &self,
        target: &ContextTarget,
        term: &TermReading,
        (depth, hop): (usize, &Hop),
        states: &[Arc<EntityState>],
        now: DateTime<Utc>,
    ) -> Result<(Option<SourceHeldTargets>, Vec<LinkedResolutionFailure>), EntityError> {
        let admitted: Vec<&EntityState> = states.iter().map(Arc::as_ref).filter(|state| admitted_by(hop, state)).collect();
        if admitted.is_empty() {
            return Ok((None, Vec::new()));
        }
        let beyond = term.beyond(depth);
        let GatheredStates { linked, failures } = match beyond.hops().len().checked_sub(1) {
            None => GatheredStates::default(),
            Some(deepest) => {
                let chain = beyond.crossed(deepest).into_iter().cloned().collect(); // clone: the gathering owns the chain it follows
                self.distributed_linked_states(target, &admitted, vec![chain], now).await?
            }
        };
        let holding = admitted.into_iter().filter(|state| term_holds(&beyond, *state, &linked));
        Ok((SourceHeldTargets::new(holding.map(|state| state.id().clone())), failures)) // clone: the filter outlives the fetched states
    }
}

/// Whether the type guard of `hop` admits `state`.
fn admitted_by(hop: &Hop, state: &EntityState) -> bool {
    hop.guard_types().is_empty()
        || state
            .types()
            .iter()
            .any(|held| hop.guard_types().iter().any(|guard| guard.as_str() == held.as_str()))
}
