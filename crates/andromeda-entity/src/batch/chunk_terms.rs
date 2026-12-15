//! The terms every chunk of one batch commits under.

use crate::side_effect::SideEffectPlacement;
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_context_space::context_target::ContextTarget;

/// Where the chunks of one batch write and run their side effects, and the
/// registrations the batch's forwarding chose, which every chunk's commit
/// stands on (clause 4.3.6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ChunkTerms<'a> {
    /// The branch the chunks write and where their side effects run.
    pub(super) placement: SideEffectPlacement<'a>,
    /// What the registrations stood at when the batch's forwarding chose them.
    pub(super) fence: RegistrationFence,
}

impl<'a> ChunkTerms<'a> {
    /// The branch the chunks write.
    pub(super) const fn target(self) -> &'a ContextTarget {
        self.placement.target()
    }
}
