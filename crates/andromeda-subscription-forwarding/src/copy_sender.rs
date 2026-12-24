//! Who sends a context source what a copy owes it.

use andromeda_federation::forward_deadline::ForwardDeadline;

/// Who sends a context source what a copy owes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopySender {
    /// The step of one change, which sees to the copies of one subscription or
    /// registration. It waits for a step of the same copy to end, and for a
    /// source as long as its registration declares.
    Step,
    /// The background pass, which has the copies of every other source to see to
    /// as well. It leaves a copy a step is seeing to alone, and waits for a source
    /// no longer than the broker does by default.
    BackgroundPass,
}

impl CopySender {
    /// The deadline of what it forwards.
    pub(crate) const fn deadline(self) -> ForwardDeadline {
        match self {
            CopySender::Step => ForwardDeadline::OfRegistration,
            CopySender::BackgroundPass => ForwardDeadline::AtMostDefault,
        }
    }
}
