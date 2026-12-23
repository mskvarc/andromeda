//! What becomes of a source's refusal to aggregate its part of a history.

use crate::acted_on_answer::ActedOnAnswer;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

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
            RefusedAggregate::AskedAgain => ActedOnAnswer::RefusedAggregate,
        }
    }
}

/// The 501 a read relays as the operation's own (Table 6.4.3.2-3) once its
/// sources were asked for their instances: `declined`, with which the one source
/// holding all of the data declined its aggregates, when that source refuses
/// its instances too or gives none, as `refusing` and `failing` name it. The
/// instances of any other stand in for its aggregates.
#[must_use]
pub fn declined_altogether(declined: Option<u16>, refusing: &[Identifier], failing: &[Identifier]) -> Option<u16> {
    declined.filter(|_| !refusing.is_empty() || !failing.is_empty())
}

#[cfg(test)]
mod tests {
    use crate::refused_aggregate::declined_altogether;

    #[test]
    fn a_declined_aggregate_stands_for_a_source_that_gives_no_instances() {
        let source = ["urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("a valid identifier")];
        assert_eq!(declined_altogether(Some(501), &source, &[]), Some(501));
        assert_eq!(declined_altogether(Some(501), &[], &source), Some(501));
        assert_eq!(declined_altogether(Some(501), &[], &[]), None);
        assert_eq!(declined_altogether(None, &source, &source), None);
    }
}
