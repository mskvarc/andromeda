//! The allocations of one request through the API and process stacks with
//! every optional layer switched on: helmet, `Strict-Transport-Security`,
//! CORS, CSRF, compression, decompression and `Server-Timing` with its
//! dispatch phase.
//!
//! The request is a `GET` of a route answering a short static body. The count
//! is that of a request after several have warmed every cache, measured on the
//! calling thread alone, so the other tests of the binary do not disturb it.
//!
//! With the route registered under its absolute path and the stacks applied as
//! one routed service per scope, the request makes 95 allocations. Applied as
//! one routed service per layer, each layer boxing its future and cloning every
//! layer beneath it on every call, the same layers make 474 more. Mounting the
//! route in a router nested under the API root, which rewrites the URI of every
//! request it routes, makes 12 more. The ceiling is the first count with a
//! tenth of headroom, so either fails it. A change that moves the count updates
//! the figures here in the same change.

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
            forwarded::ForwardedConfig,
            security_headers::{SecurityHeadersConfig, strict_transport_security::StrictTransportSecurityConfig},
            server_timing::{ServerTimingConfig, ServerTimingPhase},
        },
        link_field_layout::LinkFieldLayout,
        request_limits::RequestLimitsConfig,
    },
};
use axum::{
    Router,
    body::Body,
    http::{Error as RequestBuildError, Request, StatusCode},
    routing::get,
};
use enumset::EnumSet;
use std::{error::Error, num::NonZeroUsize};
use tokio::runtime::Builder;
use tower::ServiceExt;

/// The most allocations one request through both stacks may make: the 95 it
/// makes, and a tenth more.
const REQUEST_ALLOCATION_CEILING: u64 = 104;

/// The requests answered before the measured one.
const WARM_UP_REQUESTS: usize = 64;

/// A stack configuration with every optional layer switched on.
fn every_layer_config() -> HttpStackConfig {
    HttpStackConfig {
        body_decoding: BodyDecodingConfig {
            blocking_threshold: HumanByteSize::kib(256),
            max_concurrent_blocking: NonZeroUsize::MIN,
        },
        link_field: LinkFieldLayout::Combined,
        cors: CorsConfig {
            mode: CorsMode::Permissive,
            ..CorsConfig::default()
        },
        compression: CompressionConfig {
            mode: FeatureMode::Enabled,
            algorithms: EnumSet::all(),
            quality: CompressionQuality::Default,
        },
        decompression: DecompressionConfig {
            mode: FeatureMode::Enabled,
            algorithms: EnumSet::all(),
            unaccepted_encoding: UnacceptedEncoding::Refused,
        },
        forwarded: ForwardedConfig::default(),
        server_timing: ServerTimingConfig {
            mode: FeatureMode::Enabled,
            phases: ServerTimingPhase::Total | ServerTimingPhase::Dispatch,
        },
        security_headers: SecurityHeadersConfig {
            mode: FeatureMode::Enabled,
            strict_transport_security: StrictTransportSecurityConfig {
                mode: FeatureMode::Enabled,
                max_age: HumanDuration::from_days(180),
                include_subdomains: FeatureMode::Disabled,
            },
            ..SecurityHeadersConfig::default()
        },
        csrf: CsrfConfig {
            mode: FeatureMode::Enabled,
            trusted_origins: Vec::new(),
        },
    }
}

fn probe_request() -> Result<Request<Body>, RequestBuildError> {
    Request::get("/ngsi-ld/v1/probe").body(Body::empty())
}

#[test]
fn a_request_through_every_optional_layer_makes_at_most_the_pinned_allocations() -> Result<(), Box<dyn Error>> {
    let stack = HttpStack::new(every_layer_config(), RequestLimitsConfig::default())?;
    let api = Router::new().route("/ngsi-ld/v1/probe", get(|| async { "probe" }));
    let service = stack.apply_process(api.layer(stack.api_layers()));
    let runtime = Builder::new_current_thread().enable_time().build()?;
    for _ in 0..WARM_UP_REQUESTS {
        let response = runtime.block_on(service.clone().oneshot(probe_request()?))?;
        pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
    }
    let request = probe_request()?;
    let mut answered = None;
    let measured = allocation_counter::measure(|| answered = Some(runtime.block_on(service.oneshot(request))));
    let response = answered.ok_or("the request was not answered")??;
    pretty_assertions::assert_eq!(response.status(), StatusCode::OK);
    assert!(
        measured.count_total <= REQUEST_ALLOCATION_CEILING,
        "one request made {} allocations, over the ceiling of {REQUEST_ALLOCATION_CEILING}",
        measured.count_total
    );
    Ok(())
}
