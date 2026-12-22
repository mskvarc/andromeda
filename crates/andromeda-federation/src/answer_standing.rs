//! How a source stands after a forwarded read.

use reqwest::StatusCode;

/// Whether a source answered a forwarded read, refused it, or gave no answer
/// that can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnswerStanding {
    /// A success, or a 404, which clause 6.3.17 does not count as abnormal.
    Answered,
    /// An error status other than 404.
    ErrorStatus(u16),
    /// No answer arrived: the source could not be reached, is held back, or
    /// already took part in the request.
    NoAnswer,
}

impl AnswerStanding {
    /// Whether the source refused the request as sent, with 400.
    pub(crate) const fn is_refusal(self) -> bool {
        matches!(self, AnswerStanding::ErrorStatus(status) if status == StatusCode::BAD_REQUEST.as_u16())
    }

    /// Whether the source failed, neither answering nor refusing.
    pub(crate) const fn is_failure(self) -> bool {
        !matches!(self, AnswerStanding::Answered) && !self.is_refusal()
    }
}

#[cfg(test)]
mod tests {
    use crate::answer_standing::AnswerStanding;

    #[test]
    fn a_400_is_a_refusal_and_every_other_abnormal_standing_a_failure() {
        for (standing, refusal, failure) in [
            (AnswerStanding::Answered, false, false),
            (AnswerStanding::ErrorStatus(400), true, false),
            (AnswerStanding::ErrorStatus(503), false, true),
            (AnswerStanding::NoAnswer, false, true),
        ] {
            assert_eq!((standing.is_refusal(), standing.is_failure()), (refusal, failure), "{standing:?}");
        }
    }
}
