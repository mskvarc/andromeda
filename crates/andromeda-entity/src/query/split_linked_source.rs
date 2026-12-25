//! Where the Core reads and both kinds of notification read split Linked Entities
//! from (clauses 4.3.6.7 and 4.5.23).
//!
//! The traversal, its order and its bounds belong to the Linked Entity engine. This
//! source assembles the Entities of each level it asks for, as a hop of `q` does and
//! through the same: one batch read of the store, one read of the registrations, and
//! one request for up to a hundred of them to each source registered for one. So a
//! join shows the Entity a filter is decided on, and one answer asks a source for it
//! once.
//!
//! A holder of a root can nest a Linked Entity as it has it. That view is one part
//! among others, so it stands only for an Entity that neither the store nor a source
//! answers.

use crate::{
    error::EntityError,
    port::{linked_target::LinkedTarget, target_coverage::RegisteredTarget, target_reader::TargetReader},
    query::{
        EntityQueryService,
        entity_versions::{VersionCompaction, VersionRead},
        linked_graph::LinkedReading,
        pending_step::named_targets,
        reached_entities::ReachedEntities,
    },
};
use andromeda_jsonld::term_expansion::ContextualExpander;
use andromeda_linked_retrieval::{
    edge::RemoteEligibility,
    representation::LinkedRepresentation,
    split_source::{AssembledLevel, GainedParts, SplitLinkedSource},
    split_traversal::SplitCandidate,
    typed::TypedEntities,
};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{entity::Entity, entity_system_times::EntitySystemTimes};
use andromeda_ngsi_ld_query::term_expander::TermExpander;
use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::TargetDeclaration;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use chrono::Utc;
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

/// The split Linked Entities of one join, assembled level by level.
pub(crate) struct AssemblingLinkedSource<'s> {
    /// The service holding the store and the remote half.
    service: &'s EntityQueryService,
    /// How they are read and written.
    reading: LinkedReading<'s>,
    /// Those assembled so far, from the `q` of the same answer on.
    reached: ReachedEntities,
    /// How many types were declared of each when its holders were last asked. The
    /// traversal goes through its levels again when one gains a type, and the others
    /// stand as they are.
    declared: HashMap<Identifier, usize>,
}

impl<'s> AssemblingLinkedSource<'s> {
    /// The source reading as `reading` says through `service`, going on from what
    /// `reached` holds.
    pub(crate) fn new(service: &'s EntityQueryService, reading: LinkedReading<'s>, reached: Option<ReachedEntities>) -> AssemblingLinkedSource<'s> {
        AssemblingLinkedSource {
            service,
            reading,
            reached: reached.unwrap_or_else(|| ReachedEntities::new(Utc::now())),
            declared: HashMap::new(),
        }
    }

    /// Ask the holders the types declared of `candidates` lead to for the parts they were
    /// not asked for, and say which of the Entities these change.
    async fn taken_in(&mut self, candidates: &[SplitCandidate]) -> Result<GainedParts, EntityError> {
        let unasked = self.unasked(candidates);
        let ids = unasked.iter().map(|candidate| &candidate.id);
        self.service.read_stored(self.reading.target, ids.clone(), &mut self.reached).await?;
        let declared = self.declared_types(&unasked).await;
        let named = named_targets(ids.zip(declared.iter().map(Vec::as_slice)), |id| self.reached.stored_types(id));
        Ok(self.ask(named).await)
    }

    /// Assemble the Entities `candidates` name and compact each.
    async fn assembled(&mut self, candidates: &[SplitCandidate]) -> Result<AssembledLevel<Entity>, EntityError> {
        let GainedParts { gained: _, mut failures } = self.taken_in(candidates).await?;
        let compactor = self.service.engine().compactor(self.reading.context);
        let written = VersionRead {
            id_override: None,
            sys_attrs: self.reading.sys_attrs,
            dataset_ids: &[],
        };
        let compaction = VersionCompaction::new(&compactor, &written);
        let mut nodes = IndexMap::with_capacity(candidates.len());
        let mut edges = Vec::new();
        for candidate in candidates {
            let Some((state, system_times)) = self.entity(candidate) else {
                continue;
            };
            match compaction.compact_state(state, system_times).await {
                Ok(entity) => {
                    TypedEntities::edges(&entity, &mut edges);
                    nodes.insert(candidate.id.clone(), entity); // clone: the level keys its nodes by owned identifiers
                }
                // Clause 6.3.17: a payload the broker cannot read is an invalid
                // answer, not a missing one.
                Err(error) if self.reached.is_answered(&candidate.id) => failures.push(LinkedResolutionFailure::unusable(&candidate.id, &error)),
                Err(error) => tracing::debug!("Failed to compact linked entity {}: {}", candidate.id, error),
            }
        }
        Ok(AssembledLevel { nodes, edges, failures })
    }

    /// Those of `candidates` that are new, or have gained a type, since their holders
    /// were last asked.
    fn unasked<'c>(&mut self, candidates: &'c [SplitCandidate]) -> Vec<&'c SplitCandidate> {
        let mut unasked = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let declared = candidate.declared.len();
            // clone: the types are counted past the level that names the entity
            if self.declared.insert(candidate.id.clone(), declared).is_none_or(|before| before < declared) {
                unasked.push(candidate);
            }
        }
        unasked
    }

    /// Ask the context sources for their parts of `named`. A store that can't be read for
    /// its registrations leaves the parts held here, as a source that can't be reached
    /// does (clause 4.5.23).
    async fn ask(&mut self, named: Vec<LinkedTarget>) -> GainedParts {
        let Some(first) = named.first().map(|target| target.id.clone()) else {
            return GainedParts::default();
        };
        let asked = match self.registered(named).await {
            Ok(registered) => self.service.ask_sources(registered, &mut self.reached, TargetReader::Join).await,
            Err(error) => Err(error),
        };
        let mut failures = self.reached.take_failures();
        let gained = asked.unwrap_or_else(|error| {
            tracing::warn!("Failed to ask the context sources for linked entity {} and those beside it: {}", first, error);
            failures.push(LinkedResolutionFailure::unreachable(&first, &error));
            HashSet::new()
        });
        GainedParts { gained, failures }
    }

    /// Those of `named` a context source is registered for, by the types the Relationships
    /// of the join declare them of and those the filter of the same answer crossed do.
    /// What was not left out of the filter's listings is known by its types already.
    async fn registered(&self, mut named: Vec<LinkedTarget>) -> Result<Vec<RegisteredTarget>, EntityError> {
        let left_out = self.service.left_out_of_the_filter(self.reading.target, &named, &self.reached).await?;
        named.extend(left_out);
        self.service.registered_targets(named).await
    }

    /// The Entity `candidate` names as the Relationships naming it reach it, with its
    /// entity-level system times: assembled, or else as the holder of a root nested
    /// it. One nested so is reached whatever the Relationships declare.
    fn entity(&self, candidate: &SplitCandidate) -> Option<(&EntityState, EntitySystemTimes)> {
        let carried = self.reading.carried.iter().find(|carried| *carried.state.id() == candidate.id);
        // Clause 5.7.2.4 discards an Entity whose `expiresAt` has passed.
        let carried = carried.filter(|nested| !nested.state.expired_at(Utc::now()));
        let declaration = match (candidate.eligibility, carried) {
            (RemoteEligibility::LocalOnly, None) => TargetDeclaration::Undeclared,
            (RemoteEligibility::LocalOnly, Some(_)) | (RemoteEligibility::Eligible, _) => TargetDeclaration::Internal,
        };
        let assembled = self.reached.entity(&candidate.id, declaration);
        assembled.or_else(|| carried.map(|nested| (&nested.state, nested.system_times)))
    }

    /// The types declared of each of `candidates`, expanded under the context the
    /// Relationships that declare them are compacted under.
    async fn declared_types(&self, candidates: &[&SplitCandidate]) -> Vec<Vec<EntityTypeName>> {
        let prepared = self.service.engine().prepare_term_context(self.reading.context);
        let expander = ContextualExpander::new(self.service.engine(), &prepared);
        let mut declared = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let mut types = Vec::with_capacity(candidate.declared.len());
            for term in &candidate.declared {
                match expander.expand_type(term.as_str()).await {
                    Ok(iri) => types.extend(iri.as_str().parse::<EntityTypeName>()),
                    Err(error) => tracing::debug!("The type {} declared of linked entity {} does not expand: {}", term, candidate.id, error),
                }
            }
            declared.push(types);
        }
        declared
    }
}

impl SplitLinkedSource for AssemblingLinkedSource<'_> {
    type Representation = TypedEntities;
    type Error = EntityError;

    fn assemble_level(&mut self, candidates: &[SplitCandidate]) -> impl Future<Output = Result<AssembledLevel<Entity>, EntityError>> + Send {
        self.assembled(candidates)
    }

    fn gain_parts(&mut self, candidates: &[SplitCandidate]) -> impl Future<Output = Result<GainedParts, EntityError>> + Send {
        self.taken_in(candidates)
    }
}
