//! Whether a context source ruled on what a step sent it.

/// What a source made of the requests of one step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceVerdict {
    /// It ruled on each, or none had to be sent.
    Ruled,
    /// It gave no verdict on one, because it was not reached or its answer
    /// depends on the moment. It will hardly rule on the next one either.
    Withheld,
}

impl SourceVerdict {
    /// The verdict on this request and a `later` one.
    pub(crate) const fn and(self, later: SourceVerdict) -> SourceVerdict {
        match self {
            SourceVerdict::Ruled => later,
            SourceVerdict::Withheld => SourceVerdict::Withheld,
        }
    }
}
