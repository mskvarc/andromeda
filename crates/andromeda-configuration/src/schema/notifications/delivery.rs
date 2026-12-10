//! The `[notifications.delivery]` tables: how notifications reach their
//! subscribers, the durable queue that carries them, and how long a finished
//! delivery is kept.

use crate::{
    address_rule::AddressRule,
    comma_list::array_or_comma_list,
    human_duration::HumanDuration,
    mqtt_packet_limit::MqttPacketLimit,
    notification_body_limit::NotificationBodyLimit,
    schema::{durable_queue::DurableQueue, private_addresses::PrivateAddresses},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{num::NonZeroU32, time::Duration};
use strum::{Display, EnumString};

/// The most notifications `notifications.delivery.max_concurrent` may keep in
/// flight at once.
pub const MAX_CONCURRENT_DELIVERIES_CEILING: u32 = 1_024;

/// The longest failure diagnostic `notifications.delivery.max_error_length`
/// may keep: the longest failure summary the store holds.
pub const MAX_ERROR_LENGTH_CEILING: u32 = 2_048;

/// The most attempts `notifications.delivery.max_attempts` may allow: the
/// largest count the store's signed 32-bit attempt counter holds.
pub const MAX_DELIVERY_ATTEMPTS_CEILING: u32 = 2_147_483_647;

/// The longest claim `notifications.delivery.queue.lease_timeout` may hold:
/// one day. The bound is policy, not a limit of the store: a longer lease
/// strands a crashed worker's deliveries for longer than any attempt can
/// justify.
pub const MAX_DELIVERY_LEASE: Duration = Duration::from_hours(24);

/// The longest wait `notifications.delivery.queue.max_retry_interval` may
/// grow a retry to: one day. The bound is policy, not a limit of the store,
/// which adds far longer steps to its clock. The longest step is also the
/// longest a held Subscription waits for its next probe, so a step past a day
/// only delays the notifications of an endpoint that has recovered.
pub const MAX_DELIVERY_RETRY_INTERVAL: Duration = Duration::from_hours(24);

/// How notifications are delivered to HTTP and MQTT subscribers.
///
/// Both deliver every notification; they differ only in durability.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Display, EnumString, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
#[schemars(
    description = "How notifications are delivered to HTTP and MQTT subscribers. Both modes deliver every notification; they differ only in durability."
)]
pub enum DeliveryMode {
    /// Subscriptions are evaluated and notifications delivered in-process,
    /// without persistence, retry, or dead-lettering. A crashed broker loses
    /// only the notifications still in flight. Deliveries a durable broker
    /// already queued in the tenant database are still drained, with their
    /// retry.
    #[default]
    #[schemars(
        description = "Subscriptions are evaluated and notifications sent from memory, without persistence, retry or dead-lettering; a crashed broker loses the notifications still in flight. Deliveries already queued in the tenant database are still drained, with their retries."
    )]
    Live,
    /// Every notification is recorded in the durable queue in the commit that
    /// raised it, and delivered with retry, leasing and dead-lettering.
    #[schemars(
        description = "Every notification is written to the durable queue in the transaction that raised it, and sent by a worker with retry, leasing and dead-lettering."
    )]
    Durable,
}

/// How long a finished delivery is kept.
#[derive(Deserialize, Serialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[schemars(deny_unknown_fields)]
#[schemars(description = "How long finished deliveries and their change events are kept in the tenant database.")]
pub struct DeliveryRetentionConfig {
    /// How long an acknowledged delivery is kept, in human-readable form
    /// (`"1day"`).
    #[schemars(description = "How long a delivered notification is kept.")]
    pub acknowledged_after: HumanDuration,
    /// How long a delivery that ran out of attempts is kept, in
    /// human-readable form (`"7days"`): longer than an acknowledged one, as
    /// evidence of a notification that never arrived.
    #[schemars(description = "How long a delivery that ran out of attempts is kept, as a record of a notification that never arrived.")]
    pub dead_letter_after: HumanDuration,
    /// How long an event no delivery refers to is kept, in human-readable
    /// form (`"1day"`).
    #[schemars(description = "How long a change event no delivery refers to any more is kept.")]
    pub orphan_event_after: HumanDuration,
    /// How often expired deliveries and events are removed, in human-readable
    /// form (`"5m"`). A pass runs only when the tenant may have written since
    /// the last one.
    #[schemars(description = "How often expired deliveries and events are removed. A pass runs only for a tenant that may have written since the last one.")]
    pub sweep_interval: HumanDuration,
}

impl Default for DeliveryRetentionConfig {
    fn default() -> DeliveryRetentionConfig {
        DeliveryRetentionConfig {
            acknowledged_after: HumanDuration::from_days(1),
            dead_letter_after: HumanDuration::from_days(7),
            orphan_event_after: HumanDuration::from_days(1),
            sweep_interval: HumanDuration::from_secs(300),
        }
    }
}

/// How notifications reach their subscribers.
///
/// `mode` decides only how a commit's notifications reach their subscribers.
/// The queue and its retention govern the delivery drain, which runs under
/// either mode: the queue lives in the tenant database, and a durable broker
/// sharing it, or this broker before it was switched to live delivery, may
/// have queued deliveries that are still due. `request_timeout` bounds every
/// outbound notification, queued or live.
#[derive(Clone, Deserialize, Serialize, JsonSchema, Debug, PartialEq, Eq)]
#[schemars(deny_unknown_fields)]
#[schemars(
    description = "How notifications reach their subscribers. The queue and its retention govern the delivery drain, which runs under either mode: a tenant database can still hold deliveries queued by a durable broker, or by this one before it was switched to live delivery."
)]
pub struct DeliveryConfig {
    /// Whether notifications are delivered `live` (in-process) or `durable`
    /// (queued).
    #[schemars(description = "Whether notifications are sent from memory (`\"live\"`) or through a queue in the tenant database (`\"durable\"`).")]
    pub mode: DeliveryMode,
    /// How long an outbound notification may take before it is abandoned, in
    /// human-readable form (`"10s"`). A subscription's own Table 5.2.15-1
    /// `timeout` may only shorten it.
    #[schemars(
        description = "The longest an outgoing notification may take before it is abandoned, live or queued. A subscription's own `timeout` can shorten it but not lengthen it."
    )]
    pub request_timeout: HumanDuration,
    /// The most queued notifications sent at once. A delivery pass keeps this
    /// many in flight for as long as the queue holds due deliveries, claiming
    /// one each time an attempt is acknowledged. Once one Subscription holds
    /// half of them, a freed slot goes to the Subscription with the fewest in
    /// flight that has a delivery due, and while another Subscription is
    /// active the crowding one gets no more than half.
    #[schemars(
        description = "The most notifications one tenant sends at once, shared by all its Subscriptions. A delivery pass keeps this many in flight while the queue holds due deliveries. Once one Subscription holds half the slots, a freed slot goes to the due Subscription with the fewest in flight, and while another Subscription is active, with a notification in flight or one answered within `notifications.delivery.request_timeout`, the one holding half gets no more. A slow endpoint therefore leaves the others at least half the slots, and a failing one holds a single slot for its retry. A Subscription active on its own uses every slot."
    )]
    pub max_concurrent: NonZeroU32,
    /// The most characters of a failure diagnostic kept when a failed attempt
    /// is recorded; at most the longest failure summary the store keeps.
    #[schemars(
        description = "The most characters of a failure diagnostic kept with a failed delivery attempt. It may be raised to the longest failure summary the store keeps."
    )]
    pub max_error_length: NonZeroU32,
    /// Whether an HTTP endpoint or an MQTT broker resolving into private or
    /// reserved address space is `allowed` or `refused`. Checked against the
    /// address actually resolved.
    #[schemars(
        description = "Whether a notification endpoint (an HTTP URL or an MQTT server) resolving into private or reserved address space is notified. Checked against the address actually resolved, not the host name. `notifications.delivery.allowed_addresses` exempts addresses from `\"refused\"`, and `notifications.delivery.denied_addresses` refuses addresses whatever this is set to. While this is `\"refused\"` or `notifications.delivery.denied_addresses` lists an address, an HTTP notification connects to the address the broker resolved and goes through no outbound proxy, the one `HTTP_PROXY`, `HTTPS_PROXY` or `ALL_PROXY` names included, since a proxy resolves the host itself where the check cannot judge the address. Allowed by default because subscribers and MQTT servers commonly run on the broker's own private network; set `\"refused\"` when clients you do not trust create subscriptions."
    )]
    pub private_addresses: PrivateAddresses,
    /// Addresses and subnets a notification endpoint may resolve into even
    /// when `private_addresses` is `refused`.
    #[serde(deserialize_with = "array_or_comma_list")]
    #[schemars(
        description = "IP addresses and subnets (`\"10.2.0.0/24\"`, `\"10.3.0.17\"`, `\"fd00:1234::/48\"`) that a notification endpoint (an HTTP URL or an MQTT server) may resolve into even though `notifications.delivery.private_addresses` is `\"refused\"`. Empty by default. An entry in `notifications.delivery.denied_addresses` takes precedence."
    )]
    pub allowed_addresses: Vec<AddressRule>,
    /// Addresses and subnets a notification endpoint is never notified at.
    #[serde(deserialize_with = "array_or_comma_list")]
    #[schemars(
        description = "IP addresses and subnets (`\"203.0.113.0/24\"`, `\"198.51.100.9\"`) that a notification endpoint (an HTTP URL or an MQTT server) must not resolve into, public ones included and whatever `notifications.delivery.private_addresses` is set to. Empty by default. Takes precedence over `notifications.delivery.allowed_addresses`."
    )]
    pub denied_addresses: Vec<AddressRule>,
    /// The largest notification body an HTTP delivery sends, in human-readable
    /// form (`"128 MiB"`). A larger notification fails without a retry.
    #[schemars(
        description = "The largest notification body sent over HTTP. A larger notification is not sent, and its delivery fails without a retry, since every attempt would send the same body. A notification carries the entities of a change in full, so a limit at `request_limits.max_body` or below could refuse to notify an entity one request wrote."
    )]
    pub max_http_body: NotificationBodyLimit,
    /// The largest MQTT packet a notification is published in, from one byte
    /// to 256 MiB, in human-readable form (`"128 MiB"`). It is also the largest
    /// packet the broker reads. An MQTT 5 server that announces a smaller
    /// maximum lowers it for that connection. A larger notification fails
    /// without a retry.
    #[schemars(
        description = "The largest MQTT packet a notification is published in, envelope and topic included. It is also the largest packet the broker accepts from an MQTT server. When an MQTT 5 server announces a smaller maximum, that maximum applies on its connection. A larger notification is not published, and its delivery fails without a retry. A notification carries the entities of a change in full, so a limit at `request_limits.max_body` or below could refuse to notify an entity one request wrote. No packet is longer than 256 MiB, so `request_limits.max_body` stays below that."
    )]
    pub max_mqtt_packet: MqttPacketLimit,
    /// The attempts a queued delivery gets before it is dead-lettered.
    ///
    /// While an endpoint fails, only the probe of its held Subscription spends
    /// attempts, so the ceiling is how long the oldest notification survives
    /// an outage. At the default retry delays (5 s doubling to 5 min), 18
    /// attempts span 3615 s.
    #[schemars(
        description = "The attempts a queued notification gets. A delivery that has failed this many times is dead-lettered and kept for `notifications.delivery.retention.dead_letter_after`, as a record of a notification that never arrived. While an endpoint keeps failing, the other notifications of its Subscription wait behind the one being retried and spend no attempts. This therefore sets how long an outage the oldest notification survives: an endpoint that cannot be reached, or answers 429, 502, 503 or 504. At the default retry delays, 18 attempts span about an hour."
    )]
    pub max_attempts: NonZeroU32,
    /// The attempts a queued delivery gets while its endpoint answers it with
    /// a server error other than 502, 503 or 504; never more than
    /// `max_attempts`, which applies when it is the lower of the two.
    ///
    /// Such an endpoint was reached and failed on this notification, and the
    /// notifications queued after it wait while it is retried, so it gets
    /// fewer attempts than an outage does. At the default retry delays, 5
    /// attempts span 75 s.
    #[schemars(
        description = "The attempts a queued notification gets while its endpoint answers it with a server error other than 502, 503 or 504. Such an endpoint was reached and failed on this notification, and the other notifications of its Subscription wait while it is retried, so this sets how long one notification the endpoint keeps failing on holds them up before it is dead-lettered. A delivery never gets more than `notifications.delivery.max_attempts`, which applies when it is the lower of the two. At the default retry delays, 5 attempts span 75 seconds."
    )]
    pub max_server_error_attempts: NonZeroU32,
    /// How the queue is polled, claimed and retried. A delivery is retried on
    /// a delay that doubles from `retry_interval` up to `max_retry_interval`,
    /// or after the longer wait an HTTP endpoint asks for with `Retry-After`,
    /// never past `max_retry_interval`.
    #[schemars(
        description = "How the delivery queue is polled, claimed and retried. A failed delivery is retried on a delay that doubles from `notifications.delivery.queue.retry_interval` up to `notifications.delivery.queue.max_retry_interval`. When an HTTP endpoint answers with `Retry-After` and asks for a longer wait, the retry waits that long instead, never longer than `notifications.delivery.queue.max_retry_interval`."
    )]
    pub queue: DurableQueue,
    /// How long a finished delivery is kept.
    #[schemars(description = "How long finished deliveries and their change events are kept.")]
    pub retention: DeliveryRetentionConfig,
}

impl Default for DeliveryConfig {
    fn default() -> DeliveryConfig {
        DeliveryConfig {
            mode: DeliveryMode::Live,
            request_timeout: HumanDuration::from_secs(10),
            max_concurrent: NonZeroU32::MIN.saturating_add(19),
            max_error_length: NonZeroU32::MIN.saturating_add(1023),
            private_addresses: PrivateAddresses::Allowed,
            allowed_addresses: Vec::new(),
            denied_addresses: Vec::new(),
            max_http_body: NotificationBodyLimit::DEFAULT,
            max_mqtt_packet: MqttPacketLimit::DEFAULT,
            max_attempts: NonZeroU32::MIN.saturating_add(17),
            max_server_error_attempts: NonZeroU32::MIN.saturating_add(4),
            queue: DurableQueue {
                retry_interval: HumanDuration::from_secs(5),
                ..DurableQueue::default()
            },
            retention: DeliveryRetentionConfig::default(),
        }
    }
}

impl DeliveryConfig {
    /// Whether notifications are recorded and delivered through the durable queue.
    #[must_use]
    pub const fn is_durable(&self) -> bool {
        matches!(self.mode, DeliveryMode::Durable)
    }

    /// The outbound notification request timeout.
    #[must_use]
    pub const fn request_timeout(&self) -> Duration {
        self.request_timeout.duration()
    }
}

#[cfg(test)]
mod tests {
    use crate::schema::{
        notifications::delivery::{DeliveryConfig, DeliveryMode},
        private_addresses::PrivateAddresses,
    };
    use pretty_assertions::assert_eq;

    #[test]
    fn the_defaults_deliver_live_to_any_address() {
        let config = DeliveryConfig::default();
        assert_eq!(config.mode, DeliveryMode::Live);
        assert_eq!(config.private_addresses, PrivateAddresses::Allowed);
    }

    #[test]
    fn a_delivery_answered_with_a_server_error_gets_fewer_attempts_by_default_than_an_outage() {
        let config = DeliveryConfig::default();
        assert_eq!((config.max_server_error_attempts.get(), config.max_attempts.get()), (5, 18));
    }

    #[test]
    fn the_default_notification_limits_admit_a_body_twice_the_default_request_body() {
        let config = DeliveryConfig::default();
        assert_eq!(config.max_http_body.octets(), 134_217_728);
        assert_eq!(config.max_mqtt_packet.octets(), 134_217_728);
    }
}
