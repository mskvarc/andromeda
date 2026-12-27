//! Why the answer of a context source is not read, although it came.
//!
//! A source decides what it answers with, and the broker holds no more of an
//! answer than it holds of a client's request. The status and the header fields
//! of a refused answer are known: they still say what became of a write, and only
//! what the body would have said is lost.

use andromeda_http_headers::ngsild_warning::WarnCode;
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use thiserror::Error;

/// Why a source's answer is not read.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum AnswerRefusal {
    /// It is larger than one answer may be.
    #[error("it is larger than the {limit} bytes this broker reads of one answer (federation.forwarding.max_answer_body)")]
    TooLarge {
        /// The most bytes one answer may hold.
        limit: usize,
    },
    /// It is larger than an answer that carries no data has reason to be.
    #[error("it is larger than the {limit} bytes this broker reads of an answer that carries no data")]
    NoAcknowledgement {
        /// The most bytes such an answer may hold.
        limit: usize,
    },
    /// It holds more JSON values than one answer may.
    #[error("it holds more than the {limit} JSON values this broker reads of one answer (request_limits.max_json_values)")]
    TooManyValues {
        /// The most values one answer may hold.
        limit: JsonValueLimit,
    },
    /// The answers held already leave no room for it.
    #[error("the answers this broker holds leave no room for it in {capacity} bytes (federation.forwarding.max_answers_in_flight)")]
    NoRoom {
        /// The most bytes of answers held at once.
        capacity: usize,
    },
}

impl AnswerRefusal {
    /// The Table 6.3.17-1 code of the warning a refused answer is reported with:
    /// a payload that cannot be used is 111. An answer there was no room for is
    /// no failure of the source, which leaves the 199 of anything else.
    pub(crate) const fn warn_code(self) -> WarnCode {
        match self {
            AnswerRefusal::TooLarge { .. } | AnswerRefusal::NoAcknowledgement { .. } | AnswerRefusal::TooManyValues { .. } => WarnCode::RevalidationFailed,
            AnswerRefusal::NoRoom { .. } => WarnCode::MiscellaneousWarning,
        }
    }
}
