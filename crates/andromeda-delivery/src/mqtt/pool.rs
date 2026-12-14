//! The broker connections this process is holding open.

use crate::{
    connection_failure::ConnectionFailure,
    endpoint::mqtt::MqttEndpointConfig,
    error::TransportError,
    mqtt::{
        attempt_deadline::AttemptDeadline,
        config::MqttPoolConfig,
        connection::{ConnectionState, DISCONNECT_GRACE, MqttConnection, ReconnectState},
        connection_key::MqttConnectionKey,
        dial::MqttDialer,
        handle::MqttTransportHandle,
        health::MqttConnectionHealthSummary,
    },
};
use andromeda_outbound_http::endpoint_guard::PrivateIpGuard;
use andromeda_retry::cursor::BackoffCursor;
use dashmap::DashMap;
use futures::future::join_all;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::Mutex,
    time::{Instant, timeout_at},
};
use tracing::{debug, info};

/// How many keep-alive intervals of silence make a connection degraded.
const DEGRADED_AFTER_KEEPALIVES: u64 = 2;

/// Pooled MQTT connection manager with lifecycle management.
pub struct MqttTransportPool {
    /// Live connections, keyed by broker identity.
    connections: DashMap<MqttConnectionKey, Arc<MqttConnection>>,
    /// Reconnect backoff per broker identity, held independently of whether a
    /// live connection exists so a failed first dial still arms the backoff and
    /// a broker that is refusing connections is not dialled on every delivery.
    reconnect: DashMap<MqttConnectionKey, ReconnectState>,
    /// One dial guard per broker identity, so concurrent first-misses to the
    /// same broker cannot each open a connection and silently detach the loser's
    /// event-loop task.
    dial_locks: DashMap<MqttConnectionKey, Arc<Mutex<()>>>,
    /// Limits and timings.
    config: MqttPoolConfig,
    /// Capability that opens a broker session.
    dialer: Arc<dyn MqttDialer>,
    /// Refuses a broker resolving into address space the broker will not reach
    /// on a client's behalf.
    guard: PrivateIpGuard,
}

impl MqttTransportPool {
    /// An empty pool.
    pub fn new(config: MqttPoolConfig, dialer: Arc<dyn MqttDialer>) -> MqttTransportPool {
        MqttTransportPool {
            connections: DashMap::new(),
            reconnect: DashMap::new(),
            dial_locks: DashMap::new(),
            guard: PrivateIpGuard::new(config.addresses.clone()), // clone: the config keeps its copy
            config,
            dialer,
        }
    }

    /// Refuse a broker the private-address policy does not admit.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::PrivateIpBlocked`] or
    /// [`TransportError::DnsResolutionFailed`] when the broker host is refused.
    pub async fn check_broker(&self, endpoint: &MqttEndpointConfig) -> Result<(), TransportError> {
        self.guard
            .check_authority(endpoint.authority.host(), endpoint.authority.port())
            .await
            .map_err(|refusal| TransportError::refused(endpoint.endpoint_uri.clone(), refusal)) // clone: the error owns the endpoint it names
    }

    /// A transport handle bound to one MQTT endpoint.
    #[must_use]
    pub fn transport_for(self: &Arc<MqttTransportPool>, config: &MqttEndpointConfig) -> MqttTransportHandle {
        MqttTransportHandle::new(Arc::clone(self), config.clone()) // clone: the handle outlives the subscription it was read from
    }

    /// The longest one delivery attempt may take, opening its connection
    /// included.
    #[must_use]
    pub const fn request_timeout(&self) -> Duration {
        self.config.request_timeout
    }

    /// How often [`MqttTransportPool::mark_quiet_connections_degraded`] is
    /// meant to run.
    #[must_use]
    pub const fn health_probe_interval(&self) -> Duration {
        self.config.health_probe_interval
    }

    /// Mark every healthy connection that has gone quiet for longer than the
    /// protocol allows as degraded.
    ///
    /// This is not a probe in the sense of sending anything: MQTT's own
    /// keep-alive already does that, and a broker that has stopped answering it
    /// will stop producing packets. What this notices is the absence.
    pub async fn mark_quiet_connections_degraded(&self) {
        let quiet_threshold = self.config.keepalive.as_secs() * DEGRADED_AFTER_KEEPALIVES;
        let connections: Vec<_> = self.connections.iter().map(|entry| Arc::clone(entry.value())).collect();
        for connection in connections {
            let last = *connection.state.last_healthy.read().await;
            if last.elapsed().as_secs() > quiet_threshold && connection.state.is_healthy() {
                connection.state.mark_degraded();
                debug!(
                    host = %connection.key.authority.host(),
                    port = connection.key.authority.port(),
                    "MQTT connection marked degraded (no activity beyond 2x keepalive)"
                );
            }
        }
    }

    /// The connection for an endpoint, opening one by `deadline` if the pool
    /// has none that is answering.
    ///
    /// Waiting for another dial to the same broker, closing the connection
    /// replaced or evicted, and the dial itself all count against `deadline`,
    /// the deadline of the delivery attempt that needs the connection.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::ConnectionFailed`] when the broker is still
    /// inside its reconnect backoff, so no dial is attempted at all,
    /// [`TransportError::Timeout`] when `deadline` passes first, and otherwise
    /// whatever the dial reports: [`TransportError::ConnectionFailed`] for a
    /// refused or rejected handshake. A failed dial, and one the deadline cut
    /// short, advances the broker's backoff.
    pub async fn get_or_create_connection(&self, config: &MqttEndpointConfig, deadline: AttemptDeadline) -> Result<Arc<MqttConnection>, TransportError> {
        let key = MqttConnectionKey::from_config(config);

        // A live, answering connection needs no dial.
        if let Some(entry) = self.connections.get(&key)
            && entry.value().state.is_healthy()
        {
            return Ok(Arc::clone(entry.value()));
        }

        // Serialise dials to one broker: two concurrent first-misses must not
        // each open a connection and detach the loser's event loop.
        let dial_lock = self.dial_lock_for(&key);
        let Ok(_dialling) = timeout_at(deadline.expires(), dial_lock.lock()).await else {
            return Err(deadline.timed_out(&config.endpoint_uri));
        };

        // Another dial may have won the race while this one waited for the lock.
        if let Some(entry) = self.connections.get(&key)
            && entry.value().state.is_healthy()
        {
            return Ok(Arc::clone(entry.value()));
        }

        // A broker still inside its reconnect backoff is not dialled; the
        // delivery fails without touching it. The backoff is keyed by broker
        // identity, not by a live connection, so it holds even after the failed
        // connection was removed and on a broker that was never reached at all.
        if !self.may_dial(&key) {
            return Err(TransportError::ConnectionFailed {
                endpoint: config.endpoint_uri.clone(), // clone: the error owns the endpoint it names
                cause: ConnectionFailure::BackoffActive,
            });
        }

        // Tear down any stale connection under this key before replacing it, so
        // its event loop stops and its unacknowledged publishes fail retryably.
        if let Some((_, stale)) = self.connections.remove(&key) {
            stale.close(deadline.expires()).await;
        }

        if self.connections.len() >= self.config.max_connections {
            self.evict_stalest(deadline.expires()).await;
        }

        // An attempt whose deadline the teardown used up dials nothing: the
        // broker was never given the time to answer, so its backoff is left
        // as it is.
        if deadline.has_passed() {
            return Err(deadline.timed_out(&config.endpoint_uri));
        }

        match self.create_connection(&key, config, deadline).await {
            Ok(connection) => {
                self.clear_backoff(&key);
                let connection = Arc::new(connection);
                self.connections.insert(key, Arc::clone(&connection));
                Ok(connection)
            }
            Err(error) => {
                self.advance_backoff(&key);
                Err(error)
            }
        }
    }

    /// The dial guard for a broker, created on first need.
    fn dial_lock_for(&self, key: &MqttConnectionKey) -> Arc<Mutex<()>> {
        Arc::clone(self.dial_locks.entry(key.clone()).or_default().value())
    }

    /// Whether a broker's reconnect backoff has elapsed. A broker with no
    /// recorded backoff has never failed, or was cleared on a successful dial,
    /// and may be dialled at once.
    fn may_dial(&self, key: &MqttConnectionKey) -> bool {
        self.reconnect.get(key).is_none_or(|state| Instant::now() >= state.next_attempt_at)
    }

    /// Advance the reconnect backoff for a broker whose dial just failed, arming
    /// the entry on the first failure.
    fn advance_backoff(&self, key: &MqttConnectionKey) {
        // clone: the map stores its own copy of the key, which this fn only borrows
        let mut state = self.reconnect.entry(key.clone()).or_insert_with(|| ReconnectState {
            backoff: BackoffCursor::new(self.config.reconnect_backoff),
            next_attempt_at: Instant::now(),
        });
        let delay = state.backoff.advance();
        state.next_attempt_at = Instant::now() + delay;
    }

    /// Forget a broker's backoff once a dial to it has succeeded.
    fn clear_backoff(&self, key: &MqttConnectionKey) {
        self.reconnect.remove(key);
    }

    /// Drop the connection that has been idle longest, making room in the
    /// pool, its close done by `by`.
    async fn evict_stalest(&self, by: Instant) {
        let mut stalest_key: Option<MqttConnectionKey> = None;
        let mut stalest_time = Instant::now();

        let connections: Vec<_> = self.connections.iter().map(|entry| (entry.key().clone(), Arc::clone(entry.value()))).collect();
        for (key, connection) in connections {
            let last = *connection.state.last_healthy.read().await;
            if last < stalest_time {
                stalest_time = last;
                stalest_key = Some(key);
            }
        }

        if let Some(key) = stalest_key
            && let Some((_, connection)) = self.connections.remove(&key)
        {
            info!(
                host = %key.authority.host(),
                port = key.authority.port(),
                "evicted stalest MQTT connection to make room in pool"
            );
            connection.close(by).await;
        }
    }

    /// Open a connection to the broker the key names, by `deadline`.
    async fn create_connection(
        &self,
        key: &MqttConnectionKey,
        config: &MqttEndpointConfig,
        deadline: AttemptDeadline,
    ) -> Result<MqttConnection, TransportError> {
        let state = Arc::new(ConnectionState::connected());
        let (client, event_loop) = deadline
            .bound(&config.endpoint_uri, self.dialer.dial(key, config, &self.config, &state))
            .await?;

        Ok(MqttConnection {
            client,
            state,
            key: key.clone(), // clone: the connection outlives the lookup that created it
            event_loop,
        })
    }

    /// Health summaries for every pooled connection.
    pub async fn connection_health_summaries(&self) -> Vec<MqttConnectionHealthSummary> {
        let connections: Vec<_> = self.connections.iter().map(|entry| Arc::clone(entry.value())).collect();
        let mut summaries = Vec::with_capacity(connections.len());
        for connection in connections {
            let last = *connection.state.last_healthy.read().await;
            let sys = connection.state.sys_data.read().await;
            summaries.push(MqttConnectionHealthSummary {
                authority: connection.key.authority.clone(), // clone: the summary outlives the pool entry it was read from
                version: connection.key.version,
                health: connection.state.health.load(),
                seconds_since_healthy: last.elapsed().as_secs(),
                broker_uptime: sys.broker_uptime.clone(),
                broker_version: sys.broker_version.clone(),
                clients_connected: sys.clients_connected.clone(),
            });
        }
        summaries
    }

    /// Disconnect every pooled connection, all at once, so shutdown takes one
    /// [`DISCONNECT_GRACE`] at most rather than one for each connection.
    pub async fn shutdown_all(&self) {
        let connections: Vec<_> = self.connections.iter().map(|entry| Arc::clone(entry.value())).collect();
        let by = Instant::now() + DISCONNECT_GRACE;
        join_all(connections.iter().map(|connection| connection.close(by))).await;
        self.connections.clear();
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        endpoint::{
            mqtt::{MqttEndpointConfig, MqttQoS, MqttVersion},
            topic::MqttTopic,
        },
        error::TransportError,
        failure_class::FailureClass,
        host_port::HostPort,
        mqtt::{
            ack::AckKind,
            attempt_deadline::AttemptDeadline,
            client_tls::mqtt_client_tls,
            config::MqttPoolConfig,
            connection::{ConnectionState, DISCONNECT_GRACE, MqttClientVariant, MqttConnection},
            connection_key::MqttConnectionKey,
            dial::{DialFuture, MqttDialer, RumqttcDialer},
            event_loop_task::EventLoopTask,
            health::ConnectionHealth,
            loopback_server::{LoopbackServer, Publishes, notification, pool},
            packet_ceiling::MqttPacketCeiling,
            pool::MqttTransportPool,
        },
        outcome::DeliveryOutcome,
        transport::NotificationTransport,
    };
    use andromeda_configuration::mqtt_packet_limit::MqttPacketLimit;
    use andromeda_ngsi_ld_lexicon::positive_milliseconds::PositiveMilliseconds;
    use andromeda_retry::{growth::Growth, schedule::BackoffSchedule};
    use pretty_assertions::assert_eq;
    use std::{
        future::pending,
        str::FromStr,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{
        task::JoinSet,
        time::{Instant, sleep, timeout},
    };
    use url::Url;

    /// An endpoint whose broker refuses connections: port 1 on the loopback is
    /// never listening, so a dial fails fast rather than timing out.
    fn refused_endpoint() -> MqttEndpointConfig {
        MqttEndpointConfig {
            authority: HostPort::from_str("127.0.0.1:1").expect("a valid authority"),
            topic: MqttTopic::from_str("andromeda/test").expect("a valid topic"),
            endpoint_uri: Url::parse("mqtt://127.0.0.1:1/andromeda/test").expect("a valid endpoint URI"),
            use_tls: false,
            version: MqttVersion::V311,
            qos: MqttQoS::AtMost,
            username: None,
            password: None,
        }
    }

    /// A key for a hand-built connection that never dials.
    fn test_key() -> MqttConnectionKey {
        MqttConnectionKey {
            authority: HostPort::from_str("127.0.0.1:1883").expect("a valid authority"),
            use_tls: false,
            version: MqttVersion::V311,
            username: None,
            password_hash: None,
        }
    }

    /// A deterministic dial capability that creates inert clients without a socket.
    struct ScriptedDialer {
        /// Number of calls made through the pool.
        calls: AtomicUsize,
    }

    impl ScriptedDialer {
        /// A dialer whose every scripted dial succeeds.
        const fn succeeding() -> ScriptedDialer {
            ScriptedDialer { calls: AtomicUsize::new(0) }
        }
    }

    impl MqttDialer for ScriptedDialer {
        fn dial<'a>(
            &'a self,
            _key: &'a MqttConnectionKey,
            _endpoint: &'a MqttEndpointConfig,
            _pool: &'a MqttPoolConfig,
            _state: &'a Arc<ConnectionState>,
        ) -> DialFuture<'a> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Box::pin(async {
                let (client, _eventloop) = rumqttc::AsyncClient::new(rumqttc::MqttOptions::new("scripted", "127.0.0.1", 1883), 8);
                Ok((
                    MqttClientVariant::V311 {
                        client,
                        packet_ceiling: MqttPacketCeiling::Configured(MqttPoolConfig::default().max_packet_size),
                    },
                    EventLoopTask::start(pending()),
                ))
            })
        }
    }

    #[tokio::test]
    async fn a_pool_that_has_opened_nothing_reports_no_connections() {
        let pool = MqttTransportPool::new(
            MqttPoolConfig::default(),
            Arc::new(RumqttcDialer::new(
                mqtt_client_tls().expect("the system trust store yields a TLS client configuration"),
            )),
        );
        assert!(pool.connection_health_summaries().await.is_empty());
    }

    #[tokio::test]
    async fn a_scripted_dial_is_reused_for_the_same_connection_key() {
        let dialer = Arc::new(ScriptedDialer::succeeding());
        let pool = MqttTransportPool::new(MqttPoolConfig::default(), Arc::clone(&dialer) as Arc<dyn MqttDialer>);
        let endpoint = refused_endpoint();

        let first = pool.get_or_create_connection(&endpoint, patient()).await.expect("scripted dial succeeds");
        let second = pool.get_or_create_connection(&endpoint, patient()).await.expect("healthy connection is reused");

        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(dialer.calls.load(Ordering::Relaxed), 1);
    }

    /// The keep-alive is one second, so a connection is quiet for too long once
    /// more than two whole seconds pass without a packet; three is past that.
    #[tokio::test]
    async fn a_sweep_marks_a_connection_quiet_beyond_twice_its_keepalive_degraded_and_leaves_an_answering_one_healthy() {
        let config = MqttPoolConfig {
            keepalive: Duration::from_secs(1),
            ..MqttPoolConfig::default()
        };
        let pool = MqttTransportPool::new(config, Arc::new(ScriptedDialer::succeeding()));
        let quiet = pool
            .get_or_create_connection(&refused_endpoint(), patient())
            .await
            .expect("scripted dial succeeds");
        let answering = pool
            .get_or_create_connection(
                &MqttEndpointConfig {
                    authority: HostPort::from_str("127.0.0.1:2").expect("a valid authority"),
                    endpoint_uri: Url::parse("mqtt://127.0.0.1:2/andromeda/test").expect("a valid endpoint URI"),
                    ..refused_endpoint()
                },
                patient(),
            )
            .await
            .expect("scripted dial succeeds");
        *quiet.state.last_healthy.write().await = Instant::now()
            .checked_sub(Duration::from_secs(3))
            .expect("the clock reaches three seconds back");

        pool.mark_quiet_connections_degraded().await;

        assert_eq!(quiet.state.health.load(), ConnectionHealth::Degraded);
        assert_eq!(answering.state.health.load(), ConnectionHealth::Healthy);
    }

    #[tokio::test]
    async fn a_failed_dial_arms_the_backoff_so_the_next_attempt_is_refused_until_it_lifts() {
        // A short, jitter-free backoff so the test's timing is deterministic.
        let config = MqttPoolConfig {
            reconnect_backoff: BackoffSchedule::new(Duration::from_millis(200), Duration::from_millis(400), Growth::Doubling),
            ..MqttPoolConfig::default()
        };
        let pool = MqttTransportPool::new(
            config,
            Arc::new(RumqttcDialer::new(
                mqtt_client_tls().expect("the system trust store yields a TLS client configuration"),
            )),
        );
        let endpoint = refused_endpoint();

        // First dial: the broker refuses, so the connection fails and the backoff
        // arms, even though no connection was ever inserted under the key.
        assert!(pool.get_or_create_connection(&endpoint, patient()).await.is_err());

        // Second dial, immediately: inside the backoff window, refused without a
        // dial. The backoff is keyed by broker, so it holds although no connection
        // was ever inserted.
        let refused = pool
            .get_or_create_connection(&endpoint, patient())
            .await
            .map(drop)
            .expect_err("the backoff refuses");
        assert!(refused.to_string().contains("backoff active"), "{refused}");

        // Once the backoff elapses, a dial is permitted again (and fails on its
        // own terms, since the broker is still not there).
        sleep(Duration::from_millis(500)).await;
        let permitted = pool
            .get_or_create_connection(&endpoint, patient())
            .await
            .map(drop)
            .expect_err("the broker is still down");
        assert!(!permitted.to_string().contains("backoff active"), "{permitted}");
    }

    /// How long a close, a shutdown or a delivery that replaces a connection
    /// may take before the test reads it as waiting on the connection.
    const PROMPTLY: Duration = Duration::from_secs(1);

    #[tokio::test]
    async fn closing_a_connection_fails_pending_publishes_and_aborts_the_event_loop() {
        // A client whose own event loop is gone, so it drops the DISCONNECT.
        let (client, _) = rumqttc::AsyncClient::new(rumqttc::MqttOptions::new("test", "127.0.0.1", 1883), 8);
        let state = Arc::new(ConnectionState::connected());
        let mut ack = state.acks().register(AckKind::PubAck);
        // A stand-in event loop that never ends on its own, so only the abort can stop it.
        let event_loop = EventLoopTask::start(pending());
        let connection = MqttConnection {
            client: MqttClientVariant::V311 {
                client,
                packet_ceiling: MqttPacketCeiling::Configured(MqttPoolConfig::default().max_packet_size),
            },
            state: Arc::clone(&state),
            key: test_key(),
            event_loop,
        };

        connection.close(Instant::now() + PROMPTLY).await;

        // Closing the tracker resolved the waiter to a cancellation the delivery path retries.
        assert!(ack.try_recv().is_err(), "the pending publish is failed when the connection closes");
        timeout(PROMPTLY, connection.event_loop.ended()).await.expect("the event loop task is aborted");
    }

    /// The publishes the 3.1.1 client keeps unacknowledged, after which its
    /// event loop takes no request.
    const IN_FLIGHT: usize = 100;

    /// The deliveries that fill the 64 places of the client's request queue
    /// behind [`IN_FLIGHT`] and leave more waiting for room in it.
    const BURST: usize = 200;

    /// An acknowledgement window no delivery in these tests reaches, so each
    /// waits on its connection alone.
    const PATIENT: Duration = Duration::from_secs(60);

    /// How long the deliveries of a stall get, once the server holds
    /// [`IN_FLIGHT`] publishes, to reach the point they wait at: what is left
    /// is in memory.
    const SETTLE: Duration = Duration::from_millis(200);

    /// A pool whose deliveries wait as long as [`PATIENT`] for an
    /// acknowledgement, holding at most `max_connections`.
    fn patient_pool(max_connections: usize) -> Arc<MqttTransportPool> {
        pool(MqttPoolConfig {
            max_connections,
            request_timeout: PATIENT,
            ..MqttPoolConfig::default()
        })
    }

    /// A deadline no dial or close in these tests reaches.
    fn patient() -> AttemptDeadline {
        AttemptDeadline::starting_now(PATIENT)
    }

    /// Start `deliveries` `QoS` 1 deliveries to `endpoint` at `server`, which
    /// acknowledges none, and return once they wait: the first [`IN_FLIGHT`]
    /// for an acknowledgement, the next 64 in the client's request queue, and
    /// the rest for room in it.
    async fn stall(
        pool: &Arc<MqttTransportPool>,
        server: &LoopbackServer,
        endpoint: &MqttEndpointConfig,
        deliveries: usize,
    ) -> JoinSet<Result<DeliveryOutcome, TransportError>> {
        let mut stalled = JoinSet::new();
        for _ in 0..deliveries {
            let handle = pool.transport_for(endpoint);
            let request = notification(endpoint, 64);
            stalled.spawn(async move { handle.deliver(&request).await });
        }
        timeout(PATIENT, async {
            while server.publishes() < IN_FLIGHT {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the server holds every publish the client keeps unacknowledged");
        sleep(SETTLE).await;
        stalled
    }

    /// Every delivery in `stalled` ends promptly with a connection failure the
    /// delivery queue retries.
    async fn assert_failed_retryably(stalled: JoinSet<Result<DeliveryOutcome, TransportError>>) {
        let outcomes = timeout(PROMPTLY, stalled.join_all()).await.expect("every delivery ends with its connection");
        for outcome in outcomes {
            let failure = outcome.map(drop).expect_err("no publish was acknowledged");
            assert!(matches!(failure, TransportError::ConnectionFailed { .. }), "{failure:?}");
            assert_eq!(failure.class(), FailureClass::Unavailable, "{failure:?}");
        }
    }

    #[tokio::test]
    async fn shutting_down_beside_a_full_request_queue_returns_at_once_and_fails_every_delivery_waiting_on_it() {
        let server = LoopbackServer::mqtt_311(Publishes::Withheld).await;
        let pool = patient_pool(MqttPoolConfig::default().max_connections);
        let stalled = stall(&pool, &server, &server.endpoint(MqttQoS::AtLeast), BURST).await;

        timeout(PROMPTLY, pool.shutdown_all())
            .await
            .expect("shutdown does not wait for room in the queue");

        assert_failed_retryably(stalled).await;
        assert_eq!(server.disconnects(), 0, "the full queue had no room for a DISCONNECT");
    }

    /// The health sweep marks a connection degraded once it has heard nothing
    /// for twice its keep-alive, and the pool replaces any connection that is
    /// not healthy.
    #[tokio::test]
    async fn a_quiet_connection_whose_request_queue_is_full_is_replaced_at_once_by_the_next_delivery() {
        let server = LoopbackServer::mqtt_311(Publishes::Withheld).await;
        let endpoint = server.endpoint(MqttQoS::AtLeast);
        let pool = patient_pool(MqttPoolConfig::default().max_connections);
        let stalled = stall(&pool, &server, &endpoint, BURST).await;
        let quiet = pool
            .get_or_create_connection(&endpoint, patient())
            .await
            .expect("the stalled connection is pooled");
        quiet.state.mark_degraded();
        let mut next = notification(&endpoint, 64);
        next.timeout = Some(sonic_rs::from_str::<PositiveMilliseconds>("300").expect("a positive millisecond count"));

        let outcome = timeout(PROMPTLY, pool.transport_for(&endpoint).deliver(&next))
            .await
            .expect("the delivery does not wait for room in the replaced connection's queue");

        let failure = outcome.map(drop).expect_err("the new connection's publish is not acknowledged either");
        assert!(matches!(failure, TransportError::Timeout { .. }), "{failure:?}");
        assert_eq!(server.sessions(), 2, "the delivery ran on a new connection");
        assert_failed_retryably(stalled).await;
    }

    #[tokio::test]
    async fn evicting_a_connection_whose_request_queue_is_full_lets_the_delivery_needing_its_place_through() {
        let stalling = LoopbackServer::mqtt_311(Publishes::Withheld).await;
        let answering = LoopbackServer::mqtt_311(Publishes::Acknowledged).await;
        let pool = patient_pool(1);
        let stalled = stall(&pool, &stalling, &stalling.endpoint(MqttQoS::AtLeast), BURST).await;
        let endpoint = answering.endpoint(MqttQoS::AtLeast);

        let outcome = timeout(PROMPTLY, pool.transport_for(&endpoint).deliver(&notification(&endpoint, 64)))
            .await
            .expect("the delivery does not wait for room in the evicted connection's queue")
            .expect("the answering server acknowledges the publish");

        assert!(matches!(outcome, DeliveryOutcome::Success { .. }), "{outcome:?}");
        assert_failed_retryably(stalled).await;
    }

    #[tokio::test]
    async fn closing_a_connection_with_room_in_its_request_queue_sends_the_server_a_disconnect() {
        for server in [
            LoopbackServer::mqtt_311(Publishes::Acknowledged).await,
            LoopbackServer::mqtt_5(MqttPacketLimit::DEFAULT.octets(), Publishes::Acknowledged).await,
        ] {
            let endpoint = server.endpoint(MqttQoS::AtLeast);
            let pool = pool(MqttPoolConfig::default());
            let outcome = pool
                .transport_for(&endpoint)
                .deliver(&notification(&endpoint, 64))
                .await
                .expect("the server acknowledges the publish");
            assert!(matches!(outcome, DeliveryOutcome::Success { .. }), "{outcome:?}");

            timeout(PROMPTLY, pool.shutdown_all()).await.expect("shutdown returns");

            let read = timeout(PROMPTLY, async {
                while server.disconnects() == 0 {
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
            assert!(read.is_ok(), "{}: the server reads a DISCONNECT", endpoint.version);
            assert_eq!(server.disconnects(), 1, "{}", endpoint.version);
        }
    }

    /// Ten requests wait in each queue, leaving room for the DISCONNECT, but an
    /// event loop with every publish it may keep unacknowledged out takes none
    /// of them. Three such connections closed one after another would take
    /// three graces.
    #[tokio::test]
    async fn shutting_down_beside_event_loops_that_take_no_requests_returns_after_one_disconnect_grace() {
        let pool = patient_pool(MqttPoolConfig::default().max_connections);
        let mut servers = Vec::new();
        let mut stalls = Vec::new();
        for _ in 0..3 {
            let server = LoopbackServer::mqtt_311(Publishes::Withheld).await;
            stalls.push(stall(&pool, &server, &server.endpoint(MqttQoS::AtLeast), IN_FLIGHT + 10).await);
            servers.push(server);
        }

        timeout(DISCONNECT_GRACE + PROMPTLY, pool.shutdown_all())
            .await
            .expect("shutdown waits one grace for every DISCONNECT at once");

        for stalled in stalls {
            assert_failed_retryably(stalled).await;
        }
        for server in servers {
            assert_eq!(server.disconnects(), 0, "the event loop never wrote the DISCONNECT");
        }
    }

    /// Ten requests wait in the queue, leaving room for the DISCONNECT, but the
    /// event loop takes none of them, so closing the connection would wait a
    /// whole [`DISCONNECT_GRACE`] for it.
    #[tokio::test]
    async fn replacing_a_quiet_connection_whose_event_loop_takes_no_requests_ends_by_the_deadline_of_the_delivery_replacing_it() {
        let server = LoopbackServer::mqtt_311(Publishes::Withheld).await;
        let endpoint = server.endpoint(MqttQoS::AtLeast);
        let pool = patient_pool(MqttPoolConfig::default().max_connections);
        let stalled = stall(&pool, &server, &endpoint, IN_FLIGHT + 10).await;
        let quiet = pool
            .get_or_create_connection(&endpoint, patient())
            .await
            .expect("the stalled connection is pooled");
        quiet.state.mark_degraded();
        let allowed = Duration::from_millis(300);
        let mut next = notification(&endpoint, 64);
        next.timeout = Some(sonic_rs::from_str::<PositiveMilliseconds>("300").expect("a positive millisecond count"));

        let started = Instant::now();
        let failure = pool
            .transport_for(&endpoint)
            .deliver(&next)
            .await
            .map(drop)
            .expect_err("the close uses up the delivery's deadline");
        let took = started.elapsed();

        assert!(
            matches!(failure, TransportError::Timeout { duration, .. } if duration == allowed),
            "{failure:?}"
        );
        assert!(took < DISCONNECT_GRACE, "the close waited past the delivery's deadline: {took:?}");
        assert_eq!(server.sessions(), 1, "a delivery whose deadline the close used up dials nothing");
        assert_failed_retryably(stalled).await;

        let after = pool
            .transport_for(&endpoint)
            .deliver(&next)
            .await
            .map(drop)
            .expect_err("the new connection's publish is not acknowledged either");
        assert!(matches!(after, TransportError::Timeout { .. }), "the broker's backoff is not armed: {after:?}");
        assert_eq!(server.sessions(), 2, "the next delivery opened a new connection");
    }
}
