//! Following the hops of a stored query to the whole Entities context sources
//! hold (clauses 4.9 and 4.5.23.1).
//!
//! An Entity is whole where it is held, so only what the store does not hold is
//! asked for, by the types the Relationships crossed so far declare of it. A hop
//! lands on what the sources had answered by the time it was followed, and every
//! term crossing it reads that: a source asked for an Entity by the type of a
//! later Relationship may answer another holder's version of it, which is no part
//! of the one an earlier hop landed on.

use crate::{
    error::EntityError,
    query::{
        EntityQueryService,
        asked_targets::AskedTargets,
        covered_targets::StoredQuery,
        linked_filter_states::{GatheredStates, standing},
        source_held_hops::{JudgedHop, JudgedHops, admitted_by},
    },
};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, identifier::Identifier};
use andromeda_ngsi_ld_query::filter::reading::{
    hop::Hop,
    source_held_targets::{JudgedTargets, NamedTargets, SourceHeldTargets, TargetHolders},
    term_reading::TermReading,
};
use andromeda_ngsi_ld_query_evaluation::q::filter_run::term_holds;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use chrono::{DateTime, Utc};
use std::{collections::HashMap, sync::Arc};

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
    /// Those a context source holds, as they stood when the hop was followed.
    states: Vec<Arc<EntityState>>,
}

impl EntityQueryService {
    /// The verdict on the targets at context sources that each hop of `terms`, the
    /// terms of the `q` of `query`, lands on, as they stand at `at`.
    ///
    /// Each distinct chain of Relationships costs one statement, which lists the
    /// annotated targets the store does not hold, and the pages of a query for
    /// them. A term past a further hop is judged with the entities that hop
    /// reaches, from the store or from the sources.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when the hops reach more entities
    /// than one request gathers, and the store's failure when a statement or the
    /// read of the registrations fails.
    pub(crate) async fn whole_hops(&self, query: StoredQuery<'_>, terms: &[&TermReading], at: DateTime<Utc>) -> Result<JudgedHops, EntityError> {
        let mut targets = FetchedTargets::default();
        let mut fetched: Vec<FetchedHop> = Vec::new();
        let mut judged = JudgedHops::default();
        for term in terms {
            for (depth, hop) in term.hops().iter().enumerate() {
                let chain = term.crossed(depth);
                let known = fetched.iter().position(|known| known.chain.iter().eq(chain.iter().copied()));
                let position = if let Some(position) = known {
                    position
                } else {
                    let (hop, left_out) = self.fetch_hop(query, &chain, &mut targets, at).await?;
                    judged.failures.extend(left_out);
                    fetched.push(hop);
                    fetched.len() - 1
                };
                let states = fetched.get(position).map_or(&[][..], |hop| hop.states.as_slice());
                let (held, left_out) = self.holding_past(query, term, (depth, hop), states, at).await?;
                judged.failures.extend(left_out);
                judged.hops.extend(held.map(|targets| JudgedHop {
                    term: (*term).clone(), // clone: the reading is rewritten while it is borrowed
                    depth,
                    targets: JudgedTargets {
                        assembled: None,
                        holding: vec![NamedTargets::new(targets, TargetHolders::Sources)],
                    },
                }));
            }
        }
        Ok(judged)
    }

    /// List the targets the last Relationship of `chain` names that a context
    /// source may hold and the store does not, and fetch those not yet in
    /// `fetched`.
    async fn fetch_hop(
        &self,
        query: StoredQuery<'_>,
        chain: &[&AttributeIri],
        fetched: &mut FetchedTargets,
        at: DateTime<Utc>,
    ) -> Result<(FetchedHop, Vec<LinkedResolutionFailure>), EntityError> {
        let targets = self.listed_targets(query, chain).await?;
        let named: Vec<Identifier> = targets.iter().map(|target| target.id.clone()).collect(); // clone: the targets are handed to the sources
        let unasked = fetched.asked.admit(targets);
        let resolved = self.fetch_targets(&unasked, fetched.asked.len()).await?;
        for received in resolved.entities {
            if !received.state.expired_at(at) {
                let state = standing(Arc::new(received.state), at);
                fetched.held.insert(state.id().clone(), state); // clone: the map keys the state by the identifier it also keeps
            }
        }
        let hop = FetchedHop {
            chain: chain.iter().map(|relationship| (*relationship).clone()).collect(), // clone: the hop is kept past the borrow of the filter
            states: named.iter().filter_map(|id| fetched.held.get(id)).map(Arc::clone).collect(),
        };
        Ok((hop, resolved.failures))
    }

    /// The entities among `states`, which the hop of `term` at `depth` lands
    /// on, that its type guard admits and the rest of the term holds for.
    async fn holding_past(
        &self,
        query: StoredQuery<'_>,
        term: &TermReading,
        (depth, hop): (usize, &Hop),
        states: &[Arc<EntityState>],
        at: DateTime<Utc>,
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
                self.distributed_linked_states(query.target, &admitted, vec![chain], at).await?
            }
        };
        let holding = admitted.into_iter().filter(|state| term_holds(&beyond, *state, &linked));
        Ok((SourceHeldTargets::new(holding.map(|state| state.id().clone())), failures)) // clone: the filter outlives the fetched states
    }
}
