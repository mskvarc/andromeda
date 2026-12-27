//! What a context source's 404 to a forwarded read says of the data it holds (clause
//! 6.3.17).

use crate::answer_limits::AnswerText;
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_problem_details::{
    batch_operation::{BatchErrorKind, BatchProblemDetail},
    error_type::NgsiLdErrorType,
};

/// A 404, which clause 6.3.17 does not count as abnormal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotFoundAnswer {
    /// The clause 6.3.17 warnings the source reported about its own sources: a broker
    /// that found nothing because its only registration looped back still names the
    /// loop.
    pub(crate) warnings: Vec<NgsiLdWarning>,
    /// What was not found.
    pub(crate) missing: MissingResource,
}

/// What a 404 says was not found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MissingResource {
    /// Anything the source was asked for, so it holds none of it.
    RequestedData,
    /// Something else, such as the tenant or the path at a proxy in front of it. That
    /// says nothing of what the source holds.
    Other,
}

impl MissingResource {
    /// What the 404 of the body `body` says was not found.
    ///
    /// Clause 6.3.17 has a source without the data respond "with no data" and 404, and
    /// clause 5.5.2 names the error `ResourceNotFound`. Every other body is of a
    /// resource the request did not ask for, and so is one that was not read.
    pub(crate) fn of(body: &AnswerText) -> MissingResource {
        let Ok(body) = body else {
            return MissingResource::Other;
        };
        let is_requested = body.is_empty()
            || BatchProblemDetail::from_answer(body).is_some_and(|problem| match problem.error_type {
                BatchErrorKind::Known(classification) => classification.error_type() == NgsiLdErrorType::ResourceNotFound,
                BatchErrorKind::Other(_) => false,
            });
        if is_requested {
            MissingResource::RequestedData
        } else {
            MissingResource::Other
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{answer_refusal::AnswerRefusal, not_found_answer::MissingResource};
    use andromeda_outbound_http::response_body::ResponseBody;
    use bytes::Bytes;

    /// Clause 6.3.17: a source without the data responds "with no data" and 404, or
    /// names the `ResourceNotFound` of clause 5.5.2. A tenant it does not know, and the
    /// page of a proxy in front of it, say nothing of what it holds.
    #[test]
    fn a_404_speaks_of_the_requested_data_without_a_body_or_as_resource_not_found() {
        let problem = |name: &str| format!(r#"{{"type":"https://uri.etsi.org/ngsi-ld/errors/{name}","title":"none"}}"#);
        for (body, missing) in [
            (String::new(), MissingResource::RequestedData),
            (problem("ResourceNotFound"), MissingResource::RequestedData),
            (problem("NonexistentTenant"), MissingResource::Other),
            ("<html><body>404 Not Found</body></html>".to_owned(), MissingResource::Other),
            (r#"{"title":"no route"}"#.to_owned(), MissingResource::Other),
            ("[]".to_owned(), MissingResource::Other),
        ] {
            let read = Ok(ResponseBody::from(Bytes::from(body.clone())));
            pretty_assertions::assert_eq!(MissingResource::of(&read), missing, "{body}");
        }
        let refused = Err(AnswerRefusal::TooLarge { limit: 1 });
        pretty_assertions::assert_eq!(MissingResource::of(&refused), MissingResource::Other);
    }
}
