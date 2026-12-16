//! JSON-LD body extractor with context extraction.
//!
//! A body is admitted from its text alone ([`crate::body_admission`]): its
//! JSON values are counted, its numbers checked and its top-level `@context`
//! read without building it. A [`JsonLd`] body is held as a [`SubmittedBody`]
//! until its context is admitted, then decoded straight from the text into its
//! domain type under the core term aliases of that context. No handler keeps a
//! request body as an untyped JSON tree: every endpoint names the typed model
//! its body is.

use crate::{
    admitted_payload::AdmittedPayload,
    body_admission::{AdmittedBody, TopLevel, admit_request_body},
    request_decode_bounds::{ReadRefusal, RequestDecodeBounds, read_within},
    submitted_body::SubmittedBody,
};
use andromeda_failure_classification::classified_report::ClassifiedReport;
use andromeda_http_response::{extraction_rejection::ExtractorRejection, problem_response::ProblemResponse};
use andromeda_jsonld::user_context_admission::SubmittedContext;
use andromeda_ngsi_ld_model::request_body::RequestBody;
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
use axum::{
    extract::{FromRequest, Request},
    http::Uri,
};

/// Axum extractor for NGSI-LD JSON-LD request bodies decoded into a domain type.
///
/// Validates the `Content-Type` header against the supported NGSI-LD media types
/// (`application/json`, `application/ld+json`, `application/merge-patch+json`),
/// extracts and merges `@context` values from the body when present, and
/// holds the admitted text until the context is admitted. The body is then
/// decoded, its `@context` member skipped, straight from its text into `T`,
/// each member read as the core term the context says it stands for, so an
/// unretrievable or refused context answers before the body is judged
/// (clauses 5.5.4 and 5.5.7).
pub struct JsonLd<T> {
    /// The request body, decoded into `T` once its context is admitted.
    pub body: SubmittedBody<T>,
    /// The context the request named in its body or `Link` header, admitted
    /// before anything is read under it.
    pub context: SubmittedContext,
}

impl<S, T> FromRequest<S> for JsonLd<T>
where
    S: Send + Sync,
    T: RequestBody + Send + 'static,
{
    type Rejection = ExtractorRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        admit_request_body(
            req,
            state,
            TopLevel::Document,
            |AdmittedBody {
                 text,
                 context,
                 embedded,
                 uri,
                 blocking_decode,
                 decode_bounds,
             }| {
                let context = SubmittedContext::new(context, embedded);
                Ok(JsonLd {
                    body: SubmittedBody::new(text, uri, blocking_decode, decode_bounds, T::HELD_MEMBERS, move |text, reading, uri| {
                        read_request_body::<T>(text, reading, uri, decode_bounds)
                    }),
                    context,
                })
            },
        )
        .await
    }
}

/// Read the admitted request body `text` as a `T` through `reading`, within
/// `decode_bounds` as `T` declares, a body that does not decode refused as
/// `BadRequestData` naming the member it failed at.
///
/// # Errors
///
/// Returns the `BadRequestData` of a body that does not decode, and the
/// clause 6.3.2 `RequestEntityTooLarge` of an entity the reading found over
/// its value limit, as the count of the entity refuses it.
fn read_request_body<T: RequestBody>(
    text: &AdmittedPayload,
    reading: ContextReading<'_>,
    uri: &Uri,
    decode_bounds: Option<RequestDecodeBounds>,
) -> Result<T, ProblemResponse> {
    read_within::<T>(decode_bounds, text, reading).map_err(|refusal| {
        let error_type = match refusal {
            ReadRefusal::Undecodable(_) => NgsiLdErrorType::BadRequestData,
            ReadRefusal::OverBudget(_) => NgsiLdErrorType::RequestEntityTooLarge,
        };
        ProblemResponse::classified(ClassifiedReport::public(error_type, refusal.to_string()), uri.clone())
    })
}

#[cfg(test)]
mod base_context_tests;
#[cfg(test)]
mod identifier_refusal_tests;
#[cfg(test)]
mod redefined_member_tests;
#[cfg(test)]
mod tests;
