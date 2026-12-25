//! Following the hops of a stored query to the split Entities context sources
//! hold a part of (clauses 4.9, 4.3.6.7 and 4.5.23.1).
//!
//! An entity has one state in the request, from the sources registered for it by
//! any type a Relationship declares of it, so the hops of one depth are followed
//! together: the store lists what each names of the entities it holds, and one
//! request asks for the targets of them all.
//!
//! An entity assembled from its parts is followed from the whole of it, here and
//! not in the store. A Relationship met later may declare it of a further type
//! and lead to a further part. The hops beyond it were then followed from less
//! than the whole, so they are followed again.
//!
//! An assembled entity is judged here alone. A source may hold a newer instance
//! of an Attribute the store holds too, so the part stored here can pass a test
//! the whole Entity fails: the query is told which entities its hops pass over
//! beside those that hold. One no source answered a part of is whole as it is
//! stored, and the store judges it.

use crate::{
    error::EntityError,
    port::{linked_target::LinkedTarget, target_coverage::RegisteredTarget, target_reader::TargetReader},
    query::{
        EntityQueryService,
        covered_targets::StoredQuery,
        partly_listed_hops::{PartlyListedHop, PartlyListedHops},
        pending_step::{PendingStep, named_targets, steps_out},
        reached_entities::ReachedEntities,
        source_held_hops::{JudgedHop, JudgedHops, admitted_by},
        split_listing::{LeadingTo, LeftOut, ListedChain, ListedHop},
    },
};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, identifier::Identifier};
use andromeda_ngsi_ld_query::filter::{
    listed_holders::RegisteredIdentifiers,
    reading::{
        hop::Hop,
        source_held_targets::{JudgedTargets, NamedTargets, SourceHeldTargets, TargetHolders},
        term_reading::TermReading,
    },
};
use andromeda_ngsi_ld_query_evaluation::{q::filter_run::term_holds, queried_entity::linked_entities::TargetDeclaration};
use chrono::{DateTime, Utc};
use indexmap::IndexSet;
use std::{collections::HashSet, mem, slice::from_ref};

/// The hops of a query followed so far.
#[derive(Default)]
struct FollowedHops(Vec<FollowedHop>);

/// The targets one hop lands on that a context source may hold a part of.
struct FollowedHop {
    /// The Relationships crossed to reach them.
    chain: Vec<AttributeIri>,
    /// Those the entities stored here name, which the store has to be told of
    /// once a source answers one.
    named: IndexSet<Identifier>,
    /// Those the assembled entities of the hop before name, or the entities
    /// reached from these, whether or not a source was asked for them. They are
    /// judged here alone.
    named_by_parts: IndexSet<Identifier>,
    /// The targets the store may name beside `named`, `None` where it listed
    /// every one.
    left_out: Option<LeftOut>,
}

impl FollowedHops {
    /// The hop at the end of `chain`.
    fn ending(&self, chain: &[&AttributeIri]) -> Option<&FollowedHop> {
        self.0.iter().find(|hop| hop.chain.iter().eq(chain.iter().copied()))
    }

    /// Those of `chains` to follow next, all of the least depth, none once each is
    /// followed.
    fn next_of<'c, 'q>(&self, chains: &'c IndexSet<Vec<&'q AttributeIri>>) -> Vec<&'c [&'q AttributeIri]> {
        let open = || chains.iter().map(Vec::as_slice).filter(|chain| self.ending(chain).is_none());
        let depth = open().map(<[_]>::len).min();
        open().filter(|chain| Some(chain.len()) == depth).collect()
    }

    /// For each Relationship of `chain` before the last, the entities it names
    /// that `reached` holds assembled.
    fn assembled_along(&self, chain: &[&AttributeIri], reached: &ReachedEntities) -> Vec<Option<SourceHeldTargets>> {
        (1..chain.len()).map(|crossed| self.ending(chain.get(..crossed)?)?.assembled(reached)).collect()
    }

    /// The steps across the last Relationship of `chain` that are followed here,
    /// out of the entities the hop before lands on.
    fn steps_onto(&self, chain: &[&AttributeIri], reached: &ReachedEntities) -> Vec<PendingStep> {
        chain
            .split_last()
            .and_then(|(last, before)| Some((last, self.ending(before)?)))
            .map_or_default(|(last, hop)| hop.steps_on(last, reached))
    }

    /// The hops of `query` that left types out of their listing which lead to auxiliary
    /// sources, `None` where none did.
    fn partly_listed(self, query: StoredQuery<'_>, reached: &ReachedEntities) -> Option<PartlyListedHops> {
        let leads_on = |hop: &&FollowedHop| hop.left_out.as_ref().is_some_and(|left_out| left_out.leading_to == LeadingTo::AuxiliarySources);
        let passed_over: Vec<Vec<Option<SourceHeldTargets>>> = self
            .0
            .iter()
            .filter(leads_on)
            .map(|hop| self.assembled_along(&hop.chain.iter().collect::<Vec<_>>(), reached))
            .collect();
        let hops = self.0.into_iter().filter(|hop| leads_on(&hop)).zip(passed_over);
        let hops = hops.map(|(hop, passed_over)| PartlyListedHop { chain: hop.chain, passed_over });
        PartlyListedHops::of(query.compiled, hops.collect())
    }

    /// Forget the hops past one that lands on an entity of `assembled`: they were
    /// followed from less than the whole of it.
    fn forget_beyond(&mut self, assembled: &HashSet<Identifier>) {
        let landing: Vec<Vec<AttributeIri>> = self
            .0
            .iter()
            .filter(|hop| assembled.iter().any(|id| hop.lands_on(id)))
            .map(|hop| hop.chain.clone()) // clone: the hops are dropped by the chains of others
            .collect();
        self.0
            .retain(|hop| !landing.iter().any(|before| hop.chain.len() > before.len() && hop.chain.starts_with(before)));
    }
}

impl FollowedHop {
    /// The hop at the end of `chain` that names what `listed` holds.
    fn listed(chain: &[&AttributeIri], listed: ListedHop) -> FollowedHop {
        FollowedHop {
            chain: chain.iter().map(|relationship| (*relationship).clone()).collect(), // clone: the hop is kept past the borrow of the filter
            named: listed.named.into_iter().collect(),
            named_by_parts: IndexSet::new(),
            left_out: listed.left_out,
        }
    }

    /// Whether the hop is known to land on `id`.
    fn lands_on(&self, id: &Identifier) -> bool {
        self.named.contains(id) || self.named_by_parts.contains(id)
    }

    /// The targets a context source answered a part of among those the store
    /// names, with who holds each.
    fn answered<'r>(&'r self, reached: &'r ReachedEntities) -> impl Iterator<Item = (&'r EntityState, TargetHolders)> {
        reached.answered(&self.named)
    }

    /// The targets assembled in `reached` from a part the store holds and those
    /// of context sources, `None` for none.
    fn assembled(&self, reached: &ReachedEntities) -> Option<SourceHeldTargets> {
        SourceHeldTargets::new(
            self.answered(reached)
                .filter(|(_, holders)| *holders == TargetHolders::StoreAndSources)
                .map(|(state, _)| state.id().clone()), // clone: the filter outlives the fetched states
        )
    }

    /// The steps out of the entities the hop lands on that are followed here,
    /// across `relationship`: those assembled, and those they lead to.
    fn steps_on(&self, relationship: &AttributeIri, reached: &ReachedEntities) -> Vec<PendingStep> {
        let answered = self.answered(reached).map(|(state, _)| state.id());
        let followed: IndexSet<&Identifier> = answered.chain(&self.named_by_parts).collect();
        followed
            .into_iter()
            .filter_map(|id| reached.linked().reached(id, TargetDeclaration::Internal))
            .flat_map(|state| steps_out(state, from_ref(relationship), 0, 0))
            .collect()
    }

    /// The verdict on the targets assembled in `reached` that `hop`, one landing on
    /// them, lands on: those its type guard admits and `beyond`, the rest of its
    /// term, holds for.
    fn judged(&self, hop: &Hop, beyond: &TermReading, reached: &ReachedEntities) -> JudgedTargets {
        // Each hop beyond was followed from the assembled entities too.
        let holds = |state: &EntityState| admitted_by(hop, state) && term_holds(beyond, state, reached.linked());
        let holding = |held_by: TargetHolders| {
            let states = self.answered(reached).filter(|(state, holders)| *holders == held_by && holds(state));
            SourceHeldTargets::new(states.map(|(state, _)| state.id().clone())).map(|targets| NamedTargets::new(targets, held_by)) // clone: the filter outlives the fetched states
        };
        JudgedTargets {
            assembled: self.assembled(reached),
            holding: [TargetHolders::Sources, TargetHolders::StoreAndSources]
                .into_iter()
                .filter_map(holding)
                .collect(),
        }
    }

    /// Those of `assembled` the hop may name beside those it is known to, or by a further
    /// type: they were left out by the types they are stored with, or are stored nowhere
    /// here, so that a Relationship alone says their type.
    fn unlisted_among(&self, assembled: &HashSet<Identifier>, reached: &ReachedEntities) -> Vec<Identifier> {
        let Some(left_out) = &self.left_out else {
            return Vec::new();
        };
        let may_be_left_out = |id: &&Identifier| match left_out.leading_to {
            LeadingTo::Nobody => !self.named.contains(*id),
            LeadingTo::AuxiliarySources => true,
        };
        let unlisted = left_out.but_for.unidentified(assembled.iter().filter(may_be_left_out));
        let (stored, unheld): (Vec<&Identifier>, Vec<&Identifier>) = unlisted.into_iter().partition(|id| reached.stored_types(id).is_some());
        // One stored here is listed by a type an auxiliary source is registered for too.
        let of_types_left_out = |id: &&Identifier| {
            let types = reached.stored_types(id).unwrap_or_default();
            !self.named.contains(*id) && types.iter().all(|held| left_out.unsupplemented.contains(held))
        };
        let stored = left_out.but_for_stored.unidentified(stored.into_iter().filter(of_types_left_out));
        unheld.into_iter().chain(stored).cloned().collect() // clone: the listing is awaited past the borrow
    }
}

impl EntityQueryService {
    /// The verdict on the targets a context source holds a part of that each hop of
    /// `terms`, the terms of the `q` of `query`, lands on, as they stand at `at`.
    ///
    /// Each distinct chain of Relationships costs one statement, the chains of one
    /// depth share the pages of a query of the sources, and one more statement
    /// reads the parts stored here of the targets a source is registered for and of
    /// those an assembled entity names.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when a source is registered for more
    /// of the entities the hops reach than one request gathers, and the store's
    /// failure when a statement or the read of the registrations fails.
    pub(crate) async fn split_hops(&self, query: StoredQuery<'_>, terms: &[&TermReading], at: DateTime<Utc>) -> Result<JudgedHops, EntityError> {
        let mut reached = ReachedEntities::new(at);
        let followed = self.followed_hops(query, terms, &mut reached).await?;
        let mut hops = Vec::new();
        for term in terms {
            for (depth, hop) in term.hops().iter().enumerate() {
                hops.extend(followed.ending(&term.crossed(depth)).map(|landing| JudgedHop {
                    term: (*term).clone(), // clone: the reading is rewritten while it is borrowed
                    depth,
                    targets: landing.judged(hop, &term.beyond(depth), &reached),
                }));
            }
        }
        reached.keep_partly_listed(followed.partly_listed(query, &reached));
        Ok(JudgedHops {
            hops,
            failures: reached.take_failures(),
            reached: Some(reached),
        })
    }

    /// Follow every hop of `terms`, the terms of the `q` of `query`, into
    /// `reached`.
    ///
    /// # Errors
    ///
    /// As [`EntityQueryService::split_hops`].
    async fn followed_hops(&self, query: StoredQuery<'_>, terms: &[&TermReading], reached: &mut ReachedEntities) -> Result<FollowedHops, EntityError> {
        let chains: IndexSet<Vec<&AttributeIri>> = terms.iter().flat_map(|term| (0..term.hops().len()).map(|depth| term.crossed(depth))).collect();
        let mut followed = FollowedHops::default();
        loop {
            let round = followed.next_of(&chains);
            if round.is_empty() {
                return Ok(followed);
            }
            self.follow_round(query, &round, &mut followed, reached).await?;
        }
    }

    /// Follow the hops at the ends of the chains `round` together: list what the
    /// store names of each, add what the entities assembled before name, and ask
    /// for what was not asked for yet.
    async fn follow_round(
        &self,
        query: StoredQuery<'_>,
        round: &[&[&AttributeIri]],
        followed: &mut FollowedHops,
        reached: &mut ReachedEntities,
    ) -> Result<(), EntityError> {
        let mut hops: Vec<FollowedHop> = Vec::with_capacity(round.len());
        let mut targets: Vec<RegisteredTarget> = Vec::new();
        for chain in round {
            // The entities assembled before are judged here, so the hop has to be
            // known to name them.
            let left_out = LeftOut {
                but_for: RegisteredIdentifiers {
                    ids: reached.answered_ids().cloned().collect(), // clone: the listing goes on past the borrow of what is reached
                    patterns: Vec::new(),
                },
                ..LeftOut::default()
            };
            let mut listed = self.listed_hop(query, chain, left_out, followed, reached).await?;
            targets.append(&mut listed.registered);
            hops.push(FollowedHop::listed(chain, listed));
        }
        let steps: Vec<Vec<PendingStep>> = round.iter().map(|chain| followed.steps_onto(chain, reached)).collect();
        let stored = targets.iter().map(|registered| &registered.target);
        let stored = stored
            .filter(|target| target.holders == TargetHolders::StoreAndSources)
            .map(|target| &target.id);
        self.read_stored(query.target, stored.chain(steps.iter().flatten().map(PendingStep::id)), reached)
            .await?;
        for (hop, steps) in hops.iter_mut().zip(&steps) {
            // One the store holds nothing of is reached through an `objectType`
            // alone (clause 4.5.23.1).
            let lands = |step: &&PendingStep| step.declaration() == TargetDeclaration::Internal || reached.stored_types(step.id()).is_some();
            let landing = steps.iter().filter(lands);
            hop.named_by_parts.extend(landing.map(|step| step.id().clone())); // clone: the hop outlives the steps
        }
        let steps: Vec<PendingStep> = steps.into_iter().flatten().collect();
        if !steps.is_empty() {
            let named = named_targets(steps.iter().map(PendingStep::target), |id| reached.stored_types(id));
            targets.extend(self.registered_targets(named).await?);
        }
        followed.0.extend(hops);
        loop {
            let assembled = self.ask_sources(mem::take(&mut targets), reached, TargetReader::Filter).await?;
            targets = self.name_left_out(query, &assembled, followed, reached).await?;
            followed.forget_beyond(&assembled);
            if targets.is_empty() {
                return Ok(());
            }
        }
    }

    /// Complete the hops `followed` that were listed in part with the entities of
    /// `assembled` they name: one was left out by a type no source can be asked for it
    /// by, and another Relationship has declared it of a further one. The other can be of
    /// the same hop, which then names it without the type left out. Answers those a
    /// source is registered for by what such a hop declares them of: an auxiliary one
    /// adds to an entity once it exists (clause 4.3.6.2).
    async fn name_left_out(
        &self,
        query: StoredQuery<'_>,
        assembled: &HashSet<Identifier>,
        followed: &mut FollowedHops,
        reached: &ReachedEntities,
    ) -> Result<Vec<RegisteredTarget>, EntityError> {
        let mut found: Vec<Vec<LinkedTarget>> = Vec::with_capacity(followed.0.len());
        for hop in &followed.0 {
            let unlisted = hop.unlisted_among(assembled, reached);
            found.push(if unlisted.is_empty() {
                Vec::new()
            } else {
                let chain: Vec<&AttributeIri> = hop.chain.iter().collect();
                let passed_over = followed.assembled_along(&chain, reached);
                let passed_over: Vec<Option<&SourceHeldTargets>> = passed_over.iter().map(Option::as_ref).collect();
                let listed = ListedChain {
                    chain: &chain,
                    passed_over: &passed_over,
                };
                self.identified_targets(query, listed, &unlisted).await?
            });
        }
        for (hop, targets) in followed.0.iter_mut().zip(&found) {
            hop.named.extend(targets.iter().map(|target| target.id.clone())); // clone: the target is handed to the sources
        }
        self.registered_targets(found.concat()).await
    }

    /// The targets the store lists of the hop at the end of `chain`, but for
    /// those of `left_out`, reached through none of the entities assembled at the
    /// hops `followed` before it.
    async fn listed_hop(
        &self,
        query: StoredQuery<'_>,
        chain: &[&AttributeIri],
        left_out: LeftOut,
        followed: &FollowedHops,
        reached: &ReachedEntities,
    ) -> Result<ListedHop, EntityError> {
        let assembled = followed.assembled_along(chain, reached);
        let passed_over: Vec<Option<&SourceHeldTargets>> = assembled.iter().map(Option::as_ref).collect();
        let listed = ListedChain {
            chain,
            passed_over: &passed_over,
        };
        self.listed_split_targets(query, listed, left_out).await
    }
}
