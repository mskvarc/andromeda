//! The value a rule reads from a configuration under a key.

use crate::{
    broker_config::BrokerConfig,
    human_byte_size::HumanByteSize,
    human_duration::HumanDuration,
    schema::{
        durable_queue::DurableQueue,
        extensions::ExtensionsConfig,
        management::{ManagementConfig, ManagementMode},
        snapshot::SnapshotConfig,
        temporal::storage::DEFAULT_CHUNK_INTERVAL,
    },
    validate::{
        bound::Quantity,
        config_key::{ConfigKey, ExtensionKey, QueueKey, QueueName, SnapshotKey},
    },
};

impl ConfigKey {
    /// The value the key holds in `config` as a rule compares it.
    ///
    /// `None` when the key holds no quantity, when it is not set, or when the
    /// configuration does not read it, such as `management.port` while the
    /// management plane shares the API port. A rule over a key without a
    /// value passes. `temporal.storage.chunk_interval` reads as the interval
    /// in effect, its default when it is not set.
    pub(crate) fn reading(self, config: &BrokerConfig) -> Option<Quantity> {
        match self {
            ConfigKey::ServerPort => Some(count(config.server.port)),
            ConfigKey::ServerGracefulDrainTimeout => Some(span(config.server.graceful_drain_timeout)),
            ConfigKey::ServerAnnouncedCloseTimeout => Some(span(config.server.announced_close_timeout)),
            ConfigKey::ServerRequestHeadTimeout => Some(span(config.server.request_head_timeout)),
            ConfigKey::ServerIdleTimeout => Some(span(config.server.idle_timeout)),
            ConfigKey::TlsHandshakeTimeout => Some(span(config.tls.handshake_timeout)),
            ConfigKey::ManagementPort => management_port(&config.management),
            ConfigKey::ServerTransport
            | ConfigKey::ServerHttp3Mode
            | ConfigKey::ManagementMode
            | ConfigKey::ManagementTransport
            | ConfigKey::TlsCertificate
            | ConfigKey::TlsPrivateKey
            | ConfigKey::TlsClientAuthenticationCa
            | ConfigKey::TlsClientAuthenticationMode
            | ConfigKey::HttpCorsMode
            | ConfigKey::HttpCorsAllowOrigins
            | ConfigKey::HttpCorsAllowMethods
            | ConfigKey::HttpCorsAllowHeaders
            | ConfigKey::HttpCorsExposeHeaders
            | ConfigKey::HttpCorsCredentials
            | ConfigKey::HttpForwardedTrust
            | ConfigKey::HttpForwardedProxies
            | ConfigKey::HttpCompressionMode
            | ConfigKey::HttpCompressionAlgorithms
            | ConfigKey::HttpDecompressionMode
            | ConfigKey::HttpDecompressionAlgorithms
            | ConfigKey::JsonLdPreloadedContextUrl
            | ConfigKey::TemporalStorageRetentionMode
            | ConfigKey::FederationCooldownMode
            | ConfigKey::ObservabilityMetricsPrometheusMode => None,
            ConfigKey::RequestLimitsTimeout => Some(span(config.request_limits.timeout)),
            ConfigKey::RequestLimitsMaxBody => Some(size(config.request_limits.max_body)),
            ConfigKey::RequestLimitsMaxPageBody => Some(size(config.request_limits.max_page_body)),
            ConfigKey::RequestLimitsMaxHeaderSection => Some(Quantity::Bytes(u64::from(config.request_limits.max_header_section.octets()))),
            ConfigKey::RequestLimitsMaxAttributeNesting => Some(width(config.request_limits.max_attribute_nesting.get())),
            ConfigKey::RequestLimitsMaxQNesting => Some(width(config.request_limits.max_q_nesting.get())),
            ConfigKey::HttpBodyDecodingBlockingThreshold => Some(size(config.http.body_decoding.blocking_threshold)),
            ConfigKey::DatabasePoolerMaxConnectionsPerTenant => config.database.pooler.as_ref().map(|pooler| count(pooler.max_connections_per_tenant.get())),
            ConfigKey::DatabaseWriteReservePercent => Some(count(u8::from(config.database.write_reserve_percent))),
            ConfigKey::DatabasePlannedSessionsPercent => Some(count(u8::from(config.database.planned_sessions_percent))),
            ConfigKey::DatabaseAcquireTimeout => Some(span(config.database.acquire_timeout)),
            ConfigKey::DatabaseNameCacheMaxSizePerDictionary => Some(size(config.database.name_cache.max_size_per_dictionary)),
            ConfigKey::DatabaseNameCacheIdleEvictionAfter => config.database.name_cache.idle_eviction_after.limit().map(span),
            ConfigKey::DatabaseMaintenanceMaxRepackSize => config.database.maintenance.max_repack_size.limit().map(size),
            ConfigKey::TenancyProvisionalTenantLifetime => Some(span(config.tenancy.provisional_tenant_lifetime)),
            ConfigKey::TenancyDatabasesMaxConnections => Some(count(config.tenancy.databases.max_connections.get())),
            ConfigKey::TenancyResidencyIdleEvictionAfter => Some(span(config.tenancy.residency.idle_eviction_after)),
            ConfigKey::TenancyResidencySweepInterval => Some(span(config.tenancy.residency.sweep_interval)),
            ConfigKey::TenancyResidencyMinWakeInterval => Some(span(config.tenancy.residency.min_wake_interval)),
            ConfigKey::TenancyResidencyWokenLifetime => Some(span(config.tenancy.residency.woken_lifetime)),
            ConfigKey::TenancyBuildAdmissionTimeout => Some(span(config.tenancy.build.admission_timeout)),
            ConfigKey::ExpirySweepInterval => Some(span(config.expiry.sweep_interval)),
            ConfigKey::JsonLdFetchTimeout => Some(span(config.jsonld.fetch.timeout)),
            ConfigKey::JsonLdFetchMaxSize => Some(size(config.jsonld.fetch.max_size)),
            ConfigKey::JsonLdCacheHitFlushInterval => Some(span(config.jsonld.cache.hit_flush_interval)),
            ConfigKey::JsonLdCacheDefaultLifetime => Some(Quantity::Duration(config.jsonld.cache.default_lifetime.as_duration())),
            ConfigKey::JsonLdCacheHostedRevalidationInterval => Some(Quantity::Duration(config.jsonld.cache.hosted_revalidation_interval.as_duration())),
            ConfigKey::EntitySpatialIndexRebuildInterval => Some(span(config.entity.spatial_index.rebuild_interval)),
            ConfigKey::EntitySideEffectsDeadLetterAfter => Some(span(config.entity.side_effects.retention.dead_letter_after)),
            ConfigKey::EntitySideEffectsRetentionSweepInterval => Some(span(config.entity.side_effects.retention.sweep_interval)),
            ConfigKey::Queue(name, key) => Some(queue_reading(queue(config, name), key)),
            ConfigKey::TemporalQueryDefaultLastN => Some(count(config.temporal.query.default_last_n)),
            ConfigKey::TemporalQueryMaxLastN => Some(count(config.temporal.query.max_last_n)),
            ConfigKey::TemporalQueryMaxEdgeGroup => Some(count(config.temporal.query.max_edge_group)),
            ConfigKey::TemporalQueryMaxAggregationInstances => Some(count(config.temporal.query.max_aggregation_instances.get())),
            ConfigKey::TemporalStorageChunkInterval => Some(span(config.temporal.storage.chunk_interval.unwrap_or(DEFAULT_CHUNK_INTERVAL))),
            ConfigKey::TemporalStorageConvertAfter => Some(span(config.temporal.storage.columnstore.convert_after)),
            ConfigKey::TemporalStorageColumnstoreSweepInterval => Some(span(config.temporal.storage.columnstore.sweep_interval)),
            ConfigKey::TemporalStorageDeleteAfter => config.temporal.storage.retention.delete_after.map(span),
            ConfigKey::TemporalStorageRetentionSweepInterval => Some(span(config.temporal.storage.retention.sweep_interval)),
            ConfigKey::NotificationsDeliveryRequestTimeout => Some(span(config.notifications.delivery.request_timeout)),
            ConfigKey::NotificationsEvaluationDrainTimeout => Some(span(config.notifications.evaluation.drain_timeout)),
            ConfigKey::NotificationsDeliveryMaxHttpBody => Some(size(config.notifications.delivery.max_http_body.byte_size())),
            ConfigKey::NotificationsDeliveryMaxAttempts => Some(count(config.notifications.delivery.max_attempts.get())),
            ConfigKey::NotificationsDeliveryMaxServerErrorAttempts => Some(count(config.notifications.delivery.max_server_error_attempts.get())),
            ConfigKey::NotificationsDeliveryMaxMqttPacket => Some(Quantity::Bytes(u64::from(config.notifications.delivery.max_mqtt_packet.octets()))),
            ConfigKey::NotificationsDeliveryMaxConcurrent => Some(count(config.notifications.delivery.max_concurrent.get())),
            ConfigKey::NotificationsDeliveryMaxErrorLength => Some(count(config.notifications.delivery.max_error_length.get())),
            ConfigKey::NotificationsDeliveryAcknowledgedAfter => Some(span(config.notifications.delivery.retention.acknowledged_after)),
            ConfigKey::NotificationsDeliveryDeadLetterAfter => Some(span(config.notifications.delivery.retention.dead_letter_after)),
            ConfigKey::NotificationsDeliveryOrphanEventAfter => Some(span(config.notifications.delivery.retention.orphan_event_after)),
            ConfigKey::NotificationsDeliveryRetentionSweepInterval => Some(span(config.notifications.delivery.retention.sweep_interval)),
            ConfigKey::NotificationsPeriodicMaxPollInterval => Some(span(config.notifications.periodic.max_poll_interval)),
            ConfigKey::FederationForwardingConnectTimeout => Some(span(config.federation.forwarding.connect_timeout)),
            ConfigKey::FederationForwardingRequestTimeout => Some(span(config.federation.forwarding.request_timeout)),
            ConfigKey::FederationForwardingMaxAnswerBody => Some(size(config.federation.forwarding.max_answer_body)),
            ConfigKey::FederationForwardingMaxAnswersInFlight => Some(size(config.federation.forwarding.max_answers_in_flight)),
            ConfigKey::FederationQueryMaxEntities => Some(count(config.federation.query.max_entities.get())),
            ConfigKey::FederationQueryMaxSourceRows => Some(count(config.federation.query.max_source_rows.get())),
            ConfigKey::FederationResponseCacheMaxSize => Some(size(config.federation.response_cache.max_size)),
            ConfigKey::FederationCooldownRetryInterval => Some(span(config.federation.cooldown.retry_interval)),
            ConfigKey::FederationCooldownMaxRetryInterval => Some(span(config.federation.cooldown.max_retry_interval)),
            ConfigKey::Snapshot(key) => snapshot_reading(&config.snapshot, key),
            ConfigKey::PostedQueryLifetime => Some(span(config.posted_query.lifetime)),
            ConfigKey::PostedQueryMaxStoragePerTenant => config.posted_query.quota.max_storage_per_tenant.limit().map(size),
            ConfigKey::Extension(key) => Some(extension_reading(&config.extensions, key)),
        }
    }
}

/// The value one key of the `snapshot` table holds; `None` for a storage
/// quota left unlimited.
fn snapshot_reading(snapshot: &SnapshotConfig, key: SnapshotKey) -> Option<Quantity> {
    match key {
        SnapshotKey::DefaultLifetime => Some(span(snapshot.default_lifetime)),
        SnapshotKey::MaxLifetime => Some(span(snapshot.max_lifetime)),
        SnapshotKey::MaxStoragePerTenant => snapshot.quota.max_storage_per_tenant.limit().map(size),
        SnapshotKey::PreparationLeaseTimeout => Some(span(snapshot.preparation.lease_timeout)),
        SnapshotKey::PreparationRecoveryInterval => Some(span(snapshot.preparation.recovery_interval)),
        SnapshotKey::PreparationScopedOperationTimeout => Some(span(snapshot.preparation.scoped_operation_timeout)),
    }
}

/// The value one key of the `extensions` table holds.
fn extension_reading(extensions: &ExtensionsConfig, key: ExtensionKey) -> Quantity {
    match key {
        ExtensionKey::TemporalDeleteByQueryMaxMatches => count(extensions.temporal_delete_by_query.max_matches.get()),
        ExtensionKey::TemporalAggregationGroupingMaxGroups => count(extensions.temporal_aggregation_grouping.max_groups.get()),
    }
}

/// The port the management plane binds, read only while it binds a port of
/// its own.
fn management_port(management: &ManagementConfig) -> Option<Quantity> {
    match management.mode {
        ManagementMode::SeparatePort => Some(count(management.port)),
        ManagementMode::SharedPort | ManagementMode::Disabled => None,
    }
}

/// The queue table `name` names.
const fn queue(config: &BrokerConfig, name: QueueName) -> &DurableQueue {
    match name {
        QueueName::EntitySideEffects => &config.entity.side_effects.queue,
        QueueName::TemporalHistory => &config.temporal.history.queue,
        QueueName::NotificationDelivery => &config.notifications.delivery.queue,
    }
}

/// The value one key of a queue table holds.
const fn queue_reading(queue: &DurableQueue, key: QueueKey) -> Quantity {
    span(match key {
        QueueKey::PollInterval => queue.poll_interval,
        QueueKey::MaxPollInterval => queue.max_poll_interval,
        QueueKey::LeaseTimeout => queue.lease_timeout,
        QueueKey::RetryInterval => queue.retry_interval,
        QueueKey::MaxRetryInterval => queue.max_retry_interval,
    })
}

/// A duration as a quantity.
const fn span(duration: HumanDuration) -> Quantity {
    Quantity::Duration(duration.duration())
}

/// A byte size as a quantity.
const fn size(size: HumanByteSize) -> Quantity {
    Quantity::Bytes(size.as_u64())
}

/// A count held in a `usize` as a quantity, saturating on a platform whose
/// address width passes 64 bits.
fn width(count: usize) -> Quantity {
    Quantity::Count(u64::try_from(count).unwrap_or(u64::MAX))
}

/// A count as a quantity.
fn count(count: impl Into<u64>) -> Quantity {
    Quantity::Count(count.into())
}
