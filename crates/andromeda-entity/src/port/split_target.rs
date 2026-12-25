//! A split Entity the context sources are asked for their parts of (clauses
//! 4.3.6.7 and 5.7.2.4), with all they were asked of it and answered.
//!
//! A registration is matched by the types of the Entity asked for (clause 5.12),
//! and a Relationship met later may declare it of a further one. The sources that
//! type leads to are then asked, but for those that answered by it already: one
//! request names the types of every Entity it asks for, so a source answers an
//! Entity by the types of the others too.
//!
//! What a source answered is remembered as it came, the part it holds or that it
//! holds none. A part counts once the Entity is known by a type the source holds it
//! of and is registered for it by, and is no part of the Entity until then. A source
//! that did not answer is asked again once a further type leads to it.

use crate::port::asked_part::AskedPart;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{registration::info::RegistrationInfo, registration_matching::registered_entities::registered_types};
use andromeda_ngsi_ld_query::filter::reading::source_held_targets::TargetHolders;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;

/// An entity context sources are asked for their parts of.
#[derive(Debug)]
pub struct SplitTarget {
    /// The entity.
    pub id: Identifier,
    /// Every type it is known by that a source is registered for it by.
    pub types: Vec<EntityTypeName>,
    /// Who may hold it.
    pub holders: TargetHolders,
    /// What the sources were asked of it, in the order it came back.
    pub asked: Vec<AskedPart>,
}

/// What asking the context sources for their parts of some targets came to.
#[derive(Debug, Default)]
pub struct TargetAnswers {
    /// What each source asked was asked of each target, and answered.
    pub parts: Vec<AskedPart>,
    /// What the sources left unanswered.
    pub failures: Vec<LinkedResolutionFailure>,
}

impl TargetAnswers {
    /// Add what `others` hold, one after another.
    #[must_use]
    pub fn joined(mut self, others: impl IntoIterator<Item = TargetAnswers>) -> TargetAnswers {
        for TargetAnswers { parts, failures } in others {
            self.parts.extend(parts);
            self.failures.extend(failures);
        }
        self
    }
}

impl SplitTarget {
    /// Whether the entity is known to exist: it is stored here, or a source that holds
    /// entities of its own answered a part of it (clause 4.3.6.2).
    pub(crate) fn exists(&self) -> bool {
        self.holders == TargetHolders::StoreAndSources || self.asked.iter().any(|asked| !asked.is_supplement() && self.owns(asked))
    }

    /// The parts the sources answered of the entity, none of one that does not exist.
    pub(crate) fn parts(&self) -> impl Iterator<Item = &AskedPart> {
        let answered = if self.exists() { self.asked.as_slice() } else { &[] };
        answered.iter().filter(|asked| self.owns(asked))
    }

    /// Whether `asked` holds a part of the entity: one its source holds of a type the
    /// entity is known by, and is registered for it by. The request may have named the
    /// type for another entity alone, and the source is not asked for this one by it
    /// unless a Relationship declares it so.
    pub(crate) fn owns(&self, asked: &AskedPart) -> bool {
        let held = asked.state.as_ref().map_or_default(|part| part.state.types().as_slice());
        asked
            .information
            .iter()
            .flat_map(|block| registered_types(block, &self.id, held))
            .any(|held| self.types.contains(held))
    }

    /// Whether the source of `registration` is still to be asked for what `block`, one
    /// of its blocks, registers of the entity: a type of the entity leads to it that it
    /// was not asked for it by, and it answered no part of it.
    pub(crate) fn is_due_at(&self, registration: &Identifier, block: &RegistrationInfo) -> bool {
        let unasked = |entity_type: &EntityTypeName| !self.asked_at(registration, block).any(|asked| asked.types.contains(entity_type));
        registered_types(block, &self.id, &self.types).any(unasked) && !self.has_part_at(registration, block)
    }

    /// Whether the source of `registration`, asked by `block`, one of its blocks,
    /// answered a part of the entity, whether or not that counts yet.
    pub(crate) fn has_part_at(&self, registration: &Identifier, block: &RegistrationInfo) -> bool {
        self.asked_at(registration, block).any(|asked| asked.state.is_some())
    }

    /// Whether the source of `registration` was asked for the entity by `block`, one of
    /// its blocks.
    pub(crate) fn was_asked_at(&self, registration: &Identifier, block: &RegistrationInfo) -> bool {
        self.asked_at(registration, block).next().is_some()
    }

    /// What the source of `registration` was asked of the entity by `block`, one of its
    /// blocks.
    fn asked_at(&self, registration: &Identifier, block: &RegistrationInfo) -> impl Iterator<Item = &AskedPart> {
        self.asked.iter().filter(move |asked| asked.is_of(registration, block))
    }
}
