//! The clause 6.3.17 warnings of a forwarded read that failed or came back partial.

use crate::{answer_refusal::AnswerRefusal, outcome::TransportFailure};
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use thiserror::Error;

/// What the text of a warning about a loop begins with.
///
/// Table 6.3.17-1 gives a loop the code of a source that didn't answer, so the text alone
/// tells them apart.
const LOOP_DETECTED: &str = "registration loop detected";

/// Whether `warning` reports a loop, in the words of this broker. A loop that another
/// broker words otherwise isn't recognised, and passes for a source that didn't answer.
pub(crate) fn reports_loop(warning: &NgsiLdWarning) -> bool {
    warning.code() == WarnCode::MiscellaneousWarning && warning.text().as_str().starts_with(LOOP_DETECTED)
}

/// What a forwarded read of one registration reports as a warning.
#[derive(Debug, Error)]
pub(crate) enum SourceReadWarning<'a> {
    /// The source answered an error status other than 404.
    #[error("context source {registration} returned HTTP {status}")]
    ErrorStatus {
        /// The registration that answered.
        registration: &'a Identifier,
        /// The status it answered with.
        status: u16,
    },
    /// No HTTP response arrived.
    #[error("context source {registration} did not respond: {failure}")]
    Transport {
        /// The registration that was contacted.
        registration: &'a Identifier,
        /// Why no response arrived.
        failure: &'a TransportFailure,
    },
    /// The source answered, and its answer was not read.
    #[error("the answer of context source {registration} was not read: {refusal}")]
    AnswerRefused {
        /// The registration that answered.
        registration: &'a Identifier,
        /// Why it was not read.
        refusal: AnswerRefusal,
    },
    /// This broker could not build the request, so the source was never
    /// contacted. The cause is the broker's own and is logged, not reported.
    #[error("the request for context source {registration} could not be prepared and was not sent")]
    Unprepared {
        /// The registration the request was meant for.
        registration: &'a Identifier,
    },
    /// The registration's alias is already in the `Via` chain.
    #[error("{} for {registration}", LOOP_DETECTED)]
    LoopDetected {
        /// The registration that loops.
        registration: &'a Identifier,
    },
    /// The request itself came back to this broker, so no registration was contacted.
    #[error("{}: the request's Via chain already names this context broker", LOOP_DETECTED)]
    CameBack,
    /// A 206 answer carries no readable `Content-Range`.
    #[error("context source {registration} answered 206 without a readable Content-Range; its part of the history may be incomplete")]
    UnreadableContentRange {
        /// The registration that answered.
        registration: &'a Identifier,
    },
    /// The `q` of a temporal query follows a Relationship, and the source does
    /// not say it does so over a history, so it was not contacted.
    #[error("context source {registration} was not asked: it does not advertise temporalLinkedRetrieval, which a q that follows a Relationship needs")]
    HopsNotServed {
        /// The registration the request was meant for.
        registration: &'a Identifier,
    },
}

impl SourceReadWarning<'_> {
    /// The warning this is reported as.
    ///
    /// Table 6.3.17-1 sorts by what came back: an error response is 299, a
    /// response whose payload cannot be used is 111, and no response at all,
    /// or a loop, is 199. A source that would refuse the request as it is written
    /// is 299 too, as its refusal would be.
    pub(crate) fn into_warning(self) -> NgsiLdWarning {
        let code = match self {
            SourceReadWarning::ErrorStatus { .. } | SourceReadWarning::HopsNotServed { .. } => WarnCode::MiscellaneousPersistentWarning,
            SourceReadWarning::UnreadableContentRange { .. } => WarnCode::RevalidationFailed,
            SourceReadWarning::AnswerRefused { refusal, .. } => refusal.warn_code(),
            SourceReadWarning::Transport { .. }
            | SourceReadWarning::Unprepared { .. }
            | SourceReadWarning::LoopDetected { .. }
            | SourceReadWarning::CameBack => WarnCode::MiscellaneousWarning,
        };
        NgsiLdWarning::new(code, self)
    }
}

#[cfg(test)]
mod tests {
    use crate::source_read_warning::{SourceReadWarning, reports_loop};
    use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};

    #[test]
    fn a_loop_is_told_from_a_source_that_did_not_answer() {
        let registration = "urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("a valid identifier");
        let looped = SourceReadWarning::LoopDetected { registration: &registration };
        let unprepared = SourceReadWarning::Unprepared { registration: &registration };
        for (warning, is_loop) in [
            (looped.into_warning(), true),
            (SourceReadWarning::CameBack.into_warning(), true),
            (unprepared.into_warning(), false),
            (NgsiLdWarning::new(WarnCode::MiscellaneousWarning, "loop"), false),
            (NgsiLdWarning::new(WarnCode::ResponseIsStale, "registration loop detected"), false),
        ] {
            assert_eq!(reports_loop(&warning), is_loop, "{warning}");
        }
    }
}
