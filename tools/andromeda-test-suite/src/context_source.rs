//! A context source of one test: a server the test registers with a broker and stubs the answers of.
//!
//! The broker forwards to the source what its registration matches, other tests' requests included. A discovery of
//! types or attributes goes to every registration of the tenant supporting it (clauses 5.7.5 to 5.7.11), and a
//! request that names an entity id but no entity type matches every registration whose entity information names a
//! type and neither an id nor an idPattern (clause 5.12). Every read of what the source received therefore leaves a
//! discovery of types or attributes out, below whatever prefix the registration's endpoint names, and counts entity
//! paths only, except the read of discoveries a test in a tenant of its own makes and the journal, which holds every
//! request. Every wait names the requests it waits for.
//!
//! A dropped source releases its port, and the kernel can hand that port to another test's server at once. The
//! broker then forwards to that server whatever matches a registration still naming the port, so a source lives as
//! long as every registration that names it.

use crate::{
    api_resource::API_ROOT,
    callback_server::{CallbackError, CallbackServer},
    eventually::{Arrivals, Poll, TimedOut, delivery_deadline, eventually},
    source_request::SourceRequest,
};
use http::Method;
use url::Url;
use wiremock::{Match, Mock, MockBuilder, Request, ResponseTemplate};

/// The resources of the discovery operations a broker forwards to every source of the tenant (clauses 5.7.5 to
/// 5.7.11).
const DISCOVERY_RESOURCES: [&str; 2] = ["types", "attributes"];

/// Whether `path` is a discovery of types or attributes, below whatever prefix the registration's endpoint names.
fn is_discovery(path: &str) -> bool {
    path.split_once(API_ROOT)
        .is_some_and(|(_, resource)| resource.split('/').next().is_some_and(|first| DISCOVERY_RESOURCES.contains(&first)))
}

/// Why the source could not start or be read.
#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    /// The server could not start or does not serve yet.
    #[error(transparent)]
    Server(#[from] CallbackError),
    /// The awaited request did not arrive.
    #[error(transparent)]
    TimedOut(#[from] TimedOut<Arrivals>),
    /// An answer sequence must hold at least one answer.
    #[error("an answer sequence holds no answer")]
    NoAnswer,
    /// A path pattern is not a regular expression.
    #[error("a path pattern is not a regular expression")]
    Pattern(#[source] regex::Error),
}

/// A context source of one test.
#[derive(Debug)]
pub struct ContextSource {
    /// The server the broker forwards to.
    server: CallbackServer,
}

impl ContextSource {
    /// A source that serves from the start, answering 404 to every request no stub matches.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError`] when the server cannot start.
    pub async fn start() -> Result<ContextSource, SourceError> {
        Ok(ContextSource {
            server: CallbackServer::start().await?,
        })
    }

    /// A source that closes every connection unanswered until [`start_serving`](Self::start_serving), as a source
    /// that is not running yet.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError`] when the server cannot listen.
    pub fn refusing() -> Result<ContextSource, SourceError> {
        Ok(ContextSource {
            server: CallbackServer::refusing()?,
        })
    }

    /// The source answering from now on, with nothing recorded of what it refused.
    pub async fn start_serving(self) -> ContextSource {
        ContextSource {
            server: self.server.start_serving().await,
        }
    }

    /// The registration endpoint of the source, `http://<callback host>:<port>/<prefix>`, as the brokers reach it.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] when `prefix` breaks the URL.
    pub fn endpoint(&self, prefix: &str) -> Result<Url, SourceError> {
        Ok(self.server.url(prefix)?)
    }

    /// The API root of the source beneath `prefix`, `http://<callback host>:<port>/<prefix>/ngsi-ld/v1/`, below which
    /// the broker sends the requests it forwards (clause 4.3.6).
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] when `prefix` breaks the URL.
    pub fn api_root(&self, prefix: &str) -> Result<Url, SourceError> {
        Ok(self.server.url(&format!("{}{API_ROOT}", prefix.trim_end_matches('/')))?)
    }

    /// The registration endpoint of the source at its root, `http://<callback host>:<port>/`, for a test with one
    /// registration.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] when the callback host breaks the URL.
    pub fn root_endpoint(&self) -> Result<Url, SourceError> {
        self.endpoint("/")
    }

    /// Mounts `mock`.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves.
    pub async fn mount(&self, mock: Mock) -> Result<(), SourceError> {
        self.server.server()?.register(mock).await;
        Ok(())
    }

    /// Answers the requests `given` matches with `answers` in turn: each answer once, and the last for every request
    /// after it.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::NoAnswer`] for an empty sequence, and [`SourceError::Server`] before the source serves.
    pub async fn answer_in_turn(&self, given: impl Fn() -> MockBuilder, answers: Vec<ResponseTemplate>) -> Result<(), SourceError> {
        let count = answers.len();
        if count == 0 {
            return Err(SourceError::NoAnswer);
        }
        let server = self.server.server()?;
        for (index, answer) in answers.into_iter().enumerate() {
            let mock = given().respond_with(answer);
            let mock = if index + 1 < count { mock.up_to_n_times(1) } else { mock };
            server.register(mock).await;
        }
        Ok(())
    }

    /// Answers every `verb` request on `request_path` (beneath the source's root) with `answer`.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves.
    pub async fn answer(&self, verb: Method, request_path: &str, answer: ResponseTemplate) -> Result<(), SourceError> {
        self.answer_when(SourceRequest::new(verb, request_path), answer).await
    }

    /// Answers every request `request` describes with `answer`.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves.
    pub async fn answer_when(&self, request: SourceRequest, answer: ResponseTemplate) -> Result<(), SourceError> {
        self.mount(request.mock(answer)).await
    }

    /// Answers the next request `request` describes with `answer`, and those after it as before. A mock tried earlier wins,
    /// so `request` needs a priority before that of the standing answer.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves.
    pub async fn answer_once(&self, request: &SourceRequest, answer: ResponseTemplate) -> Result<(), SourceError> {
        self.mount(request.mock(answer).up_to_n_times(1)).await
    }

    /// Every `verb` request the source received on `request_path`, in arrival order.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves.
    pub async fn received_on(&self, verb: Method, request_path: &str) -> Result<Vec<Request>, SourceError> {
        Ok(self
            .received()
            .await?
            .into_iter()
            .filter(|request| request.method == verb && request.url.path() == request_path)
            .collect())
    }

    /// Every `verb` request on `request_path` once the source holds at least `count` of them, waiting up to the
    /// [`delivery_deadline`].
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::TimedOut`] when fewer than `count` arrive within the deadline.
    pub async fn wait_for_on(&self, verb: Method, request_path: &str, count: usize) -> Result<Vec<Request>, SourceError> {
        eventually(delivery_deadline(), || {
            let verb = verb.clone();
            async move {
                match self.received_on(verb, request_path).await {
                    Ok(received) if received.len() >= count => Poll::Ready(Ok(received)),
                    Ok(received) => Poll::Pending(Arrivals {
                        held: received.len(),
                        awaited: count,
                    }),
                    Err(error) => Poll::Ready(Err(error)),
                }
            }
        })
        .await?
    }

    /// Every request on an entity path that `request` describes and the source received, in arrival order.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves, and [`SourceError::Pattern`] for a path pattern
    /// that is not a regular expression.
    pub async fn received_matching(&self, request: &SourceRequest) -> Result<Vec<Request>, SourceError> {
        request.select(self.received().await?)
    }

    /// Every discovery of types or attributes that `request` describes and the source received, in arrival order.
    ///
    /// Only a test whose tenant is its own counts these: in a shared tenant the source also receives the discovery
    /// requests of every other test.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves, and [`SourceError::Pattern`] for a path pattern
    /// that is not a regular expression.
    pub async fn received_discoveries_matching(&self, request: &SourceRequest) -> Result<Vec<Request>, SourceError> {
        let discoveries = self
            .server
            .received()
            .await?
            .into_iter()
            .filter(|received| is_discovery(received.url.path()))
            .collect();
        request.select(discoveries)
    }

    /// Every request `request` describes once the source holds at least `count` of them, waiting up to the
    /// [`delivery_deadline`].
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::TimedOut`] when fewer than `count` arrive within the deadline.
    pub async fn wait_for_matching(&self, request: &SourceRequest, count: usize) -> Result<Vec<Request>, SourceError> {
        eventually(delivery_deadline(), || async move {
            match self.received_matching(request).await {
                Ok(received) if received.len() >= count => Poll::Ready(Ok(received)),
                Ok(received) => Poll::Pending(Arrivals {
                    held: received.len(),
                    awaited: count,
                }),
                Err(error) => Poll::Ready(Err(error)),
            }
        })
        .await?
    }

    /// Every request the source received on an entity path, in arrival order.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves.
    pub async fn received(&self) -> Result<Vec<Request>, SourceError> {
        Ok(self
            .server
            .received()
            .await?
            .into_iter()
            .filter(|request| !is_discovery(request.url.path()))
            .collect())
    }

    /// Every request the source received, discoveries of types or attributes included, in arrival order.
    ///
    /// In a shared tenant this holds the discoveries of every other test, so a test reads from it only what every
    /// request the broker sends must meet.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves.
    pub async fn journal(&self) -> Result<Vec<Request>, SourceError> {
        Ok(self.server.received().await?)
    }

    /// Every request on an entity path that `matcher` matches, in arrival order.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Server`] before the source serves.
    pub async fn received_matched(&self, matcher: &impl Match) -> Result<Vec<Request>, SourceError> {
        Ok(matched(matcher, self.received().await?))
    }

    /// Every request on an entity path that `matcher` matches once the source holds at least `count` of them, waiting
    /// up to the [`delivery_deadline`].
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::TimedOut`] when fewer than `count` arrive within the deadline.
    pub async fn wait_for_matched(&self, matcher: &impl Match, count: usize) -> Result<Vec<Request>, SourceError> {
        eventually(delivery_deadline(), || async move {
            match self.received_matched(matcher).await {
                Ok(received) if received.len() >= count => Poll::Ready(Ok(received)),
                Ok(received) => Poll::Pending(Arrivals {
                    held: received.len(),
                    awaited: count,
                }),
                Err(error) => Poll::Ready(Err(error)),
            }
        })
        .await?
    }
}

/// The requests of `received` that `matcher` matches, in their order.
fn matched(matcher: &impl Match, received: Vec<Request>) -> Vec<Request> {
    received.into_iter().filter(|request| matcher.matches(request)).collect()
}

#[cfg(test)]
mod tests {
    use crate::context_source::{is_discovery, matched};
    use googletest::prelude::*;
    use http::Method;
    use url::Url;
    use wiremock::{Request, matchers::path};

    fn get(url: &str) -> Result<Request> {
        Ok(Request {
            url: Url::parse(url)?,
            method: Method::GET,
            headers: http::HeaderMap::new(),
            body: Vec::new(),
        })
    }

    #[test]
    fn a_discovery_is_recognised_below_any_endpoint_prefix() {
        for path in [
            "/ngsi-ld/v1/types",
            "/ngsi-ld/v1/attributes",
            "/ngsi-ld/v1/types/urn:ngsi-ld:Vehicle",
            "/sources/abc/ngsi-ld/v1/attributes",
            "/sources/abc/ngsi-ld/v1/attributes/speed",
        ] {
            assert!(is_discovery(path), "{path}");
        }
    }

    #[test]
    fn an_entity_path_or_a_lookalike_resource_is_no_discovery() {
        for path in [
            "/sources/abc/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1",
            "/ngsi-ld/v1/entityOperations/query",
            "/ngsi-ld/v1/typesOfThings",
            "/sources/attributes",
            "/",
        ] {
            assert!(!is_discovery(path), "{path}");
        }
    }

    #[gtest]
    fn only_the_matched_requests_are_kept_in_arrival_order() -> Result<()> {
        let received = vec![
            get("http://source.test/a/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:a-1")?,
            get("http://source.test/b/my.csource.org:1026/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:b-1")?,
            get("http://source.test/a/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:a-1?attrs=speed")?,
        ];
        let kept = matched(&path("/a/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:a-1"), received);
        let urls: Vec<&str> = kept.iter().map(|request| request.url.as_str()).collect();
        verify_that!(
            urls,
            elements_are![
                eq(&"http://source.test/a/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:a-1"),
                eq(&"http://source.test/a/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:a-1?attrs=speed")
            ]
        )
    }
}
