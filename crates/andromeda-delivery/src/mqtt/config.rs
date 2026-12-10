//! How the MQTT connection pool is tuned.

use andromeda_configuration::mqtt_packet_limit::MqttPacketLimit;
use andromeda_outbound_http::address_policy::AddressPolicy;
use andromeda_retry::{growth::Growth, jitter::Jitter, schedule::BackoffSchedule};
use std::time::Duration;

/// Default number of broker connections held open.
const DEFAULT_MAX_CONNECTIONS: usize = 100;

/// Default MQTT keep-alive interval.
const DEFAULT_KEEPALIVE: Duration = Duration::from_secs(30);

/// Default interval between sweeps for connections that have gone quiet.
const DEFAULT_HEALTH_PROBE_INTERVAL: Duration = Duration::from_secs(30);

/// Default for the longest one delivery attempt may take, the default of
/// `notifications.delivery.request_timeout`.
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Shortest wait before retrying a broker that refused a connection.
const RECONNECT_MIN_DELAY: Duration = Duration::from_secs(1);

/// Longest wait before retrying a broker that refused a connection.
const RECONNECT_MAX_DELAY: Duration = Duration::from_secs(60);

/// The wait before redialling a broker that refused a connection: doubling
/// with each consecutive failure, and jittered upwards so the brokers a network
/// fault cut off together are not all redialled together.
const RECONNECT_BACKOFF: BackoffSchedule = BackoffSchedule::new(RECONNECT_MIN_DELAY, RECONNECT_MAX_DELAY, Growth::Doubling).with_jitter(Jitter::Additive);

/// MQTT connection pool configuration.
#[derive(Debug, Clone)]
pub struct MqttPoolConfig {
    /// How many broker connections may be held open at once.
    pub max_connections: usize,
    /// The MQTT keep-alive interval.
    pub keepalive: Duration,
    /// The backoff applied between reconnection attempts.
    pub reconnect_backoff: BackoffSchedule,
    /// How often connections are swept for having gone quiet.
    pub health_probe_interval: Duration,
    /// The longest one delivery attempt may take, from checking the broker's
    /// address to the publish completing, opening or replacing its connection
    /// included. A `QoS` 0 publish completes once the client has written it, a
    /// `QoS` 1 or 2 publish once the broker acknowledges it, and only for
    /// those may an endpoint's own `timeout` shorten this. An attempt that
    /// runs out of time is a retryable failure.
    pub request_timeout: Duration,
    /// The largest packet a connection writes or reads. An MQTT 5 server that
    /// announces a smaller maximum lowers what is written to it.
    pub max_packet_size: MqttPacketLimit,
    /// Which resolved addresses a broker may be dialled at.
    pub addresses: AddressPolicy,
}

impl Default for MqttPoolConfig {
    fn default() -> MqttPoolConfig {
        MqttPoolConfig {
            max_connections: DEFAULT_MAX_CONNECTIONS,
            keepalive: DEFAULT_KEEPALIVE,
            reconnect_backoff: RECONNECT_BACKOFF,
            health_probe_interval: DEFAULT_HEALTH_PROBE_INTERVAL,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            max_packet_size: MqttPacketLimit::DEFAULT,
            addresses: AddressPolicy::default(),
        }
    }
}
