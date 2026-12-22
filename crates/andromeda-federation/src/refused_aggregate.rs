//! What becomes of a source's refusal to aggregate its part of a history.

use crate::acted_on_answer::ActedOnAnswer;

/// What a forwarded temporal read makes of a source refusing the aggregated
/// representation it was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusedAggregate {
    /// The refusal ends the source's part of the read: it is a failure of the
    /// source, reported as the clause 6.3.17 warning.
    Reported,
    /// The caller asks the source for its instances instead, so the refusal is
    /// a step of the read and holds the source back from no further request.
    AskedAgain,
}

impl RefusedAggregate {
    /// The error answer the forwarded request's operation acts on.
    pub(crate) const fn acted_on(self) -> ActedOnAnswer {
        match self {
            RefusedAggregate::Reported => ActedOnAnswer::NoErrorAnswer,
            RefusedAggregate::AskedAgain => ActedOnAnswer::BadRequest,
        }
    }
}
