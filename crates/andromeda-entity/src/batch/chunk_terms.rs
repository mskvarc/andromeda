//! The terms every chunk of one batch commits under.

use crate::side_effect::SideEffectPlacement;
use andromeda_context_commit::{commit_preparation::PreparedCommit, committer::ContextCommitter, registration_fence::RegistrationFence};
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

/// How one attempt of a chunk commits its writes.
pub(super) enum ChunkCommit<'w> {
    /// Answered once its consequences are produced, in a commit made ready
    /// beside the read the writes are computed from.
    Prepared(Box<dyn PreparedCommit<'w> + 'w>),
    /// Answered before its consequences are produced (RFC 7240 section 4.1,
    /// `respond-async`), under this fence.
    Enqueued(RegistrationFence),
}

impl<'a> ChunkTerms<'a> {
    /// The branch the chunks write.
    pub(super) const fn target(self) -> &'a ContextTarget {
        self.placement.target()
    }

    /// Make ready through `writes` the commit of one attempt of a chunk,
    /// beside the read its writes are computed from.
    pub(super) async fn prepare(self, writes: &dyn ContextCommitter) -> ChunkCommit<'_> {
        match self.placement {
            SideEffectPlacement::Inline(target) => ChunkCommit::Prepared(writes.prepare(target, self.fence).await),
            SideEffectPlacement::DeferredOnLive => ChunkCommit::Enqueued(self.fence),
        }
    }
}
