//! A split Entity the context sources are asked for their parts of (clauses
//! 4.3.6.7 and 5.7.2.4), and what they answered.

use andromeda_federation::outcome::ForwardedEntities;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{registration::info::RegistrationInfo, registration_matching::registered_entities::registered_types};
use andromeda_ngsi_ld_query::filter::reading::source_held_targets::TargetHolders;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use std::sync::Arc;

/// An entity context sources are asked for their parts of.
///
/// A registration is matched by the types of the entity asked for (clause 5.12),
/// and a Relationship met later may declare it of a further one. It is then
/// asked for again of the sources that type leads to, but for those that
/// answered a part of it already.
#[derive(Debug, Clone)]
pub struct SplitTarget {
    /// The entity.
    pub id: Identifier,
    /// Every type a source is registered for it by.
    pub types: Vec<EntityTypeName>,
    /// Those of `types` it was not asked for by yet, all of them the first time.
    pub gained: Vec<EntityTypeName>,
    /// Who may hold it.
    pub holders: TargetHolders,
    /// Who answered a part of it already.
    pub answered: Vec<AnsweredBy>,
}

/// Whose request a context source answered.
#[derive(Debug, Clone)]
pub struct AnsweredBy {
    /// The registration that led to the source.
    pub registration: Identifier,
    /// The information blocks the request was narrowed to.
    pub information: Arc<[RegistrationInfo]>,
}

/// The parts of the targets every source asked holds, one answer beside
/// another: they are merged with the part stored here, where there is one, and
/// clause 4.5.5.2 tells conflicting versions apart before any two are.
#[derive(Default)]
pub struct TargetAnswers {
    /// The answers, each with the mode it is merged by and the blocks its parts
    /// are registered by.
    pub answers: Vec<ForwardedEntities>,
    /// What the sources left unanswered.
    pub failures: Vec<LinkedResolutionFailure>,
}

/// Which registrations a target is asked of at once (clause 4.3.6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AskingPhase {
    /// The exclusive, redirect and inclusive ones: their sources hold entities of
    /// their own.
    Holders,
    /// The auxiliary ones: their sources add to an entity that exists.
    Supplements,
}

impl SplitTarget {
    /// Whether the entity is known to exist without asking for it again: it is
    /// stored here, or a source answered a part of it.
    pub(crate) fn exists(&self) -> bool {
        self.holders == TargetHolders::StoreAndSources || !self.answered.is_empty()
    }

    /// Whether `block` registers the entity by one of its types.
    pub(crate) fn is_registered_by(&self, block: &RegistrationInfo) -> bool {
        registered_types(block, &self.id, &self.types).next().is_some()
    }

    /// Whether the source of `registration` is still to be asked for what `block`,
    /// one of its blocks, registers of the entity.
    ///
    /// One a type of the entity led to was asked when the entity gained the type.
    /// An auxiliary source was asked only if the entity existed by then, so for one
    /// that came to exist since every type leads to it anew.
    pub(crate) fn is_due_at(&self, registration: &Identifier, block: &RegistrationInfo, phase: AskingPhase) -> bool {
        let leading = match phase {
            AskingPhase::Supplements if !self.exists() => &self.types,
            AskingPhase::Holders | AskingPhase::Supplements => &self.gained,
        };
        let answered = |by: &AnsweredBy| by.registration == *registration && by.information.contains(block);
        registered_types(block, &self.id, leading).next().is_some() && !self.answered.iter().any(answered)
    }
}
