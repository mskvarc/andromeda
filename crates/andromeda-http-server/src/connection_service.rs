//! The service one accepted connection answers its requests with.
//!
//! Every request a connection carries passes the same steps around the
//! service the listener serves, outermost first: it counts as in flight on the
//! connection from its start until its response body is dropped; a
//! `Connection: close` its response carries is recorded against the
//! connection; the content an HTTP/1.x response leaves unread announces that
//! close; and an HTTP/1.x header section over the limit is refused before the
//! service sees the request. This module owns the order of the steps and the
//! future that runs them.

use crate::{
    announced_close::AnnouncedClose,
    connection_clock::{ActiveRequest, ConnectionClock},
    field_section::HeaderSectionPolicy,
    request_tracking::tracked,
    unread_content::UnreadContent,
};
use axum::{
    BoxError,
    body::{Body, Bytes, HttpBody},
    extract::ConnectInfo,
    http::Request,
    response::Response,
};
use pin_project::pin_project;
use std::{
    future::{self, Ready},
    pin::Pin,
    task::{Context, Poll, ready},
};
use tower::Service;
use typed_builder::TypedBuilder;

/// The service a listener serves, as one accepted connection runs it.
#[derive(Clone, TypedBuilder)]
pub(crate) struct ConnectionService<S, A> {
    /// The service the listener serves.
    inner: S,
    /// The peer the connection came from, handed to every request as its
    /// `ConnectInfo`.
    peer: A,
    /// The connection's phase, busy while any of its requests is in flight.
    clock: ConnectionClock,
    /// Whether a response on the connection announced its close.
    announcement: AnnouncedClose,
    /// What the listener refuses of a request's header section.
    header_section: HeaderSectionPolicy,
}

impl<S, A, B> Service<Request<B>> for ConnectionService<S, A>
where
    S: Service<Request<Body>, Response = Response>,
    A: Copy + Send + Sync + 'static,
    B: HttpBody<Data = Bytes> + Send + Unpin + 'static,
    B::Error: Into<BoxError>,
{
    type Response = Response;
    type Error = S::Error;
    type Future = ConnectionFuture<S::Future>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request<B>) -> ConnectionFuture<S::Future> {
        let in_flight = InFlight {
            active: self.clock.request_began(),
            announcement: self.announcement.clone(),
        };
        let answer = if let Some(refusal) = self.header_section.refusal(&request) {
            ConnectionAnswer::Refused {
                refusal: future::ready(refusal),
            }
        } else {
            let (mut request, unread) = UnreadContent::watch(request);
            request.extensions_mut().insert(ConnectInfo(self.peer));
            ConnectionAnswer::Served {
                answer: self.inner.call(request),
                unread,
            }
        };
        ConnectionFuture {
            answer,
            in_flight: Some(in_flight),
        }
    }
}

/// What a request holds of its connection while it is in flight.
struct InFlight {
    /// The request's place among those in flight on the connection.
    active: ActiveRequest,
    /// The connection's record of an announced close.
    announcement: AnnouncedClose,
}

/// The answer to one request on a connection, recorded against the
/// connection once it is ready.
#[pin_project]
pub(crate) struct ConnectionFuture<F> {
    /// Who answers the request.
    #[pin]
    answer: ConnectionAnswer<F>,
    /// What the request holds of its connection; taken once the answer is
    /// recorded.
    in_flight: Option<InFlight>,
}

/// Who answers a request on a connection.
#[pin_project(project = ConnectionAnswerProjection)]
enum ConnectionAnswer<F> {
    /// The listener's service, with the watch on the content it leaves
    /// unread.
    Served {
        /// The listener's service answering the request.
        #[pin]
        answer: F,
        /// The watch on whether the request's content was read to its end.
        unread: UnreadContent,
    },
    /// The connection itself, refusing an oversized header section.
    Refused {
        /// The refusal, ready from the start.
        refusal: Ready<Response>,
    },
}

impl<F, E> Future for ConnectionFuture<F>
where
    F: Future<Output = Result<Response, E>>,
{
    type Output = Result<Response, E>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let projection = self.project();
        let response = match projection.answer.project() {
            ConnectionAnswerProjection::Served { answer, unread } => {
                let mut response = ready!(answer.poll(cx))?;
                unread.announce_close_if_unread(&mut response);
                response
            }
            ConnectionAnswerProjection::Refused { refusal } => ready!(Pin::new(refusal).poll(cx)),
        };
        Poll::Ready(Ok(match projection.in_flight.take() {
            Some(InFlight { active, announcement }) => {
                announcement.record(&response);
                tracked(response, active)
            }
            None => response,
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        announced_close::AnnouncedClose,
        connection_clock::{ConnectionClock, Phase},
        connection_service::ConnectionService,
        field_section::HeaderSectionPolicy,
    };
    use andromeda_configuration::{header_section_limit::HeaderSectionLimit, schema::listener_transport::ListenerTransport};
    use axum::{
        Router,
        body::{Body, to_bytes},
        extract::ConnectInfo,
        http::{HeaderValue, Request, StatusCode, Version, header::CONNECTION},
        response::{IntoResponse, Response},
        routing::{get, post},
    };
    use pretty_assertions::assert_eq;
    use std::{
        net::SocketAddr,
        num::NonZeroUsize,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tower::ServiceExt;

    /// The header section policy of the tests: the smallest limit, on a
    /// plaintext listener.
    const HEADER_SECTION: HeaderSectionPolicy = HeaderSectionPolicy {
        limit: HeaderSectionLimit::MINIMUM,
        transport: ListenerTransport::Plaintext,
    };

    /// A field value longer than the whole section the limit admits.
    const OVERSIZED_VALUE: usize = 9 * 1024;

    /// One connection's clock, close record and count of the requests its
    /// service answered.
    struct Connection {
        clock: ConnectionClock,
        announcement: AnnouncedClose,
        served: Arc<AtomicUsize>,
    }

    impl Connection {
        fn opened() -> Connection {
            Connection {
                clock: ConnectionClock::opened(),
                announcement: AnnouncedClose::default(),
                served: Arc::new(AtomicUsize::new(0)),
            }
        }

        /// A router where `/` counts the requests it answers, `/read` reads
        /// its content, `/refuse` leaves it unread, `/close` announces the
        /// close itself and `/peer` names the peer it was handed.
        fn router(&self) -> Router {
            let served = Arc::clone(&self.served);
            Router::new()
                .route(
                    "/",
                    get(move || {
                        served.fetch_add(1, Ordering::SeqCst);
                        async { "served" }
                    }),
                )
                .route(
                    "/read",
                    post(|body: Body| async move {
                        match to_bytes(body, usize::MAX).await {
                            Ok(_) => StatusCode::OK,
                            Err(_) => StatusCode::BAD_REQUEST,
                        }
                    }),
                )
                .route("/refuse", post(|| async { StatusCode::UNSUPPORTED_MEDIA_TYPE }))
                .route(
                    "/close",
                    get(|| async { ([(CONNECTION, HeaderValue::from_static("close"))], "closing").into_response() }),
                )
                .route("/peer", get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.to_string() }))
        }

        /// Answer `request` through the connection's service.
        async fn answer(&self, request: Request<Body>) -> Response {
            let service = ConnectionService::builder()
                .inner(self.router())
                .peer(SocketAddr::from(([192, 0, 2, 7], 40000)))
                .clock(self.clock.clone())
                .announcement(self.announcement.clone())
                .header_section(HEADER_SECTION)
                .build();
            service.oneshot(request).await.expect("the connection's service answers")
        }

        fn served(&self) -> usize {
            self.served.load(Ordering::SeqCst)
        }
    }

    fn connection_field(response: &Response) -> Option<&str> {
        response.headers().get(CONNECTION).and_then(|value| value.to_str().ok())
    }

    fn oversized(version: Version) -> Request<Body> {
        Request::get("/")
            .version(version)
            .header("host", "h")
            .header("x", "v".repeat(OVERSIZED_VALUE))
            .body(Body::empty())
            .expect("a valid request")
    }

    fn posted(path: &str, version: Version) -> Request<Body> {
        Request::post(path).version(version).body(Body::from("{}")).expect("a valid request")
    }

    #[tokio::test]
    async fn an_oversized_http1_section_is_refused_431_with_the_close_announced_and_recorded_before_the_service() {
        let connection = Connection::opened();
        let response = connection.answer(oversized(Version::HTTP_11)).await;
        assert_eq!(response.status(), StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE);
        assert_eq!(connection_field(&response), Some("close"));
        assert!(connection.announcement.is_announced());
        assert_eq!(connection.served(), 0);
    }

    #[tokio::test]
    async fn an_oversized_http2_section_reaches_the_service() {
        let connection = Connection::opened();
        let response = connection.answer(oversized(Version::HTTP_2)).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(connection.served(), 1);
    }

    #[tokio::test]
    async fn http1_content_left_unread_announces_and_records_the_close() {
        let connection = Connection::opened();
        let response = connection.answer(posted("/refuse", Version::HTTP_11)).await;
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(connection_field(&response), Some("close"));
        assert!(connection.announcement.is_announced());
    }

    #[tokio::test]
    async fn http1_content_read_to_its_end_announces_and_records_nothing() {
        let connection = Connection::opened();
        let response = connection.answer(posted("/read", Version::HTTP_11)).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(connection_field(&response), None);
        assert!(!connection.announcement.is_announced());
    }

    #[tokio::test]
    async fn http2_content_left_unread_announces_no_close() {
        let connection = Connection::opened();
        let response = connection.answer(posted("/refuse", Version::HTTP_2)).await;
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(connection_field(&response), None);
        assert!(!connection.announcement.is_announced());
    }

    #[tokio::test]
    async fn a_close_the_service_announces_is_recorded() {
        let connection = Connection::opened();
        let response = connection.answer(Request::get("/close").body(Body::empty()).expect("a valid request")).await;
        assert_eq!(connection_field(&response), Some("close"));
        assert!(connection.announcement.is_announced());
    }

    #[tokio::test]
    async fn the_request_stays_in_flight_until_its_response_body_is_dropped() {
        let connection = Connection::opened();
        let response = connection.answer(Request::get("/").body(Body::empty()).expect("a valid request")).await;
        assert_eq!(connection.clock.phase(), Phase::Busy { requests: NonZeroUsize::MIN });
        drop(response);
        assert!(matches!(connection.clock.phase(), Phase::Idle { .. }), "{:?}", connection.clock.phase());
    }

    #[tokio::test]
    async fn every_served_request_carries_the_connection_peer() {
        let connection = Connection::opened();
        let response = connection.answer(Request::get("/peer").body(Body::empty()).expect("a valid request")).await;
        let body = to_bytes(response.into_body(), usize::MAX).await.expect("the body is read");
        assert_eq!(body.as_ref(), b"192.0.2.7:40000");
    }
}
