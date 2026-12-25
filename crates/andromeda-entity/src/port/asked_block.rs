//! One information block a context source is asked by for its parts of split Entities
//! (clauses 4.3.6.1 and 5.12).

use crate::port::split_target::SplitTarget;
use andromeda_federation::{linked_entity_read::LinkedEntityBinding, outcome::ForwardedEntities};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::{forwarding_mode::ForwardingMode, info::RegistrationInfo};

/// One block a source is asked by.
#[derive(Debug)]
pub(crate) struct AskedBlock<'t> {
    /// The place of its registration among those asked.
    pub(crate) place: usize,
    /// The registration it is of.
    pub(crate) registration: Identifier,
    /// The mode of the registration.
    pub(crate) mode: ForwardingMode,
    /// How the source is asked.
    pub(crate) binding: LinkedEntityBinding,
    /// The block.
    pub(crate) block: RegistrationInfo,
    /// The block as the request is narrowed to it, `None` where it is so as it
    /// is.
    pub(crate) narrowed: Option<RegistrationInfo>,
    /// The targets asked for by it.
    pub(crate) due: Vec<&'t SplitTarget>,
}

impl AskedBlock<'_> {
    /// The block as the request is narrowed to it.
    pub(crate) fn as_sent(&self) -> &RegistrationInfo {
        self.narrowed.as_ref().unwrap_or(&self.block)
    }

    /// Whether `target` is asked for by the block.
    pub(crate) fn is_for(&self, target: &SplitTarget) -> bool {
        self.due.iter().any(|due| due.id == target.id)
    }

    /// Whether its source was asked for one of `targets` by the block before, and is
    /// not to be asked for it again.
    pub(crate) fn was_asked_before(&self, targets: &[&SplitTarget]) -> bool {
        targets
            .iter()
            .any(|target| target.was_asked_at(&self.registration, &self.block) && !self.is_for(target))
    }

    /// Whether `answer` is one to a request narrowed to the block.
    pub(crate) fn is_answered_by(&self, answer: &ForwardedEntities) -> bool {
        answer.registration_id.as_ref() == Some(&self.registration) && answer.information.contains(self.as_sent())
    }
}
