//! The error answer a forwarded operation acts on as a step of its own.
//!
//! Clause 6.3.17 lets the broker hold a source back after failures or
//! timeouts. An error answer the operation expects and follows up is neither:
//! the source behaved as the operation requires, so it counts as an answer
//! that succeeded and opens no cooldown window.

/// The error answer a forwarded request's operation acts on, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActedOnAnswer {
    /// The operation acts on no error answer: every error status is a
    /// failure of the source.
    NoErrorAnswer,
    /// Clause 5.6.8.4: a batch upsert driven entity by entity follows an
    /// `AlreadyExists` answer to its Create Entity with the Replace Entity or
    /// Update Attributes request its update mode calls for.
    AlreadyExists,
    /// Clauses 5.7.3.4 and 5.7.4.4: a read whose aggregates a source refuses is
    /// followed by one for the instances this broker aggregates itself. A source
    /// judges its own part alone and refuses it with 400, and one that supports
    /// no aggregated representation says so with the 501 of clause 6.3.7, or
    /// with the 422 clause 6.3.2 gives `OperationNotSupported`: "at a minimum" it
    /// supports the normalized one.
    RefusedAggregate,
}

impl ActedOnAnswer {
    /// Whether an answer of `status` is the one the operation acts on.
    pub(crate) const fn covers(self, status: reqwest::StatusCode) -> bool {
        match self {
            ActedOnAnswer::NoErrorAnswer => false,
            ActedOnAnswer::AlreadyExists => status.as_u16() == reqwest::StatusCode::CONFLICT.as_u16(),
            ActedOnAnswer::RefusedAggregate => matches!(status.as_u16(), 400 | 422 | 501),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::acted_on_answer::ActedOnAnswer;

    #[test]
    fn already_exists_covers_only_a_409() {
        assert!(ActedOnAnswer::AlreadyExists.covers(reqwest::StatusCode::CONFLICT));
        assert!(!ActedOnAnswer::AlreadyExists.covers(reqwest::StatusCode::INTERNAL_SERVER_ERROR));
        assert!(!ActedOnAnswer::AlreadyExists.covers(reqwest::StatusCode::UNPROCESSABLE_ENTITY));
    }

    #[test]
    fn a_refused_aggregate_covers_the_statuses_a_source_refuses_a_representation_with() {
        for (status, covered) in [
            (reqwest::StatusCode::BAD_REQUEST, true),
            (reqwest::StatusCode::UNPROCESSABLE_ENTITY, true),
            (reqwest::StatusCode::NOT_IMPLEMENTED, true),
            (reqwest::StatusCode::FORBIDDEN, false),
            (reqwest::StatusCode::INTERNAL_SERVER_ERROR, false),
            (reqwest::StatusCode::SERVICE_UNAVAILABLE, false),
        ] {
            assert_eq!(ActedOnAnswer::RefusedAggregate.covers(status), covered, "{status}");
        }
    }

    #[test]
    fn no_error_answer_covers_no_status() {
        assert!(!ActedOnAnswer::NoErrorAnswer.covers(reqwest::StatusCode::CONFLICT));
        assert!(!ActedOnAnswer::NoErrorAnswer.covers(reqwest::StatusCode::INTERNAL_SERVER_ERROR));
    }
}
