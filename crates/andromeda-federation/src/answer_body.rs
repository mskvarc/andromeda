//! The body is kept as the text the source wrote, and each reader decodes the typed resource it expects from it. A 207 is read once where its operation defines the body: an `UpdateResult` of a single-entity write, its names expanded into the Fully Qualified Names clause 6.3.6 asks for, and the `BatchOperationResult` of a purge.

use crate::operation_answers::hold_on;
use andromeda_ngsi_ld_model::update_result::UpdateResult;
use andromeda_ngsi_ld_number::json_value::json_text::json_text;
use andromeda_ngsi_ld_problem_details::batch_operation::{BatchOperationResult, BatchProblemDetail};
use andromeda_outbound_http::response_body::ResponseBody;
use serde::de::DeserializeOwned;

/// What a context source answered a forwarded write with.
#[derive(Debug, Clone, PartialEq)]
pub enum AnswerBody {
    /// No body, or one that is not JSON.
    Absent,
    /// A JSON body, as the source wrote it.
    Text(ResponseBody),
    /// The clause 5.2.18 `UpdateResult` of a 207, its names Fully Qualified.
    UpdateResult(UpdateResult),
    /// The clause 5.2.16 `BatchOperationResult` of a 207 that answers a purge.
    BatchResult(BatchOperationResult),
    /// The problem detail a batch answer reported for one entity (clause
    /// 5.2.17).
    Problem(BatchProblemDetail),
}

impl AnswerBody {
    /// The body decoded as a `T`, when it is JSON text that decodes as one. What is
    /// decoded outlives the text, and holds its room for the current operation.
    #[must_use]
    pub fn decoded<T: DeserializeOwned>(&self) -> Option<T> {
        match self {
            AnswerBody::Text(text) => {
                let decoded = json_text(text).and_then(sonic_rs::from_str).ok()?;
                hold_on([text.hold()]);
                Some(decoded)
            }
            AnswerBody::Absent | AnswerBody::UpdateResult(_) | AnswerBody::BatchResult(_) | AnswerBody::Problem(_) => None,
        }
    }

    /// The problem detail the body is: the one a batch reported, or the body's
    /// text read as one (RFC 7807).
    #[must_use]
    pub fn problem(&self) -> Option<BatchProblemDetail> {
        match self {
            AnswerBody::Problem(problem) => Some(problem.clone()),
            AnswerBody::Text(text) => {
                let problem = BatchProblemDetail::from_answer(text)?;
                hold_on([text.hold()]);
                Some(problem)
            }
            AnswerBody::Absent | AnswerBody::UpdateResult(_) | AnswerBody::BatchResult(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::answer_body::AnswerBody;
    use andromeda_ngsi_ld_problem_details::batch_operation::BatchOperationResult;
    use bytes::Bytes;

    #[test]
    fn a_text_body_decodes_as_the_resource_it_is() {
        let body = AnswerBody::Text(Bytes::from_static(br#"{"success":["urn:ngsi-ld:Vehicle:1"],"errors":[]}"#).into());
        let result: BatchOperationResult = body.decoded().expect("a batch result");
        pretty_assertions::assert_eq!(result.success.len(), 1);
        assert!(AnswerBody::Absent.decoded::<BatchOperationResult>().is_none());
    }

    /// Clause 6.3.17: a source's explanation is the most informative cause even
    /// when its document names no `type`.
    #[test]
    fn a_text_body_naming_only_a_detail_is_the_problem_the_source_reported() {
        let body = AnswerBody::Text(Bytes::from_static(br#"{"detail":"no access"}"#).into());
        pretty_assertions::assert_eq!(body.problem().map(|problem| problem.detail.to_string()), Some("no access".to_owned()));
        assert!(AnswerBody::Absent.problem().is_none());
    }
}
