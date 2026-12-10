//! Installation of the per-phase `Server-Timing` mechanism.

use andromeda_configuration::schema::{
    feature_mode::FeatureMode,
    http::server_timing::{ServerTimingConfig, ServerTimingPhase},
};
use andromeda_http_middleware::exchange_hook::{ExchangeHook, ExchangeHookLayer};
use axum::http::{Request, Response};
use axum_server_timing::{ServerTiming, ServerTimingExtension, ServerTimingLayer};
use std::{
    sync::{MutexGuard, PoisonError},
    time::Instant,
};
use tower::{
    ServiceBuilder,
    layer::util::{Identity, Stack},
    util::Either,
};

/// The metric name the base layer records the whole-request span under.
const TOTAL_METRIC: &str = "total";
/// The metric name for the stack-entry-to-dispatch span.
const DISPATCH_METRIC: &str = "dispatch";

/// The `Server-Timing` layers, outermost first: the base layer, then the
/// dispatch phase, each present only when the configuration calls for it.
pub(crate) type ServerTimingLayers =
    ServiceBuilder<Stack<Either<ExchangeHookLayer<DispatchPhase>, Identity>, Stack<Either<ServerTimingLayer<'static>, Identity>, Identity>>>;

/// The `Server-Timing` layers the configuration calls for.
///
/// When enabled, the base [`ServerTimingLayer`] injects the shared response
/// extension and records the whole-request span under `total`; that total is
/// therefore emitted whenever `Server-Timing` is on. The `dispatch` phase adds a
/// hook, installed inside the layer, that records the stack-entry-to-handler
/// span into the same extension. Deeper per-subsystem spans are recorded by their
/// owning crates into this extension and are not installed here.
pub(crate) fn server_timing_layers(config: &ServerTimingConfig) -> ServerTimingLayers {
    let (total, dispatch) = match config.mode {
        FeatureMode::Disabled => (None, None),
        // The dispatch hook runs inside the timing layer, so the extension the
        // layer injects is already present when the hook records into it.
        FeatureMode::Enabled => (
            Some(ServerTimingLayer::new(TOTAL_METRIC)),
            config
                .phases
                .contains(ServerTimingPhase::Dispatch)
                .then_some(ExchangeHookLayer::new(DispatchPhase)),
        ),
    };
    ServiceBuilder::new().option_layer(total).option_layer(dispatch)
}

/// Records the stack-entry-to-dispatch span into the shared timing extension.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DispatchPhase;

impl ExchangeHook for DispatchPhase {
    type Carried = (Option<ServerTimingExtension>, Instant);

    fn on_request<B>(&self, request: &mut Request<B>) -> (Option<ServerTimingExtension>, Instant) {
        (request.extensions().get::<ServerTimingExtension>().cloned(), Instant::now())
    }

    fn on_response<B>((extension, started): (Option<ServerTimingExtension>, Instant), _response: &mut Response<B>) {
        if let Some(extension) = extension {
            let elapsed = started.elapsed();
            lock_recovering(&extension).record_timing(DISPATCH_METRIC.to_owned(), elapsed, None);
        }
    }
}

/// Lock the shared timing state, recovering the guard if a prior holder panicked.
///
/// The timing data is advisory, so a poisoned mutex is recovered rather than
/// propagated: a request that failed while recording must not stop the next one
/// from timing itself.
fn lock_recovering(extension: &ServerTimingExtension) -> MutexGuard<'_, ServerTiming> {
    extension.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use crate::stack::server_timing::server_timing_layers;
    use andromeda_configuration::schema::{
        feature_mode::FeatureMode,
        http::server_timing::{ServerTimingConfig, ServerTimingPhase},
    };
    use axum::{Router, body::Body, extract::Request, http::StatusCode, routing::get};
    use std::error::Error;
    use tower::ServiceExt;

    fn probe_router(config: &ServerTimingConfig) -> Router {
        Router::new()
            .route("/probe", get(|| async { StatusCode::OK }))
            .layer(server_timing_layers(config))
    }

    #[tokio::test]
    async fn server_timing_records_multiple_named_entries() -> Result<(), Box<dyn Error>> {
        let config = ServerTimingConfig {
            mode: FeatureMode::Enabled,
            phases: ServerTimingPhase::Total | ServerTimingPhase::Dispatch,
        };
        let response = probe_router(&config).oneshot(Request::get("/probe").body(Body::empty())?).await?;
        let header = response
            .headers()
            .get("server-timing")
            .expect("server-timing header present")
            .to_str()?
            .to_owned();
        // A `Server-Timing` header lists its metrics comma-separated; the total and
        // the dispatch span make at least two.
        let metric_count = header.split(',').filter(|metric| !metric.trim().is_empty()).count();
        assert!(metric_count >= 2, "expected multiple metrics, found `{header}`");
        Ok(())
    }

    #[tokio::test]
    async fn disabled_server_timing_emits_no_header() -> Result<(), Box<dyn Error>> {
        let config = ServerTimingConfig {
            mode: FeatureMode::Disabled,
            phases: ServerTimingPhase::Total.into(),
        };
        let response = probe_router(&config).oneshot(Request::get("/probe").body(Body::empty())?).await?;
        assert!(response.headers().get("server-timing").is_none());
        Ok(())
    }
}
