//! What a request that renders a body fixes about the response it gets.
//!
//! A response names the context of the request it answers (clauses 5.2.3, 4.4
//! and 5.5.7), and a compound one through a wrapper hosted under the request's
//! `apiRoot` (clause 6.2, Annex C.8). A reading operation takes both from its
//! request together: the context from the one `Link` header clause 6.3.5
//! allows ([`ContextUrl`]), and the `apiRoot` the wrapper's URL is built on
//! ([`ApiRoot`]). Beside them it takes the most bytes a collection it answers
//! may render to, which the API assembly installs on every NGSI-LD request, so
//! no reading operation can write a page by a bound of its own. An operation
//! that renders nothing extracts none of them.

#![expect(clippy::absolute_paths, reason = "clippy reads a nested item of a grouped import as an inline path")]

use crate::{addressed_uri::addressed_uri, api_root::ApiRoot, context::ContextUrl};
use andromeda_failure_classification::{classified_report::ClassifiedReport, internal_failure_summary::InternalFailureSummary};
use andromeda_http_response::{extraction_rejection::ExtractorRejection, problem_response::ProblemResponse};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_render::page_ceiling::PageByteCeiling;
use axum::{extract::FromRequestParts, http::request::Parts};
use thiserror::Error;

/// The request context a reading operation's response names, the `apiRoot` a
/// hosted wrapper naming it is served under, and the ceiling a collection it
/// answers is held to.
pub struct ResponseContextRequest {
    /// The context the request named in its `Link` header (clause 6.3.5), or
    /// the core context alone.
    pub context: ContextSpec,
    /// The `apiRoot` the request is answered under (clause 6.2).
    pub api_root: ApiRoot,
    /// The most bytes one page of a collection the response answers may
    /// render to.
    pub ceiling: PageByteCeiling,
}

/// The request reached a reading operation without the page ceiling
/// installed: a wiring fault of the broker, never a client's.
#[derive(Debug, Error)]
#[error("the request carries no page byte ceiling; the API assembly installs one on every NGSI-LD request")]
struct PageCeilingNotInstalled;

/// The installed ceiling, or the internal error its absence is.
fn installed_ceiling(parts: &Parts) -> Result<PageByteCeiling, ExtractorRejection> {
    parts.extensions.get::<PageByteCeiling>().copied().ok_or_else(|| {
        let report = ClassifiedReport::internal(&PageCeilingNotInstalled, InternalFailureSummary::RESPONSE_RENDERING);
        ExtractorRejection::Classified(ProblemResponse::classified(report, addressed_uri(parts)))
    })
}

impl<S> FromRequestParts<S> for ResponseContextRequest
where
    S: Send + Sync,
{
    type Rejection = ExtractorRejection;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<ResponseContextRequest, ExtractorRejection> {
        let ceiling = installed_ceiling(parts)?;
        let ContextUrl(context) = ContextUrl::from_request_parts(parts, state).await?;
        let api_root = ApiRoot::from_request_parts(parts, state).await?;
        Ok(ResponseContextRequest { context, api_root, ceiling })
    }
}

#[cfg(test)]
mod tests {
    use crate::response_context_request::ResponseContextRequest;
    use andromeda_jsonld::{context_spec::ContextSpec, request_context::RequestContext};
    use andromeda_ngsi_ld_render::page_ceiling::PageByteCeiling;
    use axum::{
        extract::FromRequestParts,
        http::{Request, StatusCode, request::Parts},
        response::IntoResponse,
    };

    /// The parts of a request to `authority`, with the page ceiling installed
    /// when `ceiling` is given.
    fn parts(authority: &str, ceiling: Option<PageByteCeiling>) -> Parts {
        let (mut parts, ()) = Request::builder()
            .uri("/ngsi-ld/v1/entities/urn:ngsi-ld:Entity:1")
            .header("host", authority)
            .body(())
            .expect("a valid request")
            .into_parts();
        if let Some(ceiling) = ceiling {
            parts.extensions.insert(ceiling);
        }
        parts
    }

    #[tokio::test]
    async fn a_request_without_a_link_names_the_core_context_under_its_own_origin() {
        let mut parts = parts("broker.example", Some(PageByteCeiling::new(64)));

        let Ok(ResponseContextRequest { context, api_root, ceiling }) = ResponseContextRequest::from_request_parts(&mut parts, &()).await else {
            panic!("the request context is read");
        };

        pretty_assertions::assert_eq!(context, ContextSpec::from_request(RequestContext::Default));
        pretty_assertions::assert_eq!(api_root.url().map(|url| url.as_str().to_owned()), Some("http://broker.example/".to_owned()));
        pretty_assertions::assert_eq!(ceiling, PageByteCeiling::new(64));
    }

    #[tokio::test]
    async fn an_authority_that_forms_no_origin_is_refused() {
        let mut parts = parts("broker.example:99999", Some(PageByteCeiling::new(64)));

        assert!(ResponseContextRequest::from_request_parts(&mut parts, &()).await.is_err());
    }

    #[tokio::test]
    async fn a_request_without_the_installed_ceiling_is_an_internal_error() {
        let mut parts = parts("broker.example", None);

        let Err(refused) = ResponseContextRequest::from_request_parts(&mut parts, &()).await else {
            panic!("a request without the ceiling is refused");
        };

        pretty_assertions::assert_eq!(refused.into_response().status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
