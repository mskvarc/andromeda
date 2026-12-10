//! One live broker connection and the state its event loop shares.

use crate::mqtt::{
    ack::AckTracker,
    connection_key::MqttConnectionKey,
    event_loop_task::EventLoopTask,
    health::{ConnectionHealth, HealthCell},
    packet_ceiling::MqttPacketCeiling,
    sys_topics::SysTopicData,
};
use andromeda_retry::cursor::BackoffCursor;
use rumqttc::v5::AsyncClient;
use std::{
    sync::{Arc, Mutex as StdMutex, MutexGuard as StdMutexGuard, PoisonError as StdPoisonError},
    time::Duration,
};
use tokio::{
    sync::{Mutex, RwLock},
    time::{Instant, timeout_at},
};

/// The longest closing a connection waits for its event loop to write a
/// queued DISCONNECT. An event loop with every unacknowledged publish it may
/// keep already out takes no request at all, so this, not the broker, bounds a
/// close.
pub const DISCONNECT_GRACE: Duration = Duration::from_secs(1);

/// The two client types `rumqttc` exposes, chosen by protocol version.
///
/// Enum-dispatched rather than boxed: there are exactly two and both are
/// known at connect time.
pub enum MqttClientVariant {
    /// An MQTT 5 client.
    V5 {
        /// The client publishes go out on.
        client: AsyncClient,
        /// The largest packet the client writes: the configured limit, or the
        /// server's announced maximum when that is smaller.
        packet_ceiling: MqttPacketCeiling,
    },
    /// An MQTT 3.1.1 client.
    V311 {
        /// The client publishes go out on.
        client: rumqttc::AsyncClient,
        /// The largest packet the client writes, the configured limit.
        packet_ceiling: MqttPacketCeiling,
    },
}

/// What became of a DISCONNECT handed to the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisconnectRequest {
    /// It waits in the client's request queue, behind every request before it,
    /// for the event loop to write it.
    Queued,
    /// The queue had no room for it, or its event loop has stopped, and it
    /// was dropped.
    Dropped,
}

impl MqttClientVariant {
    /// Ask the broker to close the session, without waiting for room in the
    /// client's request queue: a full queue drops the DISCONNECT, since on a
    /// session that takes no requests that room never comes.
    pub fn request_disconnect(&self) -> DisconnectRequest {
        let queued = match self {
            MqttClientVariant::V5 { client, .. } => client.try_disconnect().is_ok(),
            MqttClientVariant::V311 { client, .. } => client.try_disconnect().is_ok(),
        };
        if queued {
            DisconnectRequest::Queued
        } else {
            tracing::debug!("MQTT disconnect dropped; the request queue is full or the connection is already gone");
            DisconnectRequest::Dropped
        }
    }
}

/// When the next reconnection attempt to a failed broker is allowed.
pub struct ReconnectState {
    /// The failure streak's position in the reconnect schedule, advanced once
    /// per failed attempt.
    pub backoff: BackoffCursor,
    /// The earliest instant another attempt may be made.
    pub next_attempt_at: Instant,
}

/// State the event loop writes and the delivery and health paths read.
///
/// One `Arc` rather than three: the event loop needs all of it on every
/// packet, so separate handles would cost three refcount bumps per connection
/// and buy no isolation.
#[derive(Debug)]
pub struct ConnectionState {
    /// Current health, written by the event loop on every packet.
    pub health: HealthCell,
    /// When the connection was last known healthy.
    pub last_healthy: RwLock<Instant>,
    /// Broker metadata collected from `$SYS`.
    pub sys_data: RwLock<SysTopicData>,
    /// Correlates each outgoing publish with what completes it: being written
    /// for `QoS` 0, the broker acknowledgement for `QoS` 1 and 2.
    ///
    /// Written by the delivery path (register) and the event loop (assign,
    /// resolve, fail). A synchronous lock because every critical section is a
    /// few map operations with no `await` inside.
    pub ack_tracker: StdMutex<AckTracker>,
    /// Serialises the register-then-publish pair so a publish's registration
    /// order matches the order the event loop puts packets on the wire, which
    /// is what lets [`AckTracker`] assign packet ids to the right waiter.
    pub publish_lock: Mutex<()>,
}

impl ConnectionState {
    /// A state for a connection that has just come up.
    #[must_use]
    pub fn connected() -> ConnectionState {
        ConnectionState {
            health: HealthCell::new(ConnectionHealth::Healthy),
            last_healthy: RwLock::new(Instant::now()),
            sys_data: RwLock::new(SysTopicData::default()),
            ack_tracker: StdMutex::new(AckTracker::open()),
            publish_lock: Mutex::new(()),
        }
    }

    /// The acknowledgement tracker, recovering a poisoned lock rather than
    /// propagating a panic that the tracker's brief map operations cannot cause.
    pub fn acks(&self) -> StdMutexGuard<'_, AckTracker> {
        self.ack_tracker.lock().unwrap_or_else(StdPoisonError::into_inner)
    }

    /// Record that the broker is answering.
    ///
    /// The timestamp is written only if the lock is free: this runs on every
    /// inbound packet, and a health sweep holding the read lock is not a
    /// reason to stall the event loop. A missed write costs at most one probe
    /// interval of accuracy.
    pub fn mark_healthy(&self) {
        self.health.store(ConnectionHealth::Healthy);
        if let Ok(mut last) = self.last_healthy.try_write() {
            *last = Instant::now();
        }
    }

    /// Record that nothing has been heard for longer than expected.
    pub fn mark_degraded(&self) {
        self.health.store(ConnectionHealth::Degraded);
    }

    /// Record that the connection has failed.
    pub fn mark_unhealthy(&self) {
        self.health.store(ConnectionHealth::Unhealthy);
    }

    /// Record that the connection carries nothing more: it is unhealthy, so the
    /// pool replaces it, and every publish on it fails, those registered later
    /// included.
    pub fn mark_down(&self) {
        self.mark_unhealthy();
        self.acks().close();
    }

    /// Whether the connection is answering.
    pub fn is_healthy(&self) -> bool {
        self.health.load() == ConnectionHealth::Healthy
    }
}

/// A pooled connection to one broker.
///
/// [`close`](MqttConnection::close) performs the graceful teardown (a broker
/// DISCONNECT, then [`abandon`](MqttConnection::abandon)) and the pool calls it
/// wherever a connection is removed or replaced. A delivery that finds the
/// connection's request queue full past its deadline abandons it without the
/// DISCONNECT, which that queue has no room for, and the pool replaces it on
/// the next delivery. Dropping the connection aborts the event loop as a
/// backstop, so a connection dropped without either still cannot leave its
/// spawned task polling an orphaned session.
pub struct MqttConnection {
    /// The client publishes go out on.
    pub client: MqttClientVariant,
    /// State shared with the event loop.
    pub state: Arc<ConnectionState>,
    /// The identity this connection is pooled under.
    pub key: MqttConnectionKey,
    /// The event loop driving the client, aborted by
    /// [`abandon`](MqttConnection::abandon) and when dropped, so it never
    /// outlives the connection.
    pub event_loop: EventLoopTask,
}

impl MqttConnection {
    /// Tear the connection down by `by` at the latest: ask the broker to end
    /// the session, stop the event loop, and fail every publish still awaiting
    /// acknowledgement.
    ///
    /// The disconnect is best-effort. It is dropped when the client's request
    /// queue is full, and the event loop, which ends once it has written it,
    /// has until `by` or for [`DISCONNECT_GRACE`], whichever ends first, to do
    /// so, so a close returns by then whatever the broker does. A delivery that
    /// replaces or evicts a connection passes its own deadline as `by`. The
    /// abort is what guarantees the spawned event loop does not outlive the
    /// connection. Failing the pending acknowledgements resolves their waiters
    /// to a retryable outcome so the delivery queue retransmits.
    pub async fn close(&self, by: Instant) {
        match self.client.request_disconnect() {
            DisconnectRequest::Queued => {
                if timeout_at(by.min(Instant::now() + DISCONNECT_GRACE), self.event_loop.ended()).await.is_err() {
                    tracing::debug!(
                        host = %self.key.authority.host(),
                        port = self.key.authority.port(),
                        "MQTT event loop wrote no DISCONNECT in the time the close had; abandoning the connection"
                    );
                }
            }
            DisconnectRequest::Dropped => {}
        }
        self.abandon();
    }

    /// End the connection at once: mark it unhealthy so the pool replaces it,
    /// stop the event loop, and fail every publish on it, those still to be
    /// registered included.
    ///
    /// Stopping the event loop drops its end of the client's request queue, so
    /// a publish still waiting for room in that queue is refused instead of
    /// waiting on a session that takes nothing.
    pub fn abandon(&self) {
        self.event_loop.abort();
        self.state.mark_down();
    }
}
