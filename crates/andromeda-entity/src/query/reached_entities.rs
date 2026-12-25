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
//! sources that type leads to are asked, but for those that answered by it already, and
//! it is assembled anew from every part answered so far. What a source answered before
//! stands, whether or not it could answer again. The hops that land on it go on from the
//! whole of it. The types only grow, so this ends.
//!
//! One the store holds a part of stays reachable through any Relationship once
//! it is assembled, since it is "a locally stored Entity" (clause 4.5.23.1).
//!
//! A filter and the join of one answer read the same Entities, so the join goes on
//! from what the filter reached: it shows the state the filter was decided on, and
//! asks no source again, one that did not answer included. A Relationship the join
//! crosses can still declare one of a further type. The Entity then gains a part as it
//! would within the filter. The verdict of the filter stands, which was given on the
//! types its own Relationships declare.

use crate::{
    error::EntityError,
    port::{
        asked_part::AskedPart,
        retrieved_entity::RetrievedEntity,
        split_target::TargetAnswers,
        target_coverage::RegisteredTarget,
        target_reader::TargetReader,
    },
    query::{
        EntityQueryService,
        entity_versions::{held_version, stored_system_times},
        known_targets::{AdmittedTargets, KnownTargets},
        linked_filter_states::{standing, unread_among},
        partly_listed_hops::PartlyListedHops,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::{entity_state::EntityState, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
use andromeda_ngsi_ld_query::filter::reading::source_held_targets::TargetHolders;
use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::TargetDeclaration;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use chrono::{DateTime, Utc};
use indexmap::IndexSet;
use std::{
    collections::{HashMap, HashSet},
    mem,
    sync::Arc,
};

/// The linked Entities the hops of a filter, and then a join, have reached so far.
#[derive(Debug)]
pub struct ReachedEntities {
    /// The instant they stand at.
    at: DateTime<Utc>,
    /// The state of each, whole.
    linked: LinkedStates,
    /// The part the store holds of each.
    stored: HashMap<Identifier, RetrievedEntity>,
    /// The entity-level clause 4.8 system times of each a context source answered a
    /// part of, as the merge of its parts leaves them.
    merged_times: HashMap<Identifier, EntitySystemTimes>,
    /// Those the context sources were asked for, with what they answered.
    known: KnownTargets,
    /// What the context sources left unanswered: the hops reach nothing
    /// through it.
    failures: Vec<LinkedResolutionFailure>,
    /// The hops of the filter that left out types a join has to know, `None` where none
    /// did.
    partly_listed: Option<PartlyListedHops>,
}

impl ReachedEntities {
    /// None yet, to be read as they stand at `at`.
    pub(crate) fn new(at: DateTime<Utc>) -> ReachedEntities {
        ReachedEntities {
            at,
            linked: LinkedStates::new(),
            stored: HashMap::new(),
            merged_times: HashMap::new(),
            known: KnownTargets::default(),
            failures: Vec::new(),
            partly_listed: None,
        }
    }

    /// Keep the hops of the filter that left out types a join has to know.
    pub(crate) fn keep_partly_listed(&mut self, hops: Option<PartlyListedHops>) {
        self.partly_listed = hops;
    }

    /// The hops of the filter that left out types a join has to know.
    pub(crate) const fn partly_listed(&self) -> Option<&PartlyListedHops> {
        self.partly_listed.as_ref()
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

    /// What the context sources left unanswered since it was taken last, so that each
    /// is reported once.
    pub fn take_failures(&mut self) -> Vec<LinkedResolutionFailure> {
        mem::take(&mut self.failures)
    }

    /// The Entity `id` as a Relationship of `declaration` reaches it, whole, with its
    /// entity-level clause 4.8 system times.
    pub(crate) fn entity(&self, id: &Identifier, declaration: TargetDeclaration) -> Option<(&EntityState, EntitySystemTimes)> {
        let state = self.linked.reached(id, declaration)?;
        let stored = || self.stored.get(id).map(|held| stored_system_times(&held.sys_attrs));
        Some((state, self.merged_times.get(id).copied().or_else(stored).unwrap_or_default()))
    }

    /// Whether a context source answered a part of `id`.
    pub(crate) fn is_answered(&self, id: &Identifier) -> bool {
        self.merged_times.contains_key(id)
    }

    /// The types the store holds `id` of, `None` for an Entity it does not hold.
    pub(crate) fn stored_types(&self, id: &Identifier) -> Option<&[EntityTypeName]> {
        self.stored.get(id).map(|held| held.state.types().as_slice())
    }

    /// Who holds `id`, taken as held by a context source.
    fn holders_of(&self, id: &Identifier) -> TargetHolders {
        holders_beside(&self.stored, id)
    }

    /// Those of `named` a context source answered a part of, whole, with who holds
    /// each.
    pub(crate) fn answered<'r>(&'r self, named: impl IntoIterator<Item = &'r Identifier>) -> impl Iterator<Item = (&'r EntityState, TargetHolders)> {
        let answered = named.into_iter().filter(|id| self.is_answered(id));
        answered.filter_map(|id| Some((self.linked.reached(id, TargetDeclaration::Internal)?, self.holders_of(id))))
    }

    /// The Entities a context source answered a part of.
    pub(crate) fn answered_ids(&self) -> impl Iterator<Item = &Identifier> {
        self.merged_times.keys()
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

    /// Take in `targets` with the types they gained, assemble those a part answered
    /// before is now one of, and add to `anew` the ones that stand otherwise than
    /// before. Answers those to ask the sources for.
    fn admit(&mut self, targets: Vec<RegisteredTarget>, anew: &mut HashSet<Identifier>) -> IndexSet<Identifier> {
        let AdmittedTargets { due, completed } = self.known.admit(targets, |id| holders_beside(&self.stored, id));
        self.assemble_each(completed, anew);
        due
    }

    /// Hold what `answers` says beside what was answered before, and add to `anew` the
    /// Entities that are now assembled for the first time or stand otherwise than
    /// before.
    ///
    /// Clause 5.7.2.4 discards an Entity whose `expiresAt` has passed from an
    /// answer before the merge, and clause 4.5.5.3 an instance whose own has, so
    /// neither takes the place of what stands.
    fn hold_answers(&mut self, answers: Vec<AskedPart>, anew: &mut HashSet<Identifier>) {
        let mut again: IndexSet<Identifier> = IndexSet::new();
        for mut asked in answers {
            asked.state = asked.state.take().filter(|part| !part.state.expired_at(self.at));
            if let Some(part) = &mut asked.state {
                part.state.remove_expired_instances(self.at);
            }
            let id = asked.id.clone(); // clone: the entity is assembled once every part of it is held
            if self.known.hold(asked) {
                again.insert(id);
            }
        }
        self.assemble_each(again, anew);
    }

    /// Assemble each of `ids`, and add to `anew` those that are now assembled for the
    /// first time or stand otherwise than before.
    fn assemble_each(&mut self, ids: IndexSet<Identifier>, anew: &mut HashSet<Identifier>) {
        anew.extend(ids.into_iter().filter(|id| self.assemble(id) == Assembled::Anew));
    }

    /// Assemble `id` from the part stored here and every part answered of it. One
    /// assembled for the first time is followed from here on and not by the store, also
    /// where it stands as it is stored.
    fn assemble(&mut self, id: &Identifier) -> Assembled {
        let parts = self.known.parts_of(id).map(AskedPart::to_answer).collect();
        let stored: Vec<ReceivedState> = self.stored.get(id).cloned().map(held_version).into_iter().collect(); // clone: a further answer is merged with the stored part again
        let mut assembled = if self.is_answered(id) { Assembled::AsBefore } else { Assembled::Anew };
        for whole in EntityQueryService::merge_with_forwarded(stored, parts) {
            if self.linked.reached(id, TargetDeclaration::Internal) != Some(&whole.state) {
                assembled = Assembled::Anew;
            }
            self.merged_times.insert(id.clone(), whole.system_times); // clone: the map keys the times by the identifier the state keeps
            match self.holders_of(id) {
                TargetHolders::StoreAndSources => self.linked.insert(Arc::new(whole.state)),
                TargetHolders::Sources => self.linked.insert_from_source(Arc::new(whole.state)),
            }
        }
        assembled
    }
}

/// Who holds `id`, taken as held by a context source, where the store holds `stored`.
fn holders_beside(stored: &HashMap<Identifier, RetrievedEntity>, id: &Identifier) -> TargetHolders {
    if stored.contains_key(id) {
        TargetHolders::StoreAndSources
    } else {
        TargetHolders::Sources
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

    /// Ask the context sources, for `reader`, for their parts of those of `targets` they
    /// were not asked for yet by the types they are known by, and hold what they answered
    /// in `reached`. Answers the Entities a hop that read them before has to read again: those
    /// assembled for the first time and those that stand otherwise than before, by a
    /// part answered now or by one answered before under a type they have gained.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when the targets a filter asks for are
    /// more than one request gathers or the sources answer more, and the store's
    /// failure when the registrations cannot be read.
    pub(crate) async fn ask_sources(
        &self,
        targets: Vec<RegisteredTarget>,
        reached: &mut ReachedEntities,
        reader: TargetReader,
    ) -> Result<HashSet<Identifier>, EntityError> {
        let mut anew = HashSet::new();
        let due = reached.admit(targets, &mut anew);
        let Some(remote) = self.remote_linked.as_ref().filter(|_| !due.is_empty()) else {
            return Ok(anew);
        };
        match reader {
            TargetReader::Filter => self.target_limit().admit(reached.known.asked_with(&due))?,
            TargetReader::Join => {}
        }
        let TargetAnswers { parts, failures } = remote.fetch_parts(&reached.known.targets(&due), reader).await?;
        reached.failures.extend(failures);
        reached.hold_answers(parts, &mut anew);
        Ok(anew)
    }
}
