//! The split linked Entities the hops of a filter have reached, each assembled
//! from the parts of its holders (clauses 4.3.6.7, 4.5.23.1 and 5.7.2.4).
//!
//! A source may hold a further part of any Entity, and the filter is "applied on
//! the aggregated Entities" (clause 5.7.2.4): the part stored here and those of
//! the sources are merged by clause 4.5.5 as the parts of an Entity a query
//! answers are.
//!
//! An Entity has one state in a request, whichever Relationships name it and at
//! whichever levels. A source is registered for it by a type (clause 5.12), and
//! its types are the ones it is stored with and every `objectType` a Relationship
//! crossed declares of it. When it gains one a source is registered for it by, the
//! sources that type leads to are asked, and it is assembled anew from every part
//! answered so far: what a source answered before stands, whether or not it could
//! answer again. The hops that land on it go on from the whole of it. The types
//! only grow, so this ends.
//!
//! One the store holds a part of stays reachable through any Relationship once
//! it is assembled, since it is "a locally stored Entity" (clause 4.5.23.1).

use crate::{
    error::EntityError,
    port::{
        retrieved_entity::RetrievedEntity,
        split_target::{AnsweredBy, SplitTarget, TargetAnswers},
        target_coverage::RegisteredTarget,
    },
    query::{
        EntityQueryService,
        entity_versions::held_version,
        known_targets::{DueTarget, KnownTargets},
        linked_filter_states::{standing, unread_among},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::outcome::ForwardedEntities;
use andromeda_ngsi_ld_entity::{entity_state::EntityState, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;
use andromeda_ngsi_ld_query::filter::reading::source_held_targets::TargetHolders;
use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::TargetDeclaration;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// The linked Entities the hops of a filter have reached so far.
#[derive(Debug)]
pub struct ReachedEntities {
    /// The instant they stand at.
    at: DateTime<Utc>,
    /// The state of each, whole.
    linked: LinkedStates,
    /// The part the store holds of each.
    stored: HashMap<Identifier, RetrievedEntity>,
    /// The parts the context sources answered of each, in the order they came.
    answered: HashMap<Identifier, Vec<AnsweredPart>>,
    /// Those the context sources were asked for.
    known: KnownTargets,
    /// What the context sources left unanswered: the hops reach nothing
    /// through it.
    failures: Vec<LinkedResolutionFailure>,
}

/// The part of an Entity one context source answered.
#[derive(Debug)]
struct AnsweredPart {
    /// Whose request it answered.
    by: AnsweredBy,
    /// The mode it is merged by.
    mode: ForwardingMode,
    /// The part.
    state: ReceivedState,
}

impl AnsweredPart {
    /// The part as an answer to merge.
    fn to_answer(&self) -> ForwardedEntities {
        ForwardedEntities {
            registration_id: Some(self.by.registration.clone()), // clone: the merge orders the parts by who answered them
            mode: self.mode,
            information: Arc::clone(&self.by.information),
            entities: vec![self.state.clone()], // clone: a further answer is merged with this part again
            warnings: Vec::new(),
            linked_map: None,
        }
    }
}

impl ReachedEntities {
    /// None yet, to be read as they stand at `at`.
    pub(crate) fn new(at: DateTime<Utc>) -> ReachedEntities {
        ReachedEntities {
            at,
            linked: LinkedStates::new(),
            stored: HashMap::new(),
            answered: HashMap::new(),
            known: KnownTargets::default(),
            failures: Vec::new(),
        }
    }

    /// The states the hops read.
    pub(crate) const fn linked(&self) -> &LinkedStates {
        &self.linked
    }

    /// What the context sources left unanswered.
    #[must_use]
    pub const fn failures(&self) -> &[LinkedResolutionFailure] {
        self.failures.as_slice()
    }

    /// What the context sources left unanswered, taken out of the rest.
    pub(crate) fn into_failures(self) -> Vec<LinkedResolutionFailure> {
        self.failures
    }

    /// The types the store holds `id` of, `None` for an Entity it does not hold.
    pub(crate) fn stored_types(&self, id: &Identifier) -> Option<&[EntityTypeName]> {
        self.stored.get(id).map(|held| held.state.types().as_slice())
    }

    /// Who holds `id`, taken as held by a context source.
    fn holders_of(&self, id: &Identifier) -> TargetHolders {
        if self.stored.contains_key(id) {
            TargetHolders::StoreAndSources
        } else {
            TargetHolders::Sources
        }
    }

    /// Those of `named` a context source answered a part of, whole, with who holds
    /// each.
    pub(crate) fn answered<'r>(&'r self, named: impl IntoIterator<Item = &'r Identifier>) -> impl Iterator<Item = (&'r EntityState, TargetHolders)> {
        let answered = named.into_iter().filter(|id| self.answered.contains_key(*id));
        answered.filter_map(|id| Some((self.linked.reached(id, TargetDeclaration::Internal)?, self.holders_of(id))))
    }

    /// The Entities a context source answered a part of.
    pub(crate) fn answered_ids(&self) -> impl Iterator<Item = &Identifier> {
        self.answered.keys()
    }

    /// Hold the part of an Entity the store holds, as it stands.
    ///
    /// Clause 4.22: an Entity past its `expiresAt` is invalid, so no hop lands
    /// on it, and its part is no part of the Entity the sources hold.
    fn hold_stored(&mut self, retrieved: RetrievedEntity) {
        if retrieved.state.expired_at(self.at) {
            return;
        }
        let state = standing(retrieved.state, self.at);
        let part = RetrievedEntity {
            state: Arc::clone(&state),
            sys_attrs: retrieved.sys_attrs,
        };
        self.stored.insert(state.id().clone(), part); // clone: the map keys the state by the identifier it also keeps
        self.linked.insert(state);
    }

    /// `due`, targets to ask the sources for, with who holds a part of each.
    fn asked_for(&self, due: Vec<DueTarget>) -> Vec<SplitTarget> {
        let with_holders = |DueTarget { id, types, gained }: DueTarget| SplitTarget {
            holders: self.holders_of(&id),
            answered: self
                .answered
                .get(&id)
                .map_or_default(|parts| parts.iter().map(|part| part.by.clone()).collect()), // clone: the part keeps who answered it
            id,
            types,
            gained,
        };
        due.into_iter().map(with_holders).collect()
    }

    /// Hold the parts `answers` holds beside those answered before, and answer the
    /// Entities that are now assembled for the first time or stand otherwise than
    /// before. One assembled for the first time is followed from here on and not by
    /// the store, also where it stands as it is stored.
    ///
    /// Clause 5.7.2.4 discards an Entity whose `expiresAt` has passed from an
    /// answer before the merge, and clause 4.5.5.3 an instance whose own has, so
    /// neither takes the place of what stands.
    fn hold_answers(&mut self, answers: Vec<ForwardedEntities>) -> HashSet<Identifier> {
        let mut again: IndexMap<Identifier, Assembled> = IndexMap::new();
        for answer in answers {
            // An entry no registration leads to holds no Entity.
            let Some(registration) = answer.registration_id else {
                continue;
            };
            let by = AnsweredBy {
                registration,
                information: answer.information,
            };
            for mut state in answer.entities {
                if state.state.expired_at(self.at) {
                    continue;
                }
                state.state.remove_expired_instances(self.at);
                let id = state.state.id().clone(); // clone: the map keys the parts by the identifier they also keep
                let parts = self.answered.entry(id.clone()).or_default(); // clone: the entity is assembled once every part of it is held
                again.entry(id).or_insert(if parts.is_empty() { Assembled::Anew } else { Assembled::AsBefore });
                parts.push(AnsweredPart {
                    by: by.clone(), // clone: each part remembers who answered it
                    mode: answer.mode,
                    state,
                });
            }
        }
        again
            .into_iter()
            .filter_map(|(id, before)| (self.assemble(&id, before) == Assembled::Anew).then_some(id))
            .collect()
    }

    /// Assemble `id` from the part stored here and every part answered of it, and
    /// answer `before`, or that it stands otherwise than before.
    fn assemble(&mut self, id: &Identifier, before: Assembled) -> Assembled {
        let parts = self
            .answered
            .get(id)
            .map_or_default(|parts| parts.iter().map(AnsweredPart::to_answer).collect());
        let stored: Vec<ReceivedState> = self.stored.get(id).cloned().map(held_version).into_iter().collect(); // clone: a further answer is merged with the stored part again
        let mut assembled = before;
        for whole in EntityQueryService::merge_with_forwarded(stored, parts) {
            if self.linked.reached(id, TargetDeclaration::Internal) != Some(&whole.state) {
                assembled = Assembled::Anew;
            }
            match self.holders_of(id) {
                TargetHolders::StoreAndSources => self.linked.insert(Arc::new(whole.state)),
                TargetHolders::Sources => self.linked.insert_from_source(Arc::new(whole.state)),
            }
        }
        assembled
    }
}

/// What assembling an Entity from the parts answered of it came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Assembled {
    /// It was not assembled before, or stands otherwise.
    Anew,
    /// It stands as before.
    AsBefore,
}

impl EntityQueryService {
    /// Read the parts the store holds of those `ids` names in the branch `target`
    /// that `reached` does not hold yet, in one read, none for no identifier.
    ///
    /// # Errors
    ///
    /// Returns the store's [`EntityError`] when they cannot be read.
    pub(crate) async fn read_stored(
        &self,
        target: &ContextTarget,
        ids: impl IntoIterator<Item = &Identifier>,
        reached: &mut ReachedEntities,
    ) -> Result<(), EntityError> {
        let unread = unread_among(ids.into_iter(), &reached.linked);
        if !unread.is_empty() {
            for (_, retrieved) in self.retrieved_entities.get_batch(target, &unread).await? {
                reached.hold_stored(retrieved);
            }
        }
        Ok(())
    }

    /// Ask the context sources for their parts of those of `targets` that gained a
    /// type since they were asked for, and hold what they answered in `reached`.
    /// Answers the Entities a hop that read them before has to read again: those
    /// assembled for the first time and those that stand otherwise than before.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when the targets asked for are more
    /// than one request gathers or the sources answer more, and the store's
    /// failure when the registrations cannot be read.
    pub(crate) async fn ask_sources(&self, targets: Vec<RegisteredTarget>, reached: &mut ReachedEntities) -> Result<HashSet<Identifier>, EntityError> {
        let due = reached.known.admit(targets);
        let Some(remote) = self.remote_linked.as_ref().filter(|_| !due.is_empty()) else {
            return Ok(HashSet::new());
        };
        self.target_limit().admit(reached.known.asked())?;
        let TargetAnswers { answers, failures } = remote.fetch_parts(&reached.asked_for(due)).await?;
        reached.failures.extend(failures);
        Ok(reached.hold_answers(answers))
    }
}
