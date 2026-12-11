//! Health report operation.

use crate::{
    error::{HealthHttpError, classify},
    state::HealthRouteState,
};
use andromeda_health::{
    report::{HealthCheckResponse, HealthCheckType},
    status::HealthStatus,
};
use andromeda_http_response::{json_body::JsonBody, problem_response::ProblemResponse};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, ngsi_ld_urn::HealthCheckId};
use axum::{
    extract::{OriginalUri, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Serialize;

/// The body of a liveness probe: the process is up and answering.
#[derive(Debug, Serialize)]
pub struct LivenessReport {
    /// Always [`HealthStatus::Up`]; liveness consults no dependency.
    status: HealthStatus,
}

/// Report that the process is up, without probing any dependency.
///
/// Liveness answers only "is the process running and able to serve"; readiness
/// (`/readyz`, served by [`check`]) is the signal that weighs dependencies.
pub async fn live() -> impl IntoResponse {
    JsonBody::new(StatusCode::OK, LivenessReport { status: HealthStatus::Up })
}

/// Return aggregate broker health and component details.
///
/// # Errors
///
/// Returns a [`ProblemResponse`] when the health-check response identifier
/// cannot be minted.
pub async fn check(State(state): State<HealthRouteState>, OriginalUri(uri): OriginalUri) -> Result<impl IntoResponse, ProblemResponse> {
    let id = HealthCheckId::mint()
        .map(Identifier::from)
        .map_err(|error| ProblemResponse::classified(classify(&HealthHttpError::from(error)), uri))?;
    let health_check = state.health().check_all().await;
    let status = match health_check.status {
        HealthStatus::Up | HealthStatus::Degraded => StatusCode::OK,
        HealthStatus::Down => StatusCode::SERVICE_UNAVAILABLE,
    };
    Ok(JsonBody::new(
        status,
        HealthCheckResponse {
            id,
            type_: HealthCheckType,
            health_check,
        },
    ))
}
