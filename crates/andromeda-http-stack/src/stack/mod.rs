//! Deterministic application of API-wide and process-wide middleware.
//!
//! Each scope applies its layers as one stack with one `Router::layer`, so a
//! request passes one routed service per scope however many layers the scope
//! holds.

mod body_arrival;
#[cfg(test)]
mod captured_log;
mod compression_layer;
mod cors_layer;
pub mod csrf_layer;
mod decompression_layer;
mod encoded_entity_tag;
mod forwarded_trust_layer;
pub mod helmet_layer;
mod link_field_layer;
mod optional_coding;
mod request_deadline;
mod request_line;
mod request_metrics;
mod request_trace;
mod server_timing;
mod strict_transport_security_layer;

use crate::{
    cors_tokens::CorsTokenError,
    stack::{
        compression_layer::build_compression_layer,
        cors_layer::build_cors_layer,
        csrf_layer::{CsrfLayerError, build_csrf_layer},
        decompression_layer::{ReceivedContentLengthRecord, build_decompression_layer},
        encoded_entity_tag::EncodedEntityTags,
        forwarded_trust_layer::ForwardedTrustPolicy,
        helmet_layer::{SecurityHeadersError, build_helmet_layer},
        link_field_layer::ResponseLinkLayout,
        optional_coding::optional_coding,
        request_deadline::RequestDeadline,
        request_line::RequestLine,
        request_metrics::RequestMetrics,
        request_trace::RequestSpan,
        server_timing::server_timing_layers,
        strict_transport_security_layer::{StrictTransportSecurityOverTls, strict_transport_security},
    },
};
use andromeda_configuration::schema::{
    http::{HttpStackConfig, body_decoding::BodyDecodingConfigError, server_timing::ServerTimingConfig},
    link_field_layout::LinkFieldLayout,
    observability::LogRequests,
    request_limits::{RequestLimitsConfig, RequestLimitsConfigError},
};
use andromeda_http_extraction::{
    blocking_decode::BlockingDecodePolicy,
    request_body_limit::RequestBodyLimit,
    request_decode_bounds::RequestDecodeBounds,
    request_json_value_limit::RequestJsonValueLimit,
};
use andromeda_http_middleware::exchange_hook::ExchangeHookLayer;
use andromeda_http_tenancy::propagation::TenantEcho;
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_render::page_ceiling::PageByteCeiling;
use axum::{Extension, Router, body::Body, extract::DefaultBodyLimit, http::header};
use axum_helmet::HelmetLayer;
use headers::StrictTransportSecurity;
use std::sync::Arc;
use thiserror::Error;
use tower::{
    Layer,
    ServiceBuilder,
    layer::util::{Identity, Stack},
    util::Either,
};
use tower_http::{
    classify::{ServerErrorsAsFailures, SharedClassifier},
    compression::CompressionLayer,
    cors::CorsLayer,
    csrf::CsrfLayer,
    decompression::RequestDecompressionLayer,
    map_response_body::MapResponseBodyLayer,
    normalize_path::{NormalizePath, NormalizePathLayer},
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    sensitive_headers::{SetSensitiveRequestHeadersLayer, SetSensitiveResponseHeadersLayer},
    trace::TraceLayer,
};

/// The span the diagnostic layers run every request in, with no line of its
/// own: [`RequestLine`] writes a request's one line.
type RequestTraceLayer = TraceLayer<SharedClassifier<ServerErrorsAsFailures>, RequestSpan, (), (), (), (), ()>;

/// The diagnostic layers every listener shares, outermost first: sensitive
/// request headers, request id, trace, request line, sensitive response
/// headers, request-id propagation, deadline.
type DiagnosticLayers = ServiceBuilder<
    Stack<
        RequestDeadline,
        Stack<
            PropagateRequestIdLayer,
            Stack<
                SetSensitiveResponseHeadersLayer,
                Stack<
                    ExchangeHookLayer<RequestLine>,
                    Stack<RequestTraceLayer, Stack<SetRequestIdLayer<MakeRequestUuid>, Stack<SetSensitiveRequestHeadersLayer, Identity>>>,
                >,
            >,
        >,
    >,
>;

/// The layers scoped to an API root, outermost first: link-field layout,
/// `Strict-Transport-Security` and the security headers when configured on,
/// the page ceiling, the
/// blocking-decode threshold, the decode bounds, the JSON value limit, the body
/// limit (enforced, then published) and forwarded trust.
///
/// A router applies them with one `Router::layer`, together with any layers of
/// its own inside them, so a request passes one routed service for the whole
/// scope.
pub type ApiLayers = ServiceBuilder<
    Stack<
        ExchangeHookLayer<ForwardedTrustPolicy>,
        Stack<
            Extension<RequestBodyLimit>,
            Stack<
                DefaultBodyLimit,
                Stack<
                    Extension<RequestJsonValueLimit>,
                    Stack<
                        Extension<RequestDecodeBounds>,
                        Stack<
                            Extension<BlockingDecodePolicy>,
                            Stack<
                                Extension<PageByteCeiling>,
                                Stack<
                                    Either<HelmetLayer, Identity>,
                                    Stack<
                                        Either<ExchangeHookLayer<StrictTransportSecurityOverTls>, Identity>,
                                        Stack<ExchangeHookLayer<ResponseLinkLayout>, Identity>,
                                    >,
                                >,
                            >,
                        >,
                    >,
                >,
            >,
        >,
    >,
>;

/// A fallible middleware layer could not be built from its configuration.
#[derive(Debug, Error)]
pub enum HttpStackBuildError {
    /// The body ceiling does not fit the platform address width.
    #[error(transparent)]
    RequestLimits(#[from] RequestLimitsConfigError),
    /// The blocking-decode threshold does not fit the platform address width.
    #[error(transparent)]
    BodyDecoding(#[from] BodyDecodingConfigError),
    /// A configured security field cannot be rendered.
    #[error(transparent)]
    SecurityHeaders(#[from] SecurityHeadersError),
    /// A CSRF trusted origin could not be admitted.
    #[error(transparent)]
    Csrf(#[from] CsrfLayerError),
    /// A CORS method or header name could not be read.
    #[error(transparent)]
    Cors(#[from] CorsTokenError),
}

/// Explicitly ordered inbound HTTP stack.
///
/// The fallible layers (security headers, CSRF) are built once at construction
/// and stored, so no per-request rebuild happens and no build failure can occur
/// after the broker starts serving. The prebuilt optional layers are `None` when
/// the configuration switched the feature off.
#[derive(Clone)]
pub struct HttpStack {
    /// API-wide body admission limit.
    request_body_limit: RequestBodyLimit,
    /// API-wide limit on the JSON values one payload may hold.
    request_json_value_limit: RequestJsonValueLimit,
    /// API-wide limit on the positions one geometry of a payload may hold.
    request_decode_bounds: RequestDecodeBounds,
    /// API-wide ceiling on the bytes one page of a collection may render to.
    page_byte_ceiling: PageByteCeiling,
    /// How a payload is decoded beside the executor.
    blocking_decode: BlockingDecodePolicy,
    /// Whose forwarded fields are believed.
    forwarded_trust: ForwardedTrustPolicy,
    /// How a response's link-values are laid out over `Link` field lines.
    link_field: LinkFieldLayout,
    /// Maximum wall-clock time for one HTTP request.
    request_deadline: RequestDeadline,
    /// `Server-Timing` policy, applied per assembled router.
    server_timing: ServerTimingConfig,
    /// The prebuilt security-header layer, absent when disabled.
    helmet: Option<HelmetLayer>,
    /// The `Strict-Transport-Security` policy sent over TLS, absent when
    /// disabled.
    strict_transport_security: Option<StrictTransportSecurity>,
    /// The prebuilt CORS layer, absent when disabled.
    cors: Option<CorsLayer>,
    /// The prebuilt response-compression layer, absent when disabled.
    compression: Option<CompressionLayer>,
    /// The validator rewrite matching the codings the compression layer applies.
    encoded_entity_tags: EncodedEntityTags,
    /// The prebuilt request-decompression layer, absent when disabled.
    decompression: Option<RequestDecompressionLayer>,
    /// The prebuilt CSRF layer, absent when disabled.
    csrf: Option<CsrfLayer>,
    /// Which answered requests write a line.
    request_line: RequestLine,
}

impl HttpStack {
    /// Construct the HTTP stack `config` describes, enforcing `limits` on every
    /// request.
    ///
    /// # Errors
    ///
    /// Returns [`HttpStackBuildError`] when a configured size does not fit the
    /// platform address width, the security-header layer cannot be rendered or a
    /// CSRF trusted origin is not one the CSRF layer accepts.
    pub fn new(config: HttpStackConfig, limits: RequestLimitsConfig) -> Result<HttpStack, HttpStackBuildError> {
        let request_body_limit = RequestBodyLimit::new(limits.max_body_bytes()?);
        let blocking_decode = BlockingDecodePolicy::new(config.body_decoding.blocking_threshold_bytes()?, config.body_decoding.max_concurrent_blocking);
        Ok(HttpStack {
            request_body_limit,
            request_json_value_limit: RequestJsonValueLimit::new(JsonValueLimit::new(limits.max_json_values)),
            request_decode_bounds: RequestDecodeBounds::new(
                GeometryPositionLimit::new(limits.max_geometry_positions),
                JsonValueLimit::new(limits.max_entity_json_values),
            ),
            page_byte_ceiling: PageByteCeiling::new(limits.max_page_body_bytes()?),
            blocking_decode,
            forwarded_trust: ForwardedTrustPolicy::from(&config.forwarded),
            link_field: config.link_field,
            request_deadline: RequestDeadline::new(limits.timeout.duration()),
            helmet: build_helmet_layer(&config.security_headers)?,
            strict_transport_security: strict_transport_security(&config.security_headers),
            cors: build_cors_layer(&config.cors)?,
            compression: build_compression_layer(&config.compression),
            encoded_entity_tags: EncodedEntityTags::new(config.compression.active_algorithms()),
            decompression: build_decompression_layer(&config.decompression),
            csrf: build_csrf_layer(&config.csrf)?,
            server_timing: config.server_timing,
            request_line: RequestLine::new(LogRequests::default()),
        })
    }

    /// The same stack, writing a line for each answered request `requests`
    /// asks for.
    #[must_use]
    pub const fn logging_requests(mut self, requests: LogRequests) -> HttpStack {
        self.request_line = RequestLine::new(requests);
        self
    }

    /// The middleware scoped to an API root, as one stack for the router
    /// serving that root to apply.
    pub fn api_layers(&self) -> ApiLayers {
        ServiceBuilder::new()
            .layer(ExchangeHookLayer::new(ResponseLinkLayout(self.link_field)))
            .option_layer(
                self.strict_transport_security
                    .clone()
                    .map(|policy| ExchangeHookLayer::new(StrictTransportSecurityOverTls(policy))),
            )
            .option_layer(self.helmet.clone())
            // Every collection handler writes its page through a page writer
            // held to this ceiling, so a page stops rendering at the member
            // that passes it.
            .layer(Extension(self.page_byte_ceiling))
            // A payload this large or larger is decoded beside the executor.
            .layer(Extension(self.blocking_decode.clone()))
            // A geometry is recorded no further than this limit lets a geometry
            // be, so refusing one past it costs the same whatever its size.
            .layer(Extension(self.request_decode_bounds))
            // Every payload parser counts the payload's values against this
            // limit before it builds a tree.
            .layer(Extension(self.request_json_value_limit))
            // The limit travels with the request as well as bounding it, so a
            // payload reader refusing a body names the size it would accept.
            .layer(DefaultBodyLimit::max(self.request_body_limit.bytes()))
            .layer(Extension(self.request_body_limit))
            // Every absolute URL the broker mints from a request origin reads
            // the trust decided here for the request's peer, so a router
            // assembled without the stack treats every forwarded field as
            // untrusted rather than inheriting a permissive default.
            .layer(ExchangeHookLayer::new(self.forwarded_trust.clone()))
    }

    /// The shared diagnostic layers common to every listener.
    ///
    /// Request-id assignment and propagation, sensitive-header redaction, the
    /// request span and line, and the per-request timeout are diagnostics every
    /// plane needs regardless of its edge policy, so both the process stack and
    /// the bare management stack build on this one core rather than duplicating
    /// it. The request-metric layer is intentionally excluded: only the process
    /// stack instruments requests, and it adds the metric layer outside this
    /// core so the metric spans every request.
    fn diagnostic_layers(&self) -> DiagnosticLayers {
        let sensitive_request_headers = Arc::<[_]>::from([header::AUTHORIZATION, header::COOKIE, header::PROXY_AUTHORIZATION]);
        let sensitive_response_headers = Arc::<[_]>::from([header::SET_COOKIE]);
        ServiceBuilder::new()
            .layer(SetSensitiveRequestHeadersLayer::from_shared(sensitive_request_headers))
            .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
            .layer(
                TraceLayer::new_for_http()
                    .make_span_with(RequestSpan)
                    .on_request(())
                    .on_response(())
                    .on_body_chunk(())
                    .on_eos(())
                    .on_failure(()),
            )
            // Inside the span, so the line carries the request id once, and
            // outside the deadline, so a request that missed it is written
            // with the status it was answered with.
            .layer(ExchangeHookLayer::new(self.request_line))
            .layer(SetSensitiveResponseHeadersLayer::from_shared(sensitive_response_headers))
            .layer(PropagateRequestIdLayer::x_request_id())
            .layer(self.request_deadline)
    }

    /// Apply process-wide middleware as one stack in deterministic order, and
    /// normalize paths before routing.
    pub fn apply_process(&self, router: Router) -> NormalizePath<Router> {
        let router = router.layer(
            ServiceBuilder::new()
                .option_layer(self.csrf.clone())
                .option_layer(self.cors.clone())
                // CSRF and CORS answer some requests themselves with a default
                // body of the type they wrap, so every answer reaches them as
                // the body every route answers with.
                .layer(MapResponseBodyLayer::new(Body::new))
                // Outside the diagnostic core, so a request the deadline or the
                // body limits answer is counted with the status it was answered
                // with. `Router::layer` runs it after routing, which gives the
                // `endpoint` label the matched route template rather than the
                // raw path.
                .layer(ExchangeHookLayer::new(RequestMetrics))
                .layer(self.diagnostic_layers())
                .option_layer(self.decompression.is_some().then_some(ExchangeHookLayer::new(ReceivedContentLengthRecord)))
                .layer(optional_coding(self.decompression.clone()))
                // Wrapped around the compression layer, so it sees the response
                // as encoded and weakens a strong tag the handler computed over
                // the unencoded bytes (RFC 7232 section 2.3.3), and gives a 304
                // the validators of the encoded 200 it stands for (section 4.1).
                .option_layer(self.compression.is_some().then_some(ExchangeHookLayer::new(self.encoded_entity_tags)))
                .layer(optional_coding(self.compression.clone()))
                .layer(server_timing_layers(&self.server_timing))
                .layer(ExchangeHookLayer::new(TenantEcho)),
        );
        NormalizePathLayer::trim_trailing_slash().layer(router)
    }

    /// Apply the bare management-plane middleware and normalize paths before routing.
    ///
    /// The management plane serves observability endpoints to operators and
    /// scrapers, so it carries only the shared diagnostic layers and path
    /// normalization, with no CORS, CSRF, helmet, compression, decompression,
    /// server-timing, tenant echo, or request-metric layer. A scraper or kubelet
    /// therefore reaches `/metrics`, `/livez` and `/readyz` unencumbered, and the
    /// endpoints keep answering while the data plane is saturated or draining.
    pub fn apply_management(&self, router: Router) -> NormalizePath<Router> {
        NormalizePathLayer::trim_trailing_slash().layer(router.layer(self.diagnostic_layers()))
    }
}

#[cfg(test)]
mod allocation_tests;

#[cfg(test)]
mod content_coding_tests;

#[cfg(test)]
mod revalidation_tests;

#[cfg(test)]
mod tests {
    use crate::stack::HttpStack;
    use andromeda_configuration::{
        human_byte_size::HumanByteSize,
        human_duration::HumanDuration,
        schema::{
            feature_mode::FeatureMode,
            http::{
                HttpStackConfig,
                body_decoding::BodyDecodingConfig,
                compression::{CompressionConfig, CompressionQuality},
                cors::{CorsConfig, CorsMode},
                csrf::CsrfConfig,
                decompression::{DecompressionConfig, UnacceptedEncoding},
                forwarded::{ForwardedConfig, ForwardedTrust},
                security_headers::SecurityHeadersConfig,
                server_timing::{ServerTimingConfig, ServerTimingPhase},
            },
            link_field_layout::LinkFieldLayout,
            request_limits::RequestLimitsConfig,
        },
    };
    use andromeda_http_extraction::{
        blocking_decode::BlockingDecodePolicy,
        forwarded_field_trust::ForwardedFieldTrust,
        request_json_value_limit::RequestJsonValueLimit,
    };
    use andromeda_ngsi_ld_render::page_ceiling::PageByteCeiling;
    use axum::{
        Extension,
        Router,
        body::{Body, to_bytes},
        extract::{Request, State},
        http::{HeaderMap, HeaderValue, StatusCode, header},
        middleware::{Next, from_fn_with_state},
        response::Response,
        routing::get,
    };
    use enumset::EnumSet;
    use std::{error::Error, num::NonZeroUsize, sync::Arc};
    use tokio::sync::Mutex;
    use tower::{Layer, ServiceExt};

    /// A stack configuration with every optional feature switched off.
    fn disabled_config() -> HttpStackConfig {
        HttpStackConfig {
            body_decoding: BodyDecodingConfig {
                blocking_threshold: HumanByteSize::kib(256),
                max_concurrent_blocking: NonZeroUsize::MIN,
            },
            link_field: LinkFieldLayout::Combined,
            cors: CorsConfig {
                mode: CorsMode::Disabled,
                ..CorsConfig::default()
            },
            compression: CompressionConfig {
                mode: FeatureMode::Disabled,
                algorithms: EnumSet::all(),
                quality: CompressionQuality::Default,
            },
            decompression: DecompressionConfig {
                mode: FeatureMode::Disabled,
                algorithms: EnumSet::all(),
                unaccepted_encoding: UnacceptedEncoding::Refused,
            },
            forwarded: ForwardedConfig::default(),
            server_timing: ServerTimingConfig {
                mode: FeatureMode::Disabled,
                phases: ServerTimingPhase::Total.into(),
            },
            security_headers: SecurityHeadersConfig {
                mode: FeatureMode::Disabled,
                ..SecurityHeadersConfig::default()
            },
            csrf: CsrfConfig {
                mode: FeatureMode::Disabled,
                trusted_origins: Vec::new(),
            },
        }
    }

    /// The request limits the tests run under: a 1 KiB body of at most 100
    /// JSON values.
    fn test_limits() -> RequestLimitsConfig {
        RequestLimitsConfig {
            timeout: HumanDuration::from_secs(30),
            max_body: HumanByteSize::kib(1),
            max_json_values: NonZeroUsize::MIN.saturating_add(99),
            ..RequestLimitsConfig::default()
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Phase {
        Outer,
        Api,
        Tenant,
        Local,
        Handler,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Direction {
        Inbound,
        Outbound,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Event {
        phase: Phase,
        direction: Direction,
    }

    #[derive(Clone)]
    struct Marker {
        phase: Phase,
        events: Arc<Mutex<Vec<Event>>>,
    }

    async fn mark(State(marker): State<Marker>, request: Request, next: Next) -> Response {
        marker.events.lock().await.push(Event {
            phase: marker.phase,
            direction: Direction::Inbound,
        });
        let response = next.run(request).await;
        marker.events.lock().await.push(Event {
            phase: marker.phase,
            direction: Direction::Outbound,
        });
        response
    }

    fn marker(phase: Phase, events: &Arc<Mutex<Vec<Event>>>) -> Marker {
        Marker {
            phase,
            events: Arc::clone(events),
        }
    }

    #[tokio::test]
    async fn scope_markers_run_in_declared_inbound_order_and_reverse_outbound_order() -> Result<(), Box<dyn Error>> {
        let events = Arc::new(Mutex::new(Vec::new()));
        let handler_events = Arc::clone(&events);
        let route = Router::new()
            .route(
                "/ordered",
                get(move || {
                    let events = Arc::clone(&handler_events);
                    async move {
                        events.lock().await.push(Event {
                            phase: Phase::Handler,
                            direction: Direction::Inbound,
                        });
                        StatusCode::OK
                    }
                }),
            )
            .route_layer(from_fn_with_state(marker(Phase::Local, &events), mark))
            .layer(from_fn_with_state(marker(Phase::Tenant, &events), mark))
            .layer(from_fn_with_state(marker(Phase::Api, &events), mark));
        let service = from_fn_with_state(marker(Phase::Outer, &events), mark).layer(route);
        service.oneshot(Request::get("/ordered").body(Body::empty())?).await?;
        pretty_assertions::assert_eq!(
            *events.lock().await,
            vec![
                Event {
                    phase: Phase::Outer,
                    direction: Direction::Inbound
                },
                Event {
                    phase: Phase::Api,
                    direction: Direction::Inbound
                },
                Event {
                    phase: Phase::Tenant,
                    direction: Direction::Inbound
                },
                Event {
                    phase: Phase::Local,
                    direction: Direction::Inbound
                },
                Event {
                    phase: Phase::Handler,
                    direction: Direction::Inbound
                },
                Event {
                    phase: Phase::Local,
                    direction: Direction::Outbound
                },
                Event {
                    phase: Phase::Tenant,
                    direction: Direction::Outbound
                },
                Event {
                    phase: Phase::Api,
                    direction: Direction::Outbound
                },
                Event {
                    phase: Phase::Outer,
                    direction: Direction::Outbound
                },
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn route_local_policy_does_not_affect_unrelated_routes() -> Result<(), Box<dyn Error>> {
        let events = Arc::new(Mutex::new(Vec::new()));
        let strict = Router::new()
            .route("/strict", get(|| async { StatusCode::OK }))
            .route_layer(from_fn_with_state(marker(Phase::Local, &events), mark));
        let router = Router::new()
            .route("/entity", get(|| async { StatusCode::OK }))
            .route("/health", get(|| async { StatusCode::OK }))
            .merge(strict)
            .layer(from_fn_with_state(marker(Phase::Api, &events), mark));
        for path in ["/entity", "/health"] {
            events.lock().await.clear();
            router.clone().oneshot(Request::get(path).body(Body::empty())?).await?;
            assert!(events.lock().await.iter().all(|event| event.phase != Phase::Local));
        }
        events.lock().await.clear();
        router.oneshot(Request::get("/strict").body(Body::empty())?).await?;
        assert!(events.lock().await.iter().any(|event| event.phase == Phase::Local));
        Ok(())
    }

    /// The API stack hands every route the trust decided for its peer, so the
    /// origin extractor never has to guess it.
    #[tokio::test]
    async fn the_api_stack_installs_the_configured_forwarded_trust() -> Result<(), Box<dyn Error>> {
        for (trust, expected) in [
            (ForwardedTrust::None, ForwardedFieldTrust::Untrusted),
            (ForwardedTrust::Any, ForwardedFieldTrust::Trusted),
        ] {
            let stack = HttpStack::new(
                HttpStackConfig {
                    forwarded: ForwardedConfig { trust, proxies: Vec::new() },
                    ..disabled_config()
                },
                test_limits(),
            )?;
            let router = Router::new()
                .route(
                    "/probe",
                    get(|Extension(trust): Extension<ForwardedFieldTrust>| async move { format!("{trust:?}") }),
                )
                .layer(stack.api_layers());
            let response = router.oneshot(Request::get("/probe").body(Body::empty())?).await?;
            pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            pretty_assertions::assert_eq!(String::from_utf8(body.to_vec())?, format!("{expected:?}"));
        }
        Ok(())
    }

    /// A handler writes its `@context` link and its pagination links on a line
    /// each; the API stack lays them out as configured, whichever handler wrote
    /// them.
    #[tokio::test]
    async fn the_api_stack_lays_out_link_fields_as_configured() -> Result<(), Box<dyn Error>> {
        const CONTEXT: &str = r#"<https://example.org/ctx.jsonld>; rel="http://www.w3.org/ns/json-ld#context"; type="application/ld+json""#;
        const NEXT: &str = r#"</probe?limit=1&offset=1>; rel="next"; type="application/json""#;
        for (layout, expected) in [
            (LinkFieldLayout::Combined, vec![format!("{CONTEXT}, {NEXT}")]),
            (LinkFieldLayout::Grouped, vec![CONTEXT.to_owned(), NEXT.to_owned()]),
            (LinkFieldLayout::Separate, vec![CONTEXT.to_owned(), NEXT.to_owned()]),
        ] {
            let stack = HttpStack::new(
                HttpStackConfig {
                    link_field: layout,
                    ..disabled_config()
                },
                test_limits(),
            )?;
            let router = Router::new()
                .route(
                    "/probe",
                    get(|| async {
                        let mut headers = HeaderMap::new();
                        headers.append(header::LINK, HeaderValue::from_static(NEXT));
                        headers.append(header::LINK, HeaderValue::from_static(CONTEXT));
                        headers
                    }),
                )
                .layer(stack.api_layers());
            let response = router.oneshot(Request::get("/probe").body(Body::empty())?).await?;
            let lines = response
                .headers()
                .get_all(header::LINK)
                .iter()
                .map(|line| line.to_str().map(str::to_owned))
                .collect::<Result<Vec<_>, _>>()?;
            pretty_assertions::assert_eq!(lines, expected, "{layout}");
        }
        Ok(())
    }

    /// Every payload extractor reads the value limit and the decode threshold
    /// from the request, so the API stack has to publish both as configured.
    #[tokio::test]
    async fn the_stack_publishes_the_json_value_limit_and_the_decode_threshold() -> Result<(), Box<dyn Error>> {
        let stack = HttpStack::new(
            HttpStackConfig {
                body_decoding: BodyDecodingConfig {
                    blocking_threshold: HumanByteSize::kib(2),
                    max_concurrent_blocking: NonZeroUsize::MIN,
                },
                ..disabled_config()
            },
            RequestLimitsConfig {
                max_json_values: NonZeroUsize::MIN.saturating_add(41),
                ..test_limits()
            },
        )?;
        let router = Router::new()
            .route(
                "/probe",
                get(
                    |Extension(limit): Extension<RequestJsonValueLimit>, Extension(policy): Extension<BlockingDecodePolicy>| async move {
                        format!("{} {}", limit.limit(), policy.threshold_bytes())
                    },
                ),
            )
            .layer(stack.api_layers());
        let response = router.oneshot(Request::get("/probe").body(Body::empty())?).await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await?;
        pretty_assertions::assert_eq!(String::from_utf8(body.to_vec())?, "42 2048");
        Ok(())
    }

    /// Every collection handler writes its page held to the ceiling it reads
    /// from the request, so the API stack has to publish it as configured.
    #[tokio::test]
    async fn the_stack_publishes_the_page_byte_ceiling() -> Result<(), Box<dyn Error>> {
        let stack = HttpStack::new(
            disabled_config(),
            RequestLimitsConfig {
                max_page_body: HumanByteSize::kib(3),
                ..test_limits()
            },
        )?;
        let router = Router::new()
            .route(
                "/probe",
                get(|Extension(ceiling): Extension<PageByteCeiling>| async move { ceiling.bytes().to_string() }),
            )
            .layer(stack.api_layers());
        let response = router.oneshot(Request::get("/probe").body(Body::empty())?).await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await?;
        pretty_assertions::assert_eq!(String::from_utf8(body.to_vec())?, "3072");
        Ok(())
    }

    /// The API subtree carries the security headers when helmet is enabled.
    #[tokio::test]
    async fn helmet_layer_is_installed_on_the_api_subtree() -> Result<(), Box<dyn Error>> {
        let stack = HttpStack::new(
            HttpStackConfig {
                security_headers: SecurityHeadersConfig::default(),
                ..disabled_config()
            },
            test_limits(),
        )?;
        let router = Router::new().route("/probe", get(|| async { StatusCode::OK })).layer(stack.api_layers());
        let response = router.oneshot(Request::get("/probe").body(Body::empty())?).await?;
        assert!(
            response.headers().contains_key("x-content-type-options"),
            "expected a helmet security header, found {:?}",
            response.headers()
        );
        Ok(())
    }

    #[tokio::test]
    async fn process_stack_normalizes_paths_before_route_matching() -> Result<(), Box<dyn Error>> {
        let stack = HttpStack::new(disabled_config(), test_limits())?;
        let service = stack.apply_process(Router::new().route("/health", get(|| async { StatusCode::OK })));
        let response = service.oneshot(Request::get("/health/").body(Body::empty())?).await?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
        Ok(())
    }

    #[tokio::test]
    async fn process_stack_echoes_a_valid_tenant_on_a_routed_and_an_unrouted_answer() -> Result<(), Box<dyn Error>> {
        let stack = HttpStack::new(disabled_config(), test_limits())?;
        let service = stack.apply_process(Router::new().route("/health", get(|| async { StatusCode::OK })));
        for (path, status) in [("/health", StatusCode::OK), ("/missing", StatusCode::NOT_FOUND)] {
            let request = Request::get(path).header("ngsild-tenant", "acme").body(Body::empty())?;
            let response = service.clone().oneshot(request).await?;
            pretty_assertions::assert_eq!(response.status(), status, "{path}");
            let echoed = response.headers().get("ngsild-tenant").map(|value| value.to_str()).transpose()?;
            pretty_assertions::assert_eq!(echoed, Some("acme"), "{path}");
        }
        Ok(())
    }

    /// The bare management stack answers without the edge-policy headers the
    /// process stack applies, while the process stack still emits them.
    #[tokio::test]
    async fn apply_management_installs_no_cors_csrf_or_helmet() -> Result<(), Box<dyn Error>> {
        let stack = HttpStack::new(
            HttpStackConfig {
                cors: CorsConfig {
                    mode: CorsMode::Permissive,
                    ..CorsConfig::default()
                },
                ..disabled_config()
            },
            test_limits(),
        )?;
        let route = || Router::new().route("/livez", get(|| async { StatusCode::OK }));

        let management = stack.apply_management(route());
        let management_response = management
            .oneshot(Request::get("/livez").header("origin", "https://scraper.example").body(Body::empty())?)
            .await?;
        pretty_assertions::assert_eq!(management_response.status(), StatusCode::OK);
        assert!(
            !management_response.headers().contains_key("access-control-allow-origin"),
            "the bare management stack must not answer with a CORS header, found {:?}",
            management_response.headers()
        );
        assert!(
            !management_response.headers().contains_key("x-content-type-options"),
            "the bare management stack must not answer with a helmet header, found {:?}",
            management_response.headers()
        );

        let process = stack.apply_process(route());
        let process_response = process
            .oneshot(Request::get("/livez").header("origin", "https://scraper.example").body(Body::empty())?)
            .await?;
        assert!(
            process_response.headers().contains_key("access-control-allow-origin"),
            "the process stack still applies CORS, found {:?}",
            process_response.headers()
        );
        Ok(())
    }
}
