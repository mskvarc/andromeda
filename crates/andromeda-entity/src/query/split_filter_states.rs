//! Gathering the split Entities the `rel{…}` hops of an in-memory filter cross
//! into (clauses 4.9 and 4.3.6.7).
//!
//! The hops are gone along level by level, and each level is one batch read of the
//! store and one paged query of the context sources. Every Entity a level names is
//! asked for, stored here or not, since a source may hold a further part of it.
//!
//! A Relationship of a later level may declare an entity of a type no earlier one
//! did, and a source registered for it by that type hold a further part of it. The
//! levels past the entity were then read off a part of it, so they are gone
//! through again from the first, reading and asking for nothing that is held.

use crate::{
    error::EntityError,
    port::target_reader::TargetReader,
    query::{
        EntityQueryService,
        pending_step::{PendingStep, first_steps, named_targets},
        reached_entities::ReachedEntities,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, identifier::Identifier};
use andromeda_ngsi_ld_query_evaluation::queried_entity::attribute_reading::QueriedEntity;
use chrono::{DateTime, Utc};
use std::{collections::HashSet, mem};

impl EntityQueryService {
    /// Every entity the Relationships of `chains`, each outermost first, reach from
    /// `roots`, each assembled from the part the branch `target` holds and those of
    /// the context sources, as they stand at `at`.
    ///
    /// The first level is read off `roots` before anything is awaited, so the
    /// roots need not outlive the call nor be shared across threads.
    ///
    /// # Errors
    ///
    /// Returns the store's [`EntityError`] when a level cannot be read, and
    /// [`EntityError::LinkedTargets`] when the levels reach more entities a context
    /// source is registered for than one request gathers.
    pub(crate) fn assembled_linked_states<'s, 'a, E: QueriedEntity<'a>>(
        &'s self,
        target: &'s ContextTarget,
        roots: &[E],
        chains: Vec<Vec<AttributeIri>>,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<ReachedEntities, EntityError>> + Send + 's {
        let pending = first_steps(roots, &chains);
        self.gather_split(target, chains, pending, at)
    }

    /// Reach the entities `pending` names, then every entity the hops continue into
    /// from them, level by level.
    async fn gather_split(
        &self,
        target: &ContextTarget,
        chains: Vec<Vec<AttributeIri>>,
        mut pending: Vec<PendingStep>,
        at: DateTime<Utc>,
    ) -> Result<ReachedEntities, EntityError> {
        let mut reached = ReachedEntities::new(at);
        // The levels gone through, for one that assembles an entity anew.
        let mut before: Vec<Vec<PendingStep>> = Vec::new();
        while !pending.is_empty() {
            let assembled = self.reach_level(target, &pending, &mut reached).await?;
            if before.iter().flatten().any(|step| step.goes_on(&chains) && assembled.contains(step.id())) {
                before.truncate(1);
                pending = before.pop().unwrap_or_default();
                continue;
            }
            let next = pending.iter().flat_map(|step| step.beyond(&chains, reached.linked())).collect();
            before.push(mem::replace(&mut pending, next));
        }
        Ok(reached)
    }

    /// Read the parts the store holds of the entities `level` names, and ask the
    /// context sources for theirs. Answers the entities that stand otherwise than
    /// before.
    async fn reach_level(&self, target: &ContextTarget, level: &[PendingStep], reached: &mut ReachedEntities) -> Result<HashSet<Identifier>, EntityError> {
        self.read_stored(target, level.iter().map(PendingStep::id), reached).await?;
        if !self.consults_sources(target) {
            return Ok(HashSet::new());
        }
        let named = named_targets(level.iter().map(PendingStep::target), |id| reached.stored_types(id));
        let registered = self.registered_targets(named).await?;
        self.ask_sources(registered, reached, TargetReader::Filter).await
    }
}
