//! The proxies between brokers of the andromeda stack and their PostgreSQL servers, one per server, driven through
//! their control API. Cut, a proxy closes every connection it carries and stops listening, so the server stops
//! answering the broker as a stopped server does: each connection fails and each new one is refused. Restored, it
//! carries connections again. Delayed, it holds every answer of the server for a fixed time before handing it on, so
//! every statement the broker runs there takes at least that long; prompt again, it hands answers on as they arrive.

use crate::{config::SuiteConfig, config_error::ConfigError};
use http::header::CONTENT_TYPE;
use reqwest::{RequestBuilder, StatusCode};
use serde::Serialize;
use std::time::Duration;
use url::Url;

/// The name of the toxic that delays a server's answers.
const ANSWER_DELAY: &str = "answer-delay";

/// Why a proxy could not be driven.
#[derive(Debug, thiserror::Error)]
pub enum DatabaseProxyError {
    /// The stack runs no proxy.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The proxy's address could not be formed from the control API's.
    #[error(transparent)]
    Address(#[from] url::ParseError),
    /// The body of the request could not be written.
    #[error(transparent)]
    Body(#[from] sonic_rs::Error),
    /// The proxy's control API could not be reached.
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    /// The proxy refused the change.
    #[error("the proxy answered {status} when it was to be {state}")]
    Refused {
        /// The state asked for.
        state: ProxyState,
        /// The status the proxy answered.
        status: StatusCode,
    },
}

/// The PostgreSQL server a proxy carries a broker's connections to, named as the proxy is.
#[derive(Debug, Clone, Copy, strum::Display)]
#[strum(serialize_all = "kebab-case")]
pub enum ProxiedServer {
    /// `postgres-outage`, which `broker-outage` reaches through its proxy.
    Outage,
    /// `postgres-backlog`, which `broker-backlog` reaches through its proxy.
    Backlog,
    /// `postgres-deadline`, which `broker-deadline` reaches through its proxy.
    Deadline,
}

/// What a proxy was asked to become.
#[derive(Debug, Clone, Copy, strum::Display)]
#[strum(serialize_all = "kebab-case")]
pub enum ProxyState {
    /// It carries connections.
    Carrying,
    /// It refuses every connection.
    Cut,
    /// It holds every answer of the server for a fixed time.
    Delayed,
    /// It hands every answer on as it arrives.
    Prompt,
}

/// Whether a proxy listens, the change of a proxy its control API accepts.
#[derive(Debug, Serialize)]
struct Listening {
    /// Whether the proxy listens and carries connections.
    enabled: bool,
}

/// A toxic the control API adds to a proxy.
#[derive(Debug, Serialize)]
struct Toxic {
    /// The toxic's name, by which it is removed.
    name: &'static str,
    /// What the toxic does.
    #[serde(rename = "type")]
    kind: ToxicKind,
    /// The direction of the traffic it acts on.
    stream: ToxicStream,
    /// How long it holds the traffic.
    attributes: Latency,
}

/// What a toxic does.
#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum ToxicKind {
    /// It holds the traffic for a fixed time.
    Latency,
}

/// The direction of the traffic a toxic acts on.
#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum ToxicStream {
    /// From the server to the broker.
    Downstream,
}

/// How long a latency toxic holds the traffic.
#[derive(Debug, Serialize)]
struct Latency {
    /// The time each chunk of traffic is held, in milliseconds.
    latency: u128,
    /// The most the time may vary either way, in milliseconds.
    jitter: u128,
}

/// The proxy between one broker and its PostgreSQL server.
#[derive(Debug, Clone)]
pub struct DatabaseProxy {
    /// The proxy, as its control API addresses it.
    proxy: Url,
    /// The proxy's toxics, as its control API addresses them.
    toxics: Url,
    /// The toxic that delays the server's answers, as its control API addresses it.
    answer_delay: Url,
    /// The client every request goes through.
    http: reqwest::Client,
}

impl DatabaseProxy {
    /// The proxy carrying a broker's connections to `server`.
    ///
    /// # Errors
    ///
    /// Returns [`DatabaseProxyError::Config`] when the stack runs no proxy, and [`DatabaseProxyError::Address`] when
    /// the proxy's address cannot be formed from the control API's.
    pub fn of(server: ProxiedServer) -> Result<DatabaseProxy, DatabaseProxyError> {
        let config = SuiteConfig::get().map_err(ConfigError::clone)?;
        let api = config.controls().database_proxy()?;
        Ok(DatabaseProxy {
            proxy: api.join(&format!("proxies/{server}"))?,
            toxics: api.join(&format!("proxies/{server}/toxics"))?,
            answer_delay: api.join(&format!("proxies/{server}/toxics/{ANSWER_DELAY}"))?,
            http: reqwest::Client::new(),
        })
    }

    /// Cuts the broker off its server.
    ///
    /// # Errors
    ///
    /// Returns [`DatabaseProxyError`] when the control API cannot be reached or refuses.
    pub async fn cut(&self) -> Result<(), DatabaseProxyError> {
        self.listen(Listening { enabled: false }, ProxyState::Cut).await
    }

    /// Connects the broker to its server again.
    ///
    /// # Errors
    ///
    /// Returns [`DatabaseProxyError`] when the control API cannot be reached or refuses.
    pub async fn restore(&self) -> Result<(), DatabaseProxyError> {
        self.listen(Listening { enabled: true }, ProxyState::Carrying).await
    }

    /// Holds every answer of the server for `latency` before handing it on, on the connections the proxy carries and
    /// on every new one, in place of any delay set before.
    ///
    /// # Errors
    ///
    /// Returns [`DatabaseProxyError`] when the control API cannot be reached or refuses.
    pub async fn delay(&self, latency: Duration) -> Result<(), DatabaseProxyError> {
        self.end_delay().await?;
        let toxic = Toxic {
            name: ANSWER_DELAY,
            kind: ToxicKind::Latency,
            stream: ToxicStream::Downstream,
            attributes: Latency {
                latency: latency.as_millis(),
                jitter: 0,
            },
        };
        let request = self.http.post(self.toxics.clone()); // clone: each request owns its URL
        accepted(json(request, &toxic)?, ProxyState::Delayed, Absence::Refused).await
    }

    /// Hands every answer of the server on as it arrives again; a proxy with no delay set is left as it is.
    ///
    /// # Errors
    ///
    /// Returns [`DatabaseProxyError`] when the control API cannot be reached or refuses.
    pub async fn end_delay(&self) -> Result<(), DatabaseProxyError> {
        let request = self.http.delete(self.answer_delay.clone()); // clone: each request owns its URL
        accepted(request, ProxyState::Prompt, Absence::Done).await
    }

    /// Makes the proxy listen and carry connections, or stop, as `change` asks; `state` names the result.
    async fn listen(&self, change: Listening, state: ProxyState) -> Result<(), DatabaseProxyError> {
        let request = self.http.patch(self.proxy.clone()); // clone: each request owns its URL
        accepted(json(request, &change)?, state, Absence::Refused).await
    }
}

/// What an answer that the addressed resource does not exist means for a change.
#[derive(Debug, Clone, Copy)]
enum Absence {
    /// The change is already in place.
    Done,
    /// The proxy refused the change.
    Refused,
}

/// `request` carrying `body` as JSON.
fn json(request: RequestBuilder, body: &impl Serialize) -> Result<RequestBuilder, DatabaseProxyError> {
    Ok(request.header(CONTENT_TYPE, "application/json").body(sonic_rs::to_vec(body)?))
}

/// Sends `request`, which makes the proxy `state`, and reads whether the proxy took the change.
async fn accepted(request: RequestBuilder, state: ProxyState, absence: Absence) -> Result<(), DatabaseProxyError> {
    let status = request.send().await?.status();
    match (status, absence) {
        (status, _) if status.is_success() => Ok(()),
        (StatusCode::NOT_FOUND, Absence::Done) => Ok(()),
        (status, Absence::Done | Absence::Refused) => Err(DatabaseProxyError::Refused { state, status }),
    }
}
