//! The progress the re-key pass reports while it takes a branch's list.

use andromeda_context_space::context_target::ContextTarget;

/// Whether a branch's list still holds rows when its progress is reported.
#[derive(Debug, Clone, Copy)]
pub(crate) enum BranchProgress {
    /// The pass is still taking the branch's list.
    Running,
    /// The branch's list is empty.
    Done,
}

/// Report that the pass has taken `taken` listed rows of the branch of
/// `target`.
pub(crate) fn report_progress(target: &ContextTarget, taken: usize, progress: BranchProgress) {
    match progress {
        BranchProgress::Running => tracing::info!(
            branch = ?target,
            taken,
            event = "sub_attribute_rekey_progress",
            "listed sub-attribute rows of the branch keyed again so far"
        ),
        BranchProgress::Done => tracing::info!(
            branch = ?target,
            taken,
            event = "sub_attribute_rekey_branch_done",
            "every listed sub-attribute row of the branch keyed again"
        ),
    }
}
