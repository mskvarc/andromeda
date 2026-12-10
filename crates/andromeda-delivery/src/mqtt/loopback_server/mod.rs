//! An MQTT server on loopback for unit tests, and what a test delivers to it
//! with: an endpoint at it, a pool that dials it, and a notification.
//!
//! The server speaks just enough MQTT 3.1.1 or 5 to hold a session: it accepts
//! the connect and every subscription, answers every ping, and treats each
//! publish as the test chose. It counts what it reads across every session it
//! accepts. A server that never completes the connect handshake says nothing
//! at all.

mod session_v311;
mod session_v5;

use crate::{
    endpoint::{
        mqtt::{MqttEndpointConfig, MqttQoS, MqttVersion},
        topic::MqttTopic,
    },
    host_port::HostPort,
    mqtt::{client_tls::mqtt_client_tls, config::MqttPoolConfig, dial::RumqttcDialer, pool::MqttTransportPool},
    notification_body::NotificationBody,
    notification_context::NotificationContext,
    request::{DeliveryRequest, NotificationDelivery},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use sonic_rs::json;
use std::{
    future::{Future, pending},
    net::SocketAddr,
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

/// What a server does with the publishes it reads.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Publishes {
    /// Each `QoS` 1 publish is acknowledged.
    Acknowledged,
    /// No publish is acknowledged, while the session, its subscriptions and
    /// its pings still are.
    Withheld,
    /// Nothing more is read once the first publish arrives, and the connection
    /// is held open, so the client's writes back up.
    Unread,
}

/// What a session does after reading one packet.
enum Turn<P> {
    /// Write back the reply, if any, and read on.
    Answer(Option<P>),
    /// Read nothing more and hold the connection open.
    StopReading,
}

impl Publishes {
    /// The turn a session takes on reading a publish that `acknowledgement`
    /// would acknowledge.
    fn on_publish<P>(self, acknowledgement: Option<P>) -> Turn<P> {
        match self {
            Publishes::Acknowledged => Turn::Answer(acknowledgement),
            Publishes::Withheld => Turn::Answer(None),
            Publishes::Unread => Turn::StopReading,
        }
    }
}

/// What a server has read, across every session it accepted.
#[derive(Debug, Default)]
struct Seen {
    /// Sessions accepted.
    sessions: AtomicUsize,
    /// Publishes read.
    publishes: AtomicUsize,
    /// The payload length of the last publish read.
    last_payload: AtomicUsize,
    /// DISCONNECT packets read.
    disconnects: AtomicUsize,
}

impl Seen {
    /// Count a publish whose payload is `length` octets long.
    fn publish(&self, length: usize) {
        self.publishes.fetch_add(1, Ordering::SeqCst);
        self.last_payload.store(length, Ordering::SeqCst);
    }

    /// Count a DISCONNECT.
    fn disconnect(&self) {
        self.disconnects.fetch_add(1, Ordering::SeqCst);
    }
}

/// An MQTT server listening on loopback.
pub(crate) struct LoopbackServer {
    /// Where it listens.
    address: SocketAddr,
    /// The protocol version it speaks.
    version: MqttVersion,
    /// What it has read.
    seen: Arc<Seen>,
}

impl LoopbackServer {
    /// An MQTT 3.1.1 server treating publishes as `publishes` says.
    pub(crate) async fn mqtt_311(publishes: Publishes) -> LoopbackServer {
        LoopbackServer::listen(MqttVersion::V311, move |stream, seen| session_v311::serve(stream, seen, publishes)).await
    }

    /// An MQTT 5 server announcing `announced` as the largest packet it
    /// accepts and treating publishes as `publishes` says.
    pub(crate) async fn mqtt_5(announced: u32, publishes: Publishes) -> LoopbackServer {
        LoopbackServer::listen(MqttVersion::V5, move |stream, seen| session_v5::serve(stream, seen, announced, publishes)).await
    }

    /// A server for clients of `version` that accepts each connection and
    /// holds it open without reading or writing a byte, so no connect
    /// handshake completes.
    pub(crate) async fn unanswering(version: MqttVersion) -> LoopbackServer {
        LoopbackServer::listen(version, |stream, _seen| async move {
            let _held = stream;
            pending::<()>().await;
        })
        .await
    }

    /// A server speaking `version` that serves each session it accepts with
    /// `session`.
    async fn listen<S, F>(version: MqttVersion, session: S) -> LoopbackServer
    where
        S: Fn(TcpStream, Arc<Seen>) -> F + Send + 'static,
        F: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a loopback listener binds");
        let address = listener.local_addr().expect("the listener has an address");
        let seen = Arc::new(Seen::default());
        let recorder = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                recorder.sessions.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(session(stream, Arc::clone(&recorder)));
            }
        });
        LoopbackServer { address, version, seen }
    }

    /// An endpoint at this server, publishing at `qos` in the protocol version
    /// the server speaks.
    pub(crate) fn endpoint(&self, qos: MqttQoS) -> MqttEndpointConfig {
        MqttEndpointConfig {
            authority: HostPort::from_str(&self.address.to_string()).expect("a valid authority"),
            topic: MqttTopic::from_str("notifications").expect("a valid topic"),
            endpoint_uri: Url::parse(&format!("mqtt://{}/notifications", self.address)).expect("a valid endpoint URI"),
            use_tls: false,
            version: self.version,
            qos,
            username: None,
            password: None,
        }
    }

    /// The sessions it has accepted.
    pub(crate) fn sessions(&self) -> usize {
        self.seen.sessions.load(Ordering::SeqCst)
    }

    /// The publishes it has read.
    pub(crate) fn publishes(&self) -> usize {
        self.seen.publishes.load(Ordering::SeqCst)
    }

    /// The payload length of the last publish it read, 0 before the first.
    pub(crate) fn last_payload(&self) -> usize {
        self.seen.last_payload.load(Ordering::SeqCst)
    }

    /// The DISCONNECT packets it has read.
    pub(crate) fn disconnects(&self) -> usize {
        self.seen.disconnects.load(Ordering::SeqCst)
    }
}

/// A pool dialling with the production dialer under `config`.
pub(crate) fn pool(config: MqttPoolConfig) -> Arc<MqttTransportPool> {
    Arc::new(MqttTransportPool::new(
        config,
        Arc::new(RumqttcDialer::new(
            mqtt_client_tls().expect("the system trust store yields a TLS client configuration"),
        )),
    ))
}

/// A notification to `endpoint` whose `data` text holds `bytes` characters.
pub(crate) fn notification(endpoint: &MqttEndpointConfig, bytes: usize) -> DeliveryRequest {
    let subscription = Identifier::from_str("urn:ngsi-ld:Subscription:1").expect("a well-formed subscription id");
    let context = NotificationContext::core();
    let payload = json!({"id": "urn:ngsi-ld:Notification:1", "type": "Notification", "data": "x".repeat(bytes)});
    NotificationDelivery::builder()
        .endpoint_uri(&endpoint.endpoint_uri)
        .context(&context)
        .subscription_id(&subscription)
        .build()
        .assemble(NotificationBody::written(&payload).expect("a written notification"))
}
