//! Publishing one notification to one MQTT endpoint.

use crate::{
    connection_failure::ConnectionFailure,
    delivery_deadline::delivery_deadline,
    endpoint::mqtt::{MqttEndpointConfig, MqttQoS},
    error::TransportError,
    mqtt::{ack::AckKind, connection::MqttConnection, envelope::build_envelope, outgoing_publish::OutgoingPublish, pool::MqttTransportPool},
    outcome::{DeliveryOutcome, delivery_metric_outcome},
    request::DeliveryRequest,
    transport::NotificationTransport,
};
use andromeda_telemetry::delivery_ops::DeliveryTimer;
use async_trait::async_trait;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::oneshot,
    time::{Instant, timeout_at},
};
use tracing::info;

/// Per-endpoint MQTT transport handle.
///
/// Holds the endpoint rather than a connection: which connection serves it is
/// the pool's decision and may change between deliveries.
pub struct MqttTransportHandle {
    /// The pool the connection is drawn from.
    pool: Arc<MqttTransportPool>,
    /// The endpoint this handle publishes to.
    config: MqttEndpointConfig,
}

impl MqttTransportHandle {
    /// Bind a handle to one endpoint on a pool.
    #[must_use]
    pub const fn new(pool: Arc<MqttTransportPool>, config: MqttEndpointConfig) -> MqttTransportHandle {
        MqttTransportHandle { pool, config }
    }

    /// What completes a publish at this endpoint's `QoS`.
    const fn completing_ack(&self) -> AckKind {
        match self.config.qos {
            MqttQoS::AtMost => AckKind::Written,
            MqttQoS::AtLeast => AckKind::PubAck,
            MqttQoS::Exactly => AckKind::PubComp,
        }
    }

    /// A successful delivery outcome, logged.
    fn succeeded(&self, start: Instant) -> DeliveryOutcome {
        info!(
            version = %self.config.version,
            endpoint = %self.config.endpoint_uri,
            topic = %self.config.topic,
            "MQTT publish succeeded"
        );
        DeliveryOutcome::Success {
            status_code: None,
            duration: start.elapsed(),
        }
    }
}

#[async_trait]
impl NotificationTransport for MqttTransportHandle {
    async fn deliver(&self, request: &DeliveryRequest) -> Result<DeliveryOutcome, TransportError> {
        // One delivery attempt, timed and counted as a whole; for MQTT the
        // measured span is connection acquisition, enqueue and acknowledgement.
        let timer = DeliveryTimer::start();
        let result = self.deliver_inner(request).await;
        timer.finish(delivery_metric_outcome(&result));
        result
    }
}

impl MqttTransportHandle {
    /// The delivery body itself, wrapped by [`MqttTransportHandle::deliver`] for timing.
    ///
    /// One deadline covers waiting for the connection's publish lock, handing
    /// the packet to the client and its completion, so an attempt ends by it
    /// whatever the MQTT server does.
    async fn deliver_inner(&self, request: &DeliveryRequest) -> Result<DeliveryOutcome, TransportError> {
        self.pool.check_broker(&self.config).await?;
        let connection = self.pool.get_or_create_connection(&self.config).await?;
        let start = Instant::now();
        let envelope = build_envelope(request)?;
        let outgoing = OutgoingPublish::admitted(&connection.client, &self.config.topic, self.config.qos, request, envelope)?;
        let completes_on = self.completing_ack();

        // QoS 0 is never acknowledged, so it is delivered once the client has
        // written it; a packet the client refuses to write ends the
        // connection, which fails the waiter instead. Table 5.2.15-1 confines
        // the endpoint's `timeout` to a binding whose "protocol always returns
        // a response", which QoS 0 is not, so only the broker-wide window
        // bounds the wait.
        //
        // QoS 1/2 is delivered only once the broker acknowledges it (PUBACK /
        // PUBCOMP). Until then it must not be reported delivered, or an unacked
        // packet the event loop later drops would never retransmit. Here MQTT
        // does always respond, so the endpoint's deadline is honoured under the
        // rule the HTTP binding follows: "the NGSI-LD system can override this
        // value", and the pool's acknowledgement window is that system value.
        let (deadline, lost) = match completes_on {
            AckKind::Written => (self.pool.publish_ack_timeout(), ConnectionFailure::PublishNotWritten),
            AckKind::PubAck | AckKind::PubComp => (
                delivery_deadline(request.timeout, self.pool.publish_ack_timeout()),
                ConnectionFailure::AcknowledgementLost,
            ),
        };
        let expires = start + deadline;
        let completion = self.enqueue(&connection, outgoing, completes_on, expires, deadline).await?;
        match timeout_at(expires, completion).await {
            Ok(Ok(())) => Ok(self.succeeded(start)),
            Ok(Err(_cancelled)) => Err(TransportError::ConnectionFailed {
                endpoint: self.config.endpoint_uri.clone(), // clone: the error owns the endpoint it names
                cause: lost,
            }),
            // The publish did not complete within the allowed time; the
            // delivery queue retransmits rather than assuming it arrived.
            Err(_elapsed) => Err(self.timed_out(deadline)),
        }
    }

    /// Register the publish's waiter and hand its packet to the client, both
    /// by `expires`, returning the receiver its completion resolves.
    ///
    /// Both happen under one lock, so the event loop meets waiters in the
    /// order it writes their packets.
    async fn enqueue(
        &self,
        connection: &MqttConnection,
        outgoing: OutgoingPublish<'_>,
        completes_on: AckKind,
        expires: Instant,
        deadline: Duration,
    ) -> Result<oneshot::Receiver<()>, TransportError> {
        let Ok(_publish_guard) = timeout_at(expires, connection.state.publish_lock.lock()).await else {
            return Err(self.timed_out(deadline));
        };
        let completion = connection.state.acks().register(completes_on);
        match timeout_at(expires, outgoing.publish(&self.config.topic)).await {
            Ok(Ok(())) => Ok(completion),
            Ok(Err(cause)) => {
                // The packet never reached the event loop, so its waiter never
                // will; drop it before it desynchronises the tracker.
                connection.state.acks().cancel_last_registered();
                connection.state.mark_unhealthy();
                Err(TransportError::ConnectionFailed {
                    endpoint: self.config.endpoint_uri.clone(), // clone: the error owns the endpoint it names
                    cause,
                })
            }
            // The client's request queue had no room for the packet by the
            // deadline, so the session is not taking publishes as they come.
            // The client may have taken this one as the deadline passed, so
            // the tracker cannot tell which waiter a later packet belongs to:
            // the connection is abandoned, under the lock so no publish
            // registers on it meanwhile.
            Err(_elapsed) => {
                connection.abandon();
                Err(self.timed_out(deadline))
            }
        }
    }

    /// The failure of an attempt that did not complete within `deadline`.
    fn timed_out(&self, deadline: Duration) -> TransportError {
        TransportError::Timeout {
            endpoint: self.config.endpoint_uri.clone(), // clone: the error owns the endpoint it names
            duration: deadline,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        endpoint::mqtt::MqttQoS,
        error::TransportError,
        failure_class::FailureClass,
        mqtt::{
            config::MqttPoolConfig,
            envelope::build_envelope,
            handle::MqttTransportHandle,
            loopback_server::{LoopbackServer, Publishes, notification, pool},
            pool::MqttTransportPool,
        },
        outcome::DeliveryOutcome,
        oversized_notification::OversizedNotification,
        request::DeliveryRequest,
        transport::NotificationTransport,
    };
    use andromeda_configuration::{
        address_rule::AddressRule,
        human_byte_size::HumanByteSize,
        mqtt_packet_limit::MqttPacketLimit,
        schema::private_addresses::PrivateAddresses,
    };
    use andromeda_outbound_http::address_policy::AddressPolicy;
    use std::{sync::Arc, time::Duration};
    use tokio::{task::JoinSet, time::timeout};

    const MIB: usize = 1024 * 1024;

    fn packet_limit_mib(mib: u64) -> MqttPacketLimit {
        MqttPacketLimit::try_from(HumanByteSize::mib(mib)).expect("a limit within the protocol")
    }

    #[tokio::test]
    async fn a_20_mib_notification_is_acknowledged_at_qos_1_under_the_default_packet_limit() {
        let server = LoopbackServer::mqtt_311(Publishes::Acknowledged).await;
        let endpoint = server.endpoint(MqttQoS::AtLeast);
        let request = notification(&endpoint, 20 * MIB);
        let handle = pool(MqttPoolConfig::default()).transport_for(&endpoint);

        let outcome = handle.deliver(&request).await.expect("the notification is acknowledged");

        assert!(matches!(outcome, DeliveryOutcome::Success { .. }), "{outcome:?}");
        let envelope = build_envelope(&request).expect("the envelope is written");
        pretty_assertions::assert_eq!(server.last_payload(), envelope.len());
    }

    #[tokio::test]
    async fn a_qos_0_notification_is_delivered_once_the_client_has_written_it() {
        let server = LoopbackServer::mqtt_311(Publishes::Acknowledged).await;
        let endpoint = server.endpoint(MqttQoS::AtMost);
        let handle = pool(MqttPoolConfig::default()).transport_for(&endpoint);

        let outcome = handle.deliver(&notification(&endpoint, 64)).await.expect("the notification is written");

        assert!(matches!(outcome, DeliveryOutcome::Success { .. }), "{outcome:?}");
    }

    /// The oversized notification is refused before the client sees it, so
    /// the connection survives and carries the next notification.
    #[tokio::test]
    async fn a_qos_0_notification_over_the_packet_limit_is_refused_without_a_retry_and_the_connection_stays_up() {
        let server = LoopbackServer::mqtt_311(Publishes::Acknowledged).await;
        let endpoint = server.endpoint(MqttQoS::AtMost);
        let config = MqttPoolConfig {
            max_packet_size: packet_limit_mib(1),
            ..MqttPoolConfig::default()
        };
        let handle = pool(config).transport_for(&endpoint);

        let refused = handle
            .deliver(&notification(&endpoint, 2 * MIB))
            .await
            .map(drop)
            .expect_err("the notification is too large");
        assert!(
            matches!(
                refused,
                TransportError::Oversized(OversizedNotification::MaxMqttPacket { limit: 1_048_576, .. })
            ),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(refused.class(), FailureClass::Permanent, "every attempt would publish the same packet");

        let small = notification(&endpoint, 64);
        let outcome = handle.deliver(&small).await.expect("the connection still delivers");
        assert!(matches!(outcome, DeliveryOutcome::Success { .. }), "{outcome:?}");
    }

    /// The announced maximum is refused before the client sees the packet, so
    /// nothing reaches the server and the connection carries the next
    /// notification.
    #[tokio::test]
    async fn an_mqtt_5_notification_over_the_maximum_the_server_announced_is_refused_naming_the_server_and_max_mqtt_packet() {
        let server = LoopbackServer::mqtt_5(1_048_576, Publishes::Acknowledged).await;
        let endpoint = server.endpoint(MqttQoS::AtLeast);
        let handle = pool(MqttPoolConfig::default()).transport_for(&endpoint);

        let refused = handle
            .deliver(&notification(&endpoint, 2 * MIB))
            .await
            .map(drop)
            .expect_err("the notification exceeds the announced maximum");
        assert!(
            matches!(
                refused,
                TransportError::Oversized(OversizedNotification::MqttServerAnnounced {
                    announced: 1_048_576,
                    configured: 134_217_728,
                    ..
                })
            ),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(refused.class(), FailureClass::Permanent, "every attempt would publish the same packet");
        pretty_assertions::assert_eq!(server.publishes(), 0, "nothing was published to the server");

        let small = notification(&endpoint, 64);
        let outcome = handle.deliver(&small).await.expect("the connection still delivers");
        assert!(matches!(outcome, DeliveryOutcome::Success { .. }), "{outcome:?}");
        pretty_assertions::assert_eq!(server.last_payload(), build_envelope(&small).expect("the envelope is written").len());
    }

    #[tokio::test]
    async fn an_mqtt_5_notification_over_max_mqtt_packet_is_refused_naming_it_when_the_server_announced_more() {
        let server = LoopbackServer::mqtt_5(2 * 1_048_576, Publishes::Acknowledged).await;
        let endpoint = server.endpoint(MqttQoS::AtLeast);
        let config = MqttPoolConfig {
            max_packet_size: packet_limit_mib(1),
            ..MqttPoolConfig::default()
        };
        let handle = pool(config).transport_for(&endpoint);

        let refused = handle
            .deliver(&notification(&endpoint, MIB + MIB / 2))
            .await
            .map(drop)
            .expect_err("the notification exceeds max_mqtt_packet");
        assert!(
            matches!(
                refused,
                TransportError::Oversized(OversizedNotification::MaxMqttPacket { limit: 1_048_576, .. })
            ),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(server.publishes(), 0, "nothing was published to the server");
    }

    #[tokio::test]
    async fn a_loopback_broker_is_refused_before_it_is_dialled_when_private_addresses_are_refused() {
        let server = LoopbackServer::mqtt_311(Publishes::Acknowledged).await;
        let endpoint = server.endpoint(MqttQoS::AtLeast);
        let config = MqttPoolConfig {
            addresses: AddressPolicy::new(PrivateAddresses::Refused, Vec::new(), Vec::new()),
            ..MqttPoolConfig::default()
        };
        let handle = pool(config).transport_for(&endpoint);

        let refused = handle
            .deliver(&notification(&endpoint, 64))
            .await
            .map(drop)
            .expect_err("a loopback broker is refused");

        assert!(matches!(refused, TransportError::PrivateIpBlocked { .. }), "{refused:?}");
        pretty_assertions::assert_eq!(refused.class(), FailureClass::Permanent);
        pretty_assertions::assert_eq!(server.publishes(), 0, "nothing was published to the refused broker");
    }

    fn loopback_rule() -> Vec<AddressRule> {
        vec!["127.0.0.0/8".parse().expect("a well-formed rule")]
    }

    #[tokio::test]
    async fn a_loopback_broker_is_published_to_when_its_subnet_is_allowed_though_private_addresses_are_refused() {
        let server = LoopbackServer::mqtt_311(Publishes::Acknowledged).await;
        let endpoint = server.endpoint(MqttQoS::AtLeast);
        let config = MqttPoolConfig {
            addresses: AddressPolicy::new(PrivateAddresses::Refused, loopback_rule(), Vec::new()),
            ..MqttPoolConfig::default()
        };
        let handle = pool(config).transport_for(&endpoint);

        let request = notification(&endpoint, 64);
        let outcome = handle.deliver(&request).await.expect("an allowed broker is published to");

        assert!(matches!(outcome, DeliveryOutcome::Success { .. }), "{outcome:?}");
        pretty_assertions::assert_eq!(server.last_payload(), build_envelope(&request).expect("the envelope is written").len());
    }

    #[tokio::test]
    async fn a_loopback_broker_is_refused_when_its_subnet_is_denied_though_private_addresses_are_allowed() {
        let server = LoopbackServer::mqtt_311(Publishes::Acknowledged).await;
        let endpoint = server.endpoint(MqttQoS::AtLeast);
        let config = MqttPoolConfig {
            addresses: AddressPolicy::new(PrivateAddresses::Allowed, Vec::new(), loopback_rule()),
            ..MqttPoolConfig::default()
        };
        let handle = pool(config).transport_for(&endpoint);

        let refused = handle
            .deliver(&notification(&endpoint, 64))
            .await
            .map(drop)
            .expect_err("a denied broker is refused");

        assert!(matches!(refused, TransportError::PrivateIpBlocked { .. }), "{refused:?}");
        pretty_assertions::assert_eq!(server.publishes(), 0, "nothing was published to the denied broker");
    }

    /// The pool's acknowledgement window, which every attempt below runs
    /// under: no endpoint here names a `timeout`.
    const WINDOW: Duration = Duration::from_millis(300);

    /// How long an attempt may run before the test reads it as stuck: far
    /// past [`WINDOW`], short of forever.
    const STUCK_AFTER: Duration = Duration::from_secs(5);

    /// The `QoS` 1 or 2 deliveries sent at once to a server that acknowledges
    /// none: past the 100 publishes the 3.1.1 client keeps unacknowledged and
    /// the 64 its request queue holds, so the rest wait for room in that queue.
    const BURST: usize = 200;

    /// The characters of each notification in the stream to a server that
    /// stops reading, so the connection backs up after a few megabytes.
    const STREAMED_BYTES: usize = 256 * 1024;

    /// The most deliveries that stream sends before the client has filled the
    /// connection and its request queue, a margin over kernel buffers of tens
    /// of megabytes.
    const STREAM_CEILING: usize = 1_000;

    fn pool_with_window(window: Duration) -> Arc<MqttTransportPool> {
        pool(MqttPoolConfig {
            publish_ack_timeout: window,
            ..MqttPoolConfig::default()
        })
    }

    /// Deliver `request`, failing the test when the attempt has not ended
    /// after [`STUCK_AFTER`].
    async fn attempt(handle: &MqttTransportHandle, request: &DeliveryRequest) -> Result<DeliveryOutcome, TransportError> {
        timeout(STUCK_AFTER, handle.deliver(request)).await.expect("the attempt ends")
    }

    /// From the 165th delivery on, each waits for room in the client's
    /// request queue; the one waiting when its deadline passes abandons the
    /// connection, and every other ends at its own deadline or on the
    /// abandoned connection.
    #[tokio::test]
    async fn deliveries_beside_publishes_a_server_never_acknowledges_end_by_their_deadline_and_the_next_opens_a_new_connection() {
        for qos in [MqttQoS::AtLeast, MqttQoS::Exactly] {
            let server = LoopbackServer::mqtt_311(Publishes::Withheld).await;
            let endpoint = server.endpoint(qos);
            let pool = pool_with_window(WINDOW);
            let mut burst = JoinSet::new();
            for _ in 0..BURST {
                let handle = pool.transport_for(&endpoint);
                let request = notification(&endpoint, 64);
                burst.spawn(async move { attempt(&handle, &request).await });
            }

            for outcome in burst.join_all().await {
                let failure = outcome.map(drop).expect_err("no publish is acknowledged");
                assert!(
                    matches!(
                        failure,
                        TransportError::Timeout { duration: WINDOW, .. } | TransportError::ConnectionFailed { .. }
                    ),
                    "{qos:?}: {failure:?}"
                );
                pretty_assertions::assert_eq!(failure.class(), FailureClass::Unavailable, "{qos:?}: the delivery is retried");
            }
            pretty_assertions::assert_eq!(server.sessions(), 1, "{qos:?}");

            let next = attempt(&pool.transport_for(&endpoint), &notification(&endpoint, 64))
                .await
                .map(drop)
                .expect_err("the new connection's publish is not acknowledged either");
            assert!(matches!(next, TransportError::Timeout { duration: WINDOW, .. }), "{qos:?}: {next:?}");
            pretty_assertions::assert_eq!(server.sessions(), 2, "{qos:?}: the next delivery opened a new connection");
        }
    }

    /// The MQTT 5 client writes until the connection takes no more, then
    /// waits on that write for good while its request queue fills behind it.
    /// The window is short because each delivery queued behind the write runs
    /// it out.
    #[tokio::test]
    async fn every_qos_0_delivery_in_a_stream_to_a_server_that_stops_reading_ends_by_its_deadline_until_a_new_connection_opens() {
        let server = LoopbackServer::mqtt_5(MqttPacketLimit::DEFAULT.octets(), Publishes::Unread).await;
        let endpoint = server.endpoint(MqttQoS::AtMost);
        let handle = pool_with_window(Duration::from_millis(50)).transport_for(&endpoint);
        let request = notification(&endpoint, STREAMED_BYTES);

        let mut sent = 0;
        while server.sessions() < 2 {
            assert!(sent < STREAM_CEILING, "no new connection opened after {sent} deliveries");
            match attempt(&handle, &request).await {
                Ok(outcome) => assert!(matches!(outcome, DeliveryOutcome::Success { .. }), "{outcome:?}"),
                Err(failure) => pretty_assertions::assert_eq!(failure.class(), FailureClass::Unavailable, "{failure:?}"),
            }
            sent += 1;
        }
    }
}
