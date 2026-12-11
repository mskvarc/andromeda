//! A response whose body is one value written as `application/json`.
//!
//! The bodies the broker writes without a renderer (problem details, the
//! clause 5.2.16 multi-status result, a `406` list, the broker's own resource
//! listings) are each one serialisable value. Each is written in one call into
//! a buffer the response then owns without a copy.

use andromeda_failure_classification::{classified_report::ClassifiedReport, internal_failure_summary::InternalFailureSummary};
use andromeda_http_headers::media_type::ResponseMediaType;
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use axum::{
    body::Bytes,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use headers::HeaderMapExt;
use serde::Serialize;

/// A status and the value its `application/json` body is written from.
///
/// The status travels with the body rather than beside it: a value that cannot
/// be written answers `500 Internal Server Error`, which a status set around
/// the response afterwards would overwrite.
#[derive(Debug)]
pub struct JsonBody<T> {
    /// The status the response answers with when the value is written.
    status: StatusCode,
    /// The value the body is written from.
    value: T,
}

impl<T> JsonBody<T> {
    /// A response answering `status` with `value` written as its body.
    #[must_use]
    pub const fn new(status: StatusCode, value: T) -> JsonBody<T> {
        JsonBody { status, value }
    }
}

impl<T: Serialize> IntoResponse for JsonBody<T> {
    fn into_response(self) -> Response {
        written(self.status, sonic_rs::to_vec(&self.value))
    }
}

/// The response of a body written as `encoded`, or the internal failure of one
/// that could not be written.
///
/// Not generic, so it is compiled once for every value type.
fn written(status: StatusCode, encoded: Result<Vec<u8>, sonic_rs::Error>) -> Response {
    match encoded {
        Ok(body) => json_response(status, body),
        Err(error) => {
            let problem = ClassifiedReport::internal(&JsonErrorText::new(&error), InternalFailureSummary::RESPONSE_ENCODING).into_problem();
            match sonic_rs::to_vec(&problem) {
                Ok(body) => json_response(problem.status_code(), body),
                Err(_unwritable_problem) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        }
    }
}

/// A response answering `status` with the JSON text `body`.
fn json_response(status: StatusCode, body: Vec<u8>) -> Response {
    let mut response = (status, Bytes::from(body)).into_response();
    response.headers_mut().typed_insert(ResponseMediaType::Json);
    response
}

#[cfg(test)]
mod tests {
    use crate::json_body::JsonBody;
    use axum::{
        body::to_bytes,
        http::{StatusCode, header::CONTENT_TYPE},
        response::IntoResponse,
    };
    use pretty_assertions::assert_eq;
    use serde::{Serialize, Serializer, ser::Error as _};
    use std::collections::BTreeMap;

    /// A value whose `Serialize` always fails.
    struct Unwritable;

    impl Serialize for Unwritable {
        fn serialize<S: Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
            Err(S::Error::custom("refused"))
        }
    }

    #[tokio::test]
    async fn a_value_is_answered_with_its_status_and_json_text() {
        let response = JsonBody::new(StatusCode::MULTI_STATUS, BTreeMap::from([("success", ["urn:a"])])).into_response();
        assert_eq!(response.status(), StatusCode::MULTI_STATUS);
        assert_eq!(
            response.headers().get(CONTENT_TYPE).and_then(|value| value.to_str().ok()),
            Some("application/json")
        );
        let body = to_bytes(response.into_body(), usize::MAX).await.expect("a body");
        assert_eq!(&body[..], br#"{"success":["urn:a"]}"#);
    }

    #[tokio::test]
    async fn a_value_that_cannot_be_written_is_an_internal_error_whatever_its_status() {
        let response = JsonBody::new(StatusCode::OK, Unwritable).into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            response.headers().get(CONTENT_TYPE).and_then(|value| value.to_str().ok()),
            Some("application/json")
        );
        let body = to_bytes(response.into_body(), usize::MAX).await.expect("a body");
        let problem: sonic_rs::Value = sonic_rs::from_slice(&body).expect("a problem body");
        assert_eq!(problem["type"], "https://uri.etsi.org/ngsi-ld/errors/InternalError");
        assert_eq!(problem["detail"], "failed to encode the response payload");
    }
}
