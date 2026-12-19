//! The requests a broker forwarded to a context source, checked against the operation a test expects among them.
//!
//! The expected operation is the one expectation of a script answering as the source's API root. Each request the
//! source received is replayed through the script, which reports whether one of them carried the operation. A request
//! is compared in the script's canonical form, under the `@context` it names (clause 6.3.5), so two spellings of one
//! request compare equal. [`Strictness::Partial`] lets the expected body be a JSON subset of the body received, so a
//! test names only the members it pins; [`Strictness::Exact`] asks for equal bodies and the same query parameters, so
//! a member the broker should leave out is pinned as absent.

use bytes::Bytes;
use http::StatusCode;
use ngsi_ld::{
    http::{ApiEndpoint, ApiEndpointError},
    scripted::{Answer, Answerable, Expectation, Script, ScriptError, Strictness, UncheckedAnswer, Unmatched, Unmet},
};
use url::Url;
use wiremock::Request;

/// Why the expected operation was not among the forwarded requests.
#[derive(Debug, thiserror::Error)]
pub enum ForwardedOperationError {
    /// The source's API root is not an endpoint the script can answer as.
    #[error("the API root of the source is not an endpoint")]
    Endpoint(#[from] ApiEndpointError),
    /// The expected operation does not build its request.
    #[error("the expected operation cannot be scripted")]
    Script(#[from] ScriptError),
    /// A received request is not a request the script can be handed.
    #[error("a received request cannot be replayed")]
    Replay(#[from] http::Error),
    /// No received request carried the expected operation.
    #[error("no forwarded request carried the expected operation")]
    Unmet {
        /// What the script reports.
        #[source]
        unmet: Unmet,
        /// The requests replayed, as the script received them, so a failure shows what the broker sent.
        received: Vec<http::Request<Bytes>>,
    },
}

/// Requires that one of `received`, the requests a source whose API root is `api_root` received, carries `operation`
/// as `strictness` compares them.
///
/// # Errors
///
/// Returns [`ForwardedOperationError::Unmet`] when none carries it, and the other variants when the operation or a
/// request cannot be put through the script.
pub fn expect_forwarded<O: Answerable>(api_root: Url, operation: &O, strictness: Strictness, received: &[Request]) -> Result<(), ForwardedOperationError> {
    // The mock server answers the broker; the script only matches, so what it would answer is never sent.
    let unsent = UncheckedAnswer::builder().status(StatusCode::NO_CONTENT).build();
    let script = Script::builder()
        .endpoint(ApiEndpoint::builder().base_url(api_root).build()?)
        .unmatched(Unmatched::Tolerated)
        .expectation(Expectation::of(operation).answer(Answer::unchecked(unsent)).strictness(strictness))
        .build()?;
    for request in received {
        drop(script.respond(&replayed(request)?));
    }
    script.verify().map_err(|unmet| ForwardedOperationError::Unmet {
        unmet,
        received: script.received(),
    })
}

/// `request` as the script takes it: its method, URI, headers and body.
fn replayed(request: &Request) -> Result<http::Request<Bytes>, http::Error> {
    let mut replayed = http::Request::builder().method(request.method.clone()).uri(request.url.as_str());
    for (name, value) in &request.headers {
        replayed = replayed.header(name, value);
    }
    replayed.body(Bytes::copy_from_slice(&request.body))
}

#[cfg(test)]
mod tests {
    use crate::forwarded_operation::{ForwardedOperationError, expect_forwarded};
    use googletest::prelude::*;
    use http::{HeaderMap, HeaderValue, Method, header};
    use iri_rs::iri;
    use ngsi_ld::{
        http::operation::UpdateSubscription,
        model::DatasetId,
        scripted::Strictness,
        subscription::{SubscriptionFragment, SubscriptionId},
    };
    use std::result::Result as StdResult;
    use url::{ParseError, Url};
    use wiremock::Request;

    /// The API root of a source beneath the prefix `s1`.
    fn api_root() -> StdResult<Url, ParseError> {
        Url::parse("http://source.test/s1/ngsi-ld/v1/")
    }

    /// A PATCH of the subscription copy `urn:ngsi-ld:Subscription:copy` with `body`, as a source receives it.
    fn patch(body: &str) -> StdResult<Request, ParseError> {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        Ok(Request {
            url: Url::parse("http://source.test/s1/ngsi-ld/v1/subscriptions/urn:ngsi-ld:Subscription:copy")?,
            method: Method::PATCH,
            headers,
            body: body.as_bytes().to_vec(),
        })
    }

    #[gtest]
    fn a_forwarded_update_carrying_the_expected_members_among_others_is_found() -> Result<()> {
        let copy = SubscriptionId::from(iri!("urn:ngsi-ld:Subscription:copy"));
        let fragment = SubscriptionFragment::builder().description("narrowed").build()?;
        let update = UpdateSubscription::builder().id(&copy).fragment(&fragment).build();
        let received = [patch(r#"{"description":"narrowed","throttling":5}"#)?];
        verify_that!(expect_forwarded(api_root()?, &update, Strictness::Partial, &received), ok(anything()))
    }

    #[gtest]
    fn a_forwarded_update_with_another_value_is_not_the_expected_one() -> Result<()> {
        let copy = SubscriptionId::from(iri!("urn:ngsi-ld:Subscription:copy"));
        let fragment = SubscriptionFragment::builder().dataset_ids([DatasetId::DefaultInstance]).build()?;
        let update = UpdateSubscription::builder().id(&copy).fragment(&fragment).build();
        let received = [patch(r#"{"datasetId":["urn:ngsi-ld:Dataset:other"]}"#)?];
        verify_that!(
            expect_forwarded(api_root()?, &update, Strictness::Partial, &received),
            err(predicate(|error: &ForwardedOperationError| matches!(
                error,
                ForwardedOperationError::Unmet { .. }
            )))
        )
    }

    #[gtest]
    fn an_exact_match_refuses_a_member_the_expectation_leaves_out() -> Result<()> {
        let copy = SubscriptionId::from(iri!("urn:ngsi-ld:Subscription:copy"));
        let fragment = SubscriptionFragment::builder().description("narrowed").build()?;
        let update = UpdateSubscription::builder().id(&copy).fragment(&fragment).build();
        let received = [patch(r#"{"description":"narrowed","throttling":5}"#)?];
        verify_that!(expect_forwarded(api_root()?, &update, Strictness::Exact, &received), err(anything()))
    }
}
