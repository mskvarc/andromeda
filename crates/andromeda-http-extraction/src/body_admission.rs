//! Admitting an NGSI-LD request body from its text alone.
//!
//! Every body extractor applies the same preconditions before it decodes
//! anything: clauses 6.3.4 and 6.3.5 on the headers, the JSON value limit and
//! the number range on the text, and the clause 6.3.5 rules on the top-level
//! `@context`. The values are counted, the numbers checked, the context read
//! and a `@context` embedded below the top level looked for in one walk over
//! the text ([`crate::body_text`]) that builds nothing, and the body is handed
//! on as its text, decoded straight into its domain type once its context was
//! admitted.

use crate::{
    addressed_uri::addressed_request_uri,
    admitted_payload::AdmittedPayload,
    blocking_decode::{BlockingDecodePolicy, decode_payload},
    body_admission_refusal::BodyAdmissionRefusal,
    body_text::BodyText,
    classification::classify_context_link_error,
    content_kind::{ContentKind, admit_content_kind},
    content_length_precondition::{ContentLengthPreconditionError, declared_body_length},
    json_value_budget::RequestJsonValueBudgetExceeded,
    not_json_document::NotJsonDocument,
    request_decode_bounds::RequestDecodeBounds,
    request_json_value_limit::RequestJsonValueLimit,
    request_links::{PayloadCarrier, RequestLinks},
    request_payload::buffer_payload,
};
use andromeda_http_response::{extraction_rejection::ExtractorRejection, problem_response::ProblemResponse, request_refusal::RequestRefusal};
use andromeda_jsonld::{context_spec::ContextSpec, request_context::RequestContext};
use andromeda_ngsi_ld_number::json_value::text_admission::LimitedTextRefusal;
use andromeda_ngsi_ld_representation::embedded_context_admission::EmbeddedContext;
use axum::{body::Bytes, extract::Request, http::Uri};
use iri_rs::IriBuf;

/// A request body that passed the NGSI-LD body preconditions, with its
/// `@context` read.
pub(crate) struct AdmittedBody {
    /// The payload as received, its text admitted.
    pub(crate) text: AdmittedPayload,
    /// The extracted context specification from the body and/or Link header.
    pub(crate) context: ContextSpec,
    /// The first `@context` the body embedded below a document's top level
    /// (clause 5.5.7), which the user `@context` admission refuses.
    pub(crate) embedded: Option<EmbeddedContext>,
    /// The request URI, the `instance` of any later rejection.
    pub(crate) uri: Uri,
    /// How the body is decoded beside the executor once its context was
    /// admitted, when the stack published it.
    pub(crate) blocking_decode: Option<BlockingDecodePolicy>,
    /// The most positions a geometry of the body may hold, when the stack
    /// published it.
    pub(crate) decode_bounds: Option<RequestDecodeBounds>,
}

/// What the top level of a body is read as, which decides who refuses an
/// empty array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TopLevel {
    /// One document, a JSON object: an empty array is refused here as no
    /// document at all.
    Document,
    /// A batch, a JSON array of items, whose reader refuses an empty one in
    /// the words of what the items are.
    Batch,
}

/// Apply every NGSI-LD body precondition to `req` (clauses 6.3.4 and 6.3.5,
/// the JSON value limit and the number range), read its `@context`, and hand
/// the admitted body, whose top level is read as `top_level`, to `finish`, on
/// the blocking pool when the payload is large.
///
/// # Errors
///
/// Returns the refusal of the first precondition the request fails, or of
/// `finish`.
pub(crate) async fn admit_request_body<S: Send + Sync, T: Send + 'static>(
    req: Request,
    state: &S,
    top_level: TopLevel,
    finish: impl FnOnce(AdmittedBody) -> Result<T, ExtractorRejection> + Send + 'static,
) -> Result<T, ExtractorRejection> {
    read_body(req, state).await?.decode(top_level, finish).await
}

/// A request body that passed the clause 6.3.4 and 6.3.5 header
/// preconditions and was read in full, not yet parsed.
struct ReadBody {
    /// The payload as received.
    bytes: Bytes,
    /// The representation the request announced.
    content_kind: ContentKind,
    /// Where the payload's context is named.
    carrier: PayloadCarrier,
    /// The context `Link` the request carried, read before the body.
    link_context: Option<IriBuf>,
    /// The request URI, the `instance` of any later rejection.
    uri: Uri,
    /// The most JSON values the payload may hold, when the stack published it.
    value_limit: Option<RequestJsonValueLimit>,
    /// The most positions a geometry of the payload may hold, when the stack
    /// published it.
    decode_bounds: Option<RequestDecodeBounds>,
    /// How the payload is decoded beside the executor, when the stack
    /// published it.
    blocking_decode: Option<BlockingDecodePolicy>,
}

impl ReadBody {
    /// Admit the payload, then hand the admitted body to `finish`, all of it
    /// on the blocking pool when the payload is large.
    ///
    /// # Errors
    ///
    /// Returns the refusal of [`ReadBody::admit`] or of `finish`, and an
    /// `InternalError` when the blocking task fails.
    async fn decode<T: Send + 'static>(
        self,
        top_level: TopLevel,
        finish: impl FnOnce(AdmittedBody) -> Result<T, ExtractorRejection> + Send + 'static,
    ) -> Result<T, ExtractorRejection> {
        let uri = self.uri.clone(); // clone: the closure moves the body, so the failure path keeps its own copy of the URI
        let blocking_decode = self.blocking_decode.clone();
        decode_payload(blocking_decode.as_ref(), self.bytes.len(), move || self.admit(top_level).and_then(finish))
            .await
            .map_err(|failure| ExtractorRejection::Classified(ProblemResponse::classified(failure.report(), uri.clone())))?
    }

    /// Count the payload's values against the request limit, check its
    /// numbers, and read its `@context`, all in one walk over its text, its
    /// top level read as `top_level`.
    fn admit(self, top_level: TopLevel) -> Result<AdmittedBody, ExtractorRejection> {
        let ReadBody {
            bytes,
            content_kind,
            carrier,
            link_context,
            uri,
            value_limit,
            decode_bounds,
            blocking_decode,
        } = self;
        // Counted before anything is built, so a payload of too many values
        // costs its bytes and nothing more.
        let (read, admitted) = BodyText::admit(&bytes, value_limit);
        let admitted = admitted.map_err(|refusal| match refusal {
            LimitedTextRefusal::OverLimit(exceeded) => {
                let refusal = RequestJsonValueBudgetExceeded::from(exceeded.limit);
                ExtractorRejection::Classified(ProblemResponse::classified(refusal.report(), uri.clone()))
            }
            LimitedTextRefusal::Refused(refusal) => BodyAdmissionRefusal::from(refusal).into_rejection(uri.clone()),
        })?;
        let (envelope, embedded) = read.into_parts().map_err(|error| NotJsonDocument(error).into_rejection(uri.clone()))?;

        // An empty array is no document; a batch reader refuses it as an
        // empty array of the items it reads.
        match top_level {
            TopLevel::Document if envelope.is_empty_array() => return Err(BodyAdmissionRefusal::EmptyArray.into_rejection(uri)),
            TopLevel::Document | TopLevel::Batch => {}
        }

        // Clause 6.3.21: a profile `Link` announcing the payload's NGSI-LD
        // version is read by the `PayloadProfile` extractor. This broker
        // interprets every version the clause 4.3.6.8 tables describe, so no
        // amendment of the payload is needed for it to be accepted here.
        // Clause 6.3.5: an application/json body must not carry @context.
        if matches!(content_kind, ContentKind::Json) && envelope.has_context() {
            return Err(BodyAdmissionRefusal::ContextInJsonBody.into_rejection(uri));
        }

        if !envelope.contexts_are_well_formed() {
            return Err(BodyAdmissionRefusal::MalformedContext.into_rejection(uri));
        }

        // The context is carried by the spec; the member is skipped when the
        // body is decoded into its domain type.
        let context = match carrier {
            PayloadCarrier::LdJsonBody => ContextSpec::from_body(
                envelope
                    .into_body_context()
                    .map_err(|error| BodyAdmissionRefusal::from(error).into_rejection(uri.clone()))?,
            ),
            PayloadCarrier::LinkHeader => ContextSpec::from_request(link_context.map_or(RequestContext::Default, RequestContext::Link)),
        };

        Ok(AdmittedBody {
            text: AdmittedPayload::new(bytes, admitted),
            context,
            embedded,
            uri,
            blocking_decode,
            decode_bounds,
        })
    }
}

/// Apply the clause 6.3.4 and 6.3.5 request preconditions and read the body.
async fn read_body<S: Send + Sync>(req: Request, state: &S) -> Result<ReadBody, ExtractorRejection> {
    let uri = addressed_request_uri(&req);
    // Clause 6.3.4: the payload length is checked before the payload is
    // looked at, so an absent Content-Length is the bare 411 the clause
    // requires rather than a decoding failure.
    let declared = declared_body_length(req.headers(), req.extensions()).map_err(|error| error.into_rejection(uri.clone()))?;
    let content_kind = admit_content_kind(req.headers(), req.method())?;

    // Clause 6.3.5: an `application/ld+json` body names its context itself and
    // refuses a context `Link` beside it; any other body is read against the
    // one context `Link` the request carries, or none. The headers are read
    // before the body is consumed.
    let carrier = match content_kind {
        ContentKind::LdJson => PayloadCarrier::LdJsonBody,
        ContentKind::Json | ContentKind::MergePatchJson => PayloadCarrier::LinkHeader,
    };
    let (mut parts, body) = req.into_parts();
    let link_context = RequestLinks::of(&mut parts)
        .and_then(|links| links.context_for(carrier))
        .map_err(|error| ExtractorRejection::Classified(ProblemResponse::classified(classify_context_link_error(&error), uri.clone())))?;
    let value_limit = parts.extensions.get::<RequestJsonValueLimit>().copied();
    let decode_bounds = parts.extensions.get::<RequestDecodeBounds>().copied();
    let blocking_decode = parts.extensions.get::<BlockingDecodePolicy>().cloned();
    let req = Request::from_parts(parts, body);

    let bytes = buffer_payload(req, state, declared, uri.clone()).await?;

    // A declared length the payload did not carry leaves clause 5.5.4 with
    // no JSON document to read, which is the refusal the `Content-Length`
    // precondition already owns.
    if bytes.is_empty() {
        return Err(ContentLengthPreconditionError::Empty.into_rejection(uri));
    }

    Ok(ReadBody {
        bytes,
        content_kind,
        carrier,
        link_context,
        uri,
        value_limit,
        decode_bounds,
        blocking_decode,
    })
}

#[cfg(test)]
mod allocation_tests;
