//! How a source stands after a forwarded read.

use crate::{
    acted_on_answer::ActedOnAnswer,
    asked_source::Judgement,
    outcome::{ForwardGetOutcome, TransportFailure},
};
use reqwest::StatusCode;

/// Whether a source answered a forwarded read, refused it, or gave no answer
/// that can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnswerStanding {
    /// A success, or a 404, which clause 6.3.17 does not count as abnormal.
    Answered,
    /// The error status the source refused the request as sent with: 400, or one
    /// the read acts on.
    Refused(u16),
    /// Any other error status.
    ErrorStatus(u16),
    /// No answer arrived: the source could not be reached, is held back, or
    /// already took part in the request.
    NoAnswer,
    /// Another request of the reading got no response for the registration, and stands
    /// for this one.
    PassedOver,
}

impl AnswerStanding {
    /// How the source stands that a read acting on `acted_on` ended in `outcome`
    /// at.
    ///
    /// Table 6.4.3.2-3 and Table 6.34.3.1-1 let a registered source's own
    /// status stand for the operation in the one case where that source holds
    /// all of the data, which is decided from the whole fan-out rather than
    /// from any single answer.
    pub(crate) fn after(outcome: &ForwardGetOutcome, acted_on: ActedOnAnswer) -> AnswerStanding {
        match outcome {
            ForwardGetOutcome::ErrorStatus(status) => {
                let refused = StatusCode::from_u16(*status).is_ok_and(|status| status == StatusCode::BAD_REQUEST || acted_on.covers(status));
                if refused {
                    AnswerStanding::Refused(*status)
                } else {
                    AnswerStanding::ErrorStatus(*status)
                }
            }
            ForwardGetOutcome::Success(_) | ForwardGetOutcome::NotFound(_) => AnswerStanding::Answered,
            ForwardGetOutcome::Transport(TransportFailure::PassedOver) => AnswerStanding::PassedOver,
            ForwardGetOutcome::Transport(_) | ForwardGetOutcome::LoopDetected => AnswerStanding::NoAnswer,
        }
    }

    /// Whether the source refused the request as sent.
    pub(crate) const fn is_refusal(self) -> bool {
        matches!(self, AnswerStanding::Refused(_))
    }

    /// What the source makes of the Attributes the request names.
    pub(crate) const fn judgement(self) -> Judgement {
        match self {
            AnswerStanding::Answered => Judgement::Accepted,
            AnswerStanding::Refused(400) => Judgement::Refused,
            AnswerStanding::Refused(_) | AnswerStanding::ErrorStatus(_) | AnswerStanding::NoAnswer | AnswerStanding::PassedOver => Judgement::Withheld,
        }
    }

    /// Whether the source failed, neither answering nor refusing.
    pub(crate) const fn is_failure(self) -> bool {
        matches!(self, AnswerStanding::ErrorStatus(_) | AnswerStanding::NoAnswer | AnswerStanding::PassedOver)
    }

    /// Whether the source declined the representation it was asked for with the
    /// 501 of clause 6.3.7, which is then returned.
    pub(crate) fn declined_representation(self) -> Option<u16> {
        match self {
            AnswerStanding::Refused(status) | AnswerStanding::ErrorStatus(status) => (status == StatusCode::NOT_IMPLEMENTED.as_u16()).then_some(status),
            AnswerStanding::Answered | AnswerStanding::NoAnswer | AnswerStanding::PassedOver => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        acted_on_answer::ActedOnAnswer,
        answer_standing::AnswerStanding,
        not_found_answer::{MissingResource, NotFoundAnswer},
        outcome::{ForwardGetOutcome, ForwardedResponse, TransportFailure},
        source_continuation::SourceContinuation,
    };
    use andromeda_jsonld::context_spec::ContextSpec;
    use bytes::Bytes;
    use std::time::Duration;

    /// Only an HTTP error status is a status a source answered with. The
    /// outcomes that produced no response, and the ones that produced a good
    /// one, name none, so nothing but a real answer can ever be relayed as the
    /// operation's own (Table 6.4.3.2-3, Table 6.34.3.1-1).
    #[test]
    fn only_an_error_status_answer_names_a_status() {
        let success = ForwardGetOutcome::Success(ForwardedResponse {
            body: Bytes::from_static(b"[]").into(),
            naming: Box::new(ContextSpec::none()),
            warnings: Vec::new(),
            entity_map: None,
            continuation: SourceContinuation::Complete,
            partial_page: None,
        });
        let timed_out = ForwardGetOutcome::Transport(TransportFailure::TimedOut {
            after: Duration::from_millis(100),
        });
        for (outcome, standing) in [
            (success, AnswerStanding::Answered),
            (
                ForwardGetOutcome::NotFound(NotFoundAnswer {
                    warnings: Vec::new(),
                    missing: MissingResource::RequestedData,
                }),
                AnswerStanding::Answered,
            ),
            (ForwardGetOutcome::ErrorStatus(501), AnswerStanding::ErrorStatus(501)),
            (timed_out, AnswerStanding::NoAnswer),
            (ForwardGetOutcome::LoopDetected, AnswerStanding::NoAnswer),
            (ForwardGetOutcome::Transport(TransportFailure::PassedOver), AnswerStanding::PassedOver),
        ] {
            assert_eq!(AnswerStanding::after(&outcome, ActedOnAnswer::NoErrorAnswer), standing);
        }
    }

    /// Clause 6.3.7: a source that supports the normalized representation alone
    /// refuses the aggregated one with 501, which says nothing of its instances.
    /// Asked for those, it has no other representation to be asked for.
    #[test]
    fn a_status_the_read_acts_on_is_a_refusal_and_every_other_abnormal_standing_a_failure() {
        let refusing = [400, 422, 501];
        for (acted_on, refusals) in [(ActedOnAnswer::RefusedAggregate, refusing.as_slice()), (ActedOnAnswer::NoErrorAnswer, &[400])] {
            for status in [400, 422, 501, 503] {
                let standing = AnswerStanding::after(&ForwardGetOutcome::ErrorStatus(status), acted_on);
                let refused = refusals.contains(&status);
                assert_eq!(
                    (standing.is_refusal(), standing.is_failure()),
                    (refused, !refused),
                    "{status} under {acted_on:?}"
                );
                assert_eq!(
                    standing.declined_representation(),
                    (status == 501).then_some(501),
                    "{status} under {acted_on:?}"
                );
            }
        }
        assert!(!AnswerStanding::Answered.is_refusal() && !AnswerStanding::Answered.is_failure());
        assert!(AnswerStanding::NoAnswer.is_failure() && AnswerStanding::PassedOver.is_failure());
    }
}
