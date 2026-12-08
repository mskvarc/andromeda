//! The `health` command: asking a running broker whether it is ready, over the
//! local socket it serves in every management mode.
//!
//! The socket answers `/readyz` from the same indicators as the management
//! listener, 503 when one is down. It carries no TLS and no credential and is
//! reachable only by the user the broker runs as, so the answer does not
//! depend on `management.mode`, on the listeners' transports or on client
//! authentication.

use crate::outcome::ProcessExitOutcome;
use andromeda_configuration::human_duration::HumanDuration;
use andromeda_http_health::routes::READINESS_PATH;
use andromeda_http_server::local_socket_address::LocalSocketAddress;
use andromeda_outbound_http::client::local_socket_client_builder;
use reqwest::StatusCode;
use std::{error::Error as _, io, iter, path::PathBuf, time::Duration};
use thiserror::Error;
use url_macro::url;

/// The longest the probe waits for the broker's answer.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Why the broker could not be confirmed ready.
#[derive(Debug, Error)]
enum ReadinessProbeError {
    /// The probe's client could not be built.
    #[error("the readiness probe's HTTP client could not be built: {0}")]
    Client(#[source] reqwest::Error),
    /// No broker accepted the connection: no socket exists, no broker listens
    /// on it, or the calling user may not open it.
    #[error("no broker answers on the local socket {}: {kind}", .socket.display())]
    Connect {
        /// The socket probed.
        socket: PathBuf,
        /// Why the operating system refused the connection.
        kind: io::ErrorKind,
        /// The request whose connection was refused.
        source: reqwest::Error,
    },
    /// The HTTP exchange over the socket failed.
    #[error("the readiness exchange over the local socket failed: {0}")]
    Exchange(#[source] reqwest::Error),
    /// No answer arrived before the probe's deadline.
    #[error("the broker did not answer the readiness probe on {} within {}", .socket.display(), HumanDuration::new(PROBE_TIMEOUT))]
    Timeout {
        /// The socket probed.
        socket: PathBuf,
    },
    /// The broker answered with a status other than success.
    #[error("the broker answered the readiness probe on {} with {status}", .socket.display())]
    NotReady {
        /// The socket probed.
        socket: PathBuf,
        /// The status the broker answered with.
        status: StatusCode,
    },
}

/// Probe the broker listening on `address`, report the result and return the
/// process outcome.
pub(crate) async fn probe_reported(address: &LocalSocketAddress) -> ProcessExitOutcome {
    match probe(address).await {
        Ok(()) => {
            println!("Broker ready: {}", address.path().display());
            ProcessExitOutcome::Success
        }
        Err(error) => {
            eprintln!("{error}");
            ProcessExitOutcome::NotReady
        }
    }
}

/// Ask the broker on `address` for its readiness, and succeed when it answers
/// with success.
///
/// # Errors
///
/// Returns a [`ReadinessProbeError`] when the client cannot be built, when no
/// broker accepts the connection, when the exchange fails or outlasts
/// [`PROBE_TIMEOUT`], or when the answer is not a success.
async fn probe(address: &LocalSocketAddress) -> Result<(), ReadinessProbeError> {
    let status = readiness_status(address).await?;
    if status.is_success() {
        Ok(())
    } else {
        Err(ReadinessProbeError::NotReady {
            socket: address.path().to_path_buf(),
            status,
        })
    }
}

/// The status the broker on `address` answers `GET /readyz` with.
///
/// # Errors
///
/// Returns [`ReadinessProbeError::Client`] when the client cannot be built,
/// and the failure [`request_failure`] names when the request gets no answer.
async fn readiness_status(address: &LocalSocketAddress) -> Result<StatusCode, ReadinessProbeError> {
    let client = local_socket_client_builder(address.path())
        .timeout(PROBE_TIMEOUT)
        .build()
        .map_err(ReadinessProbeError::Client)?;
    // HTTP/1.1 requires a Host field (RFC 9112 section 3.2), which the URL's
    // host supplies; the socket leads to one broker, which reads none.
    let mut target = url!("http://localhost/");
    target.set_path(READINESS_PATH);
    let response = client.get(target).send().await.map_err(|error| request_failure(address, error))?;
    Ok(response.status())
}

/// The probe failure behind a request to the broker on `address` that got no
/// answer: the deadline, a refused connection, or a failed exchange.
fn request_failure(address: &LocalSocketAddress, error: reqwest::Error) -> ReadinessProbeError {
    let socket = address.path().to_path_buf();
    if error.is_timeout() {
        return ReadinessProbeError::Timeout { socket };
    }
    match refusal_kind(&error) {
        Some(kind) if error.is_connect() => ReadinessProbeError::Connect { socket, kind, source: error },
        Some(_) | None => ReadinessProbeError::Exchange(error),
    }
}

/// The kind of the I/O error below a failed request, which says why a
/// connection was refused.
fn refusal_kind(error: &reqwest::Error) -> Option<io::ErrorKind> {
    iter::successors(error.source(), |&cause| cause.source())
        .find_map(|cause| cause.downcast_ref::<io::Error>())
        .map(io::Error::kind)
}

#[cfg(test)]
mod tests {
    use crate::readiness_probe::{ReadinessProbeError, probe};
    use andromeda_configuration::{header_section_limit::HeaderSectionLimit, schema::server::ServerConfig};
    use andromeda_health::{
        aggregate::Health,
        component::{ComponentDetail, ComponentName},
        indicator::HealthIndicator,
        status::HealthStatus,
    };
    use andromeda_http_health::routes::{HealthRoutes, READINESS_PATH};
    use andromeda_http_server::{execution::serve_local_socket, local_socket_address::LocalSocketAddress, local_socket_listener::LocalSocketListener};
    use andromeda_outbound_http::user_agent::BROKER_USER_AGENT;
    use async_trait::async_trait;
    use axum::{Router, routing::get};
    use reqwest::{
        StatusCode,
        header::{HeaderMap, HeaderValue, USER_AGENT},
    };
    use std::{error::Error, future::pending, io};
    use tempfile::TempDir;
    use tokio::sync::mpsc;

    /// An indicator that always reports the status it was built with.
    struct FixedIndicator {
        /// The status it always reports.
        status: HealthStatus,
    }

    #[async_trait]
    impl HealthIndicator for FixedIndicator {
        fn name(&self) -> ComponentName {
            ComponentName::PostgreSql
        }

        async fn check(&self) -> ComponentDetail {
            ComponentDetail {
                status: self.status,
                details: None,
            }
        }
    }

    /// Serve `router` on a local socket in `directory`, and return its address.
    fn serve(directory: &TempDir, router: Router) -> Result<LocalSocketAddress, Box<dyn Error>> {
        let address = LocalSocketAddress::new(directory.path(), 1056);
        let listener = LocalSocketListener::bind(&address)?;
        tokio::spawn(async move { serve_local_socket(&ServerConfig::default(), HeaderSectionLimit::MAXIMUM, listener, router, pending()).await });
        Ok(address)
    }

    /// Serve the probes over an indicator reporting `status` on a local socket
    /// in `directory`, and return its address.
    fn serve_probes(directory: &TempDir, status: HealthStatus) -> Result<LocalSocketAddress, Box<dyn Error>> {
        serve(
            directory,
            HealthRoutes::new(Health::builder().with_indicator(FixedIndicator { status }).build()).into_router(),
        )
    }

    #[tokio::test]
    async fn a_broker_whose_indicators_are_up_is_ready() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::new()?;
        probe(&serve_probes(&directory, HealthStatus::Up)?).await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_broker_with_a_down_indicator_is_not_ready_with_503() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::new()?;
        let outcome = probe(&serve_probes(&directory, HealthStatus::Down)?).await;
        assert!(matches!(
            outcome,
            Err(ReadinessProbeError::NotReady {
                status: StatusCode::SERVICE_UNAVAILABLE,
                ..
            })
        ));
        Ok(())
    }

    #[tokio::test]
    async fn a_socket_no_broker_serves_fails_to_connect() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::new()?;
        let outcome = probe(&LocalSocketAddress::new(directory.path(), 1056)).await;
        assert!(
            matches!(
                outcome,
                Err(ReadinessProbeError::Connect {
                    kind: io::ErrorKind::NotFound,
                    ..
                })
            ),
            "{outcome:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_probe_names_the_broker_with_its_user_agent_alone() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::new()?;
        let (sender, mut received) = mpsc::unbounded_channel();
        let recording = Router::new().route(
            READINESS_PATH,
            get(move |headers: HeaderMap| async move {
                let _sent = sender.send(headers.get_all(USER_AGENT).iter().cloned().collect::<Vec<_>>());
                StatusCode::OK
            }),
        );

        probe(&serve(&directory, recording)?).await?;

        pretty_assertions::assert_eq!(received.recv().await, Some(vec![HeaderValue::from_str(BROKER_USER_AGENT.as_str())?]));
        Ok(())
    }
}
