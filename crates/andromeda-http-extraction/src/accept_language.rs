//! `Accept-Language` read as the clause 4.15 language filter.
//!
//! NGSI-LD carries the language filter in the `lang` parameter only, and RFC
//! 9110 section 12.5.4 lets a server ignore `Accept-Language`, which is what a
//! conformant broker does: browsers send the header on every request, and a
//! request without `lang` is answered with whole `languageMap`s. Under the
//! `accept_language` extension the operations whose `lang` converts the
//! `LanguageProperty` Attributes of Entities read the header in its place.
//! `AcceptLanguageGuard` decodes it once, before the handler, and keeps the
//! filter as an `AcceptedLanguage` request extension for the language
//! extractor to hand over when no `lang` names one; `VaryOnLanguage` marks every answer
//! of such an operation, a refusal of the header included, as varying on it.

use crate::addressed_uri::addressed_request_uri;
use andromeda_http_headers::language::{LanguageFilter, LanguageFilterError};
use andromeda_http_middleware::{
    exchange_hook::{ExchangeHook, ExchangeHookLayer},
    request_guard::{RequestGuard, RequestGuardLayer},
};
use andromeda_http_response::request_refusal::RequestRefusal;
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use axum::{
    http::{
        HeaderValue,
        Request,
        Response as HttpResponse,
        header::{ACCEPT_LANGUAGE, VARY},
    },
    response::{IntoResponse, Response},
    routing::MethodRouter,
};
use thiserror::Error;
use tower::ServiceBuilder;

/// The `Vary` member a response chosen by `Accept-Language` names.
static VARY_ON_LANGUAGE: HeaderValue = HeaderValue::from_static("accept-language");

/// Whether an operation whose `lang` converts `LanguageProperty` Attributes
/// reads `Accept-Language` in its absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceptLanguageReading {
    /// The header stands in for an absent `lang`, and the response varies on it.
    Honoured,
    /// The header is ignored, as a conformant broker ignores it.
    Ignored,
}

impl AcceptLanguageReading {
    /// The route of an operation whose `lang` converts `LanguageProperty`
    /// Attributes, with `Accept-Language` read before its handler when the
    /// header is honoured.
    pub fn negotiate<S>(self, route: MethodRouter<S>) -> MethodRouter<S>
    where
        S: Clone + Send + Sync + 'static,
    {
        match self {
            AcceptLanguageReading::Honoured => route.layer(
                ServiceBuilder::new()
                    .layer(ExchangeHookLayer::new(VaryOnLanguage))
                    .layer(RequestGuardLayer::new(AcceptLanguageGuard)),
            ),
            AcceptLanguageReading::Ignored => route,
        }
    }
}

/// The language filter a request's `Accept-Language` header named.
#[derive(Debug, Clone)]
pub(crate) struct AcceptedLanguage(pub(crate) LanguageFilter);

/// An `Accept-Language` header that is not a language preference list.
#[derive(Debug, Error)]
#[error("the accept-language header is not a language preference list: {0}")]
struct InvalidAcceptLanguage(#[source] LanguageFilterError);

impl RequestRefusal for InvalidAcceptLanguage {
    fn error_type(&self) -> NgsiLdErrorType {
        NgsiLdErrorType::BadRequestData
    }
}

/// Decodes `Accept-Language` into an [`AcceptedLanguage`] request extension.
///
/// A header naming no language leaves the request without a filter. A header
/// that is not a preference list is refused as `BadRequestData`, as an
/// unparsable `lang` is.
#[derive(Clone, Copy, Debug, Default)]
struct AcceptLanguageGuard;

impl RequestGuard for AcceptLanguageGuard {
    fn admit<B>(&self, mut request: Request<B>) -> Result<Request<B>, Response> {
        match LanguageFilter::from_header_values(request.headers().get_all(ACCEPT_LANGUAGE)) {
            Ok(filter) => {
                if let Some(filter) = filter {
                    request.extensions_mut().insert(AcceptedLanguage(filter));
                }
                Ok(request)
            }
            Err(error) => Err(InvalidAcceptLanguage(error).into_problem(addressed_request_uri(&request)).into_response()),
        }
    }
}

/// Marks a response as varying on `Accept-Language` (RFC 9110 section
/// 12.5.5), whether the header selected it or was refused.
#[derive(Clone, Copy, Debug, Default)]
struct VaryOnLanguage;

impl ExchangeHook for VaryOnLanguage {
    type Carried = ();

    fn on_request<B>(&self, _request: &mut Request<B>) {}

    fn on_response<B>((): (), response: &mut HttpResponse<B>) {
        response.headers_mut().append(VARY, VARY_ON_LANGUAGE.clone());
    }
}

#[cfg(test)]
mod tests {
    use crate::{accept_language::AcceptLanguageReading, language::LanguageNegotiation};
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::{HeaderValue, Request, StatusCode, header::VARY},
        response::Response,
        routing::get,
    };
    use tower::ServiceExt;

    /// The language list the handler was handed, or `none`.
    async fn echo_language(LanguageNegotiation(filter): LanguageNegotiation) -> String {
        filter.map_or_else(
            || "none".to_owned(),
            |filter| filter.to_header_value().expect("a header value").to_str().expect("text").to_owned(),
        )
    }

    async fn send(reading: AcceptLanguageReading, headers: &[(&'static str, &'static str)]) -> Response {
        let router = Router::new().route("/entities", reading.negotiate(get(echo_language)));
        let request = headers
            .iter()
            .fold(Request::builder().uri("/entities"), |builder, (name, value)| builder.header(*name, *value))
            .body(Body::empty())
            .expect("a request");
        router.oneshot(request).await.expect("a response")
    }

    async fn body_text(response: Response) -> String {
        String::from_utf8(to_bytes(response.into_body(), usize::MAX).await.expect("a body").to_vec()).expect("utf-8")
    }

    fn varies_on_language(response: &Response) -> bool {
        response
            .headers()
            .get_all(VARY)
            .iter()
            .any(|value| value == HeaderValue::from_static("accept-language"))
    }

    #[tokio::test]
    async fn an_honoured_header_reaches_the_handler_as_the_language_filter() {
        let response = send(AcceptLanguageReading::Honoured, &[("accept-language", "fr-CH, fr;q=0.9, en;q=0.8")]).await;
        pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
        assert!(varies_on_language(&response));
        pretty_assertions::assert_eq!(body_text(response).await, "fr-CH,fr;q=0.9,en;q=0.8");
    }

    /// RFC 9110 section 12.5.5: the selection depends on the header whether or
    /// not this request carried it, so a cache must key on it either way.
    #[tokio::test]
    async fn a_response_varies_on_the_header_when_the_request_carries_none() {
        let response = send(AcceptLanguageReading::Honoured, &[]).await;
        assert!(varies_on_language(&response));
        pretty_assertions::assert_eq!(body_text(response).await, "none");
    }

    #[tokio::test]
    async fn a_header_naming_no_language_leaves_the_request_unfiltered() {
        let response = send(AcceptLanguageReading::Honoured, &[("accept-language", " , ")]).await;
        pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
        pretty_assertions::assert_eq!(body_text(response).await, "none");
    }

    #[tokio::test]
    async fn an_unparsable_header_is_bad_request_data() {
        let response = send(AcceptLanguageReading::Honoured, &[("accept-language", "en_US")]).await;
        pretty_assertions::assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(varies_on_language(&response));
        let body = body_text(response).await;
        assert!(body.contains("https://uri.etsi.org/ngsi-ld/errors/BadRequestData"), "{body}");
        assert!(body.contains("the accept-language header is not a language preference list"), "{body}");
    }

    #[tokio::test]
    async fn an_ignored_header_neither_filters_nor_varies_the_response() {
        let response = send(AcceptLanguageReading::Ignored, &[("accept-language", "en_US")]).await;
        pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
        assert!(!varies_on_language(&response));
        pretty_assertions::assert_eq!(body_text(response).await, "none");
    }
}
