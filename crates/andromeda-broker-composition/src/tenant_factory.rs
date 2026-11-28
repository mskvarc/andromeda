//! Building one tenant's runtime, as the tenancy crate's factory port.
//!
//! The composition root implements this and nothing else can: building a
//! tenant's runtime means naming every service, repository and worker the
//! broker has, which is exactly what `andromeda-tenancy` must not see.

use crate::{
    configuration::section_admission::database_defaults,
    tenant_factory::{
        background_pacer::BackgroundPacer,
        commit_consequence::RuntimeCommitConsequencePublisher,
        database_open::TenantDatabaseAccess,
        error::TenantAssemblyError,
        obligation_source::{ObligationSource, TenantObligations},
        open_record::{TenantOpenRecord, TenantOpening},
        periodic_due::PeriodicDue,
        runtime::BrokerTenantRuntime,
        services::{TenantServiceCollaborators, construct_services},
        spatial::indexed_commits,
        storage::initialize_storage,
        subscription_services::advertised_receiver,
        tasks::{
            PeriodicPacing,
            TenantSignals,
            TenantTaskChannels,
            history_schedule,
            snapshot_delivery_signal,
            snapshot_preparation_start::register_snapshot_preparation_slots,
            spatial_maintenance::spatial_catch_up_signal,
            supervise_tasks,
        },
        temporal_history::compose_temporal_history,
        tenant_pools::TenantPools,
        transport::construct_dispatcher,
    },
    tenant_state::AndromedaState,
};
use andromeda_configuration::{
    broker_config::BrokerConfig,
    schema::{
        database::DatabaseConfig,
        entity::EntityConfig,
        expiry::ExpiryConfig,
        extensions::ExtensionsConfig,
        federation::FederationConfig,
        jsonld::JsonLdConfig,
        link_field_layout::LinkFieldLayout,
        notifications::NotificationsConfig,
        posted_query::PostedQueryConfig,
        request_limits::RequestLimitsConfig,
        snapshot::SnapshotConfig,
        temporal::TemporalConfig,
        tenancy::TenancyConfig,
    },
};
use andromeda_context_commit::{commit_consequence_publisher::CommitConsequencePublisher, committer::ContextCommitter};
use andromeda_delivery::mqtt::pool::MqttTransportPool;
use andromeda_ngsi_ld_lexicon::{context_source_alias::ContextSourceAlias, tenant_database_name::TenantDatabaseName};
use andromeda_postgresql_atomic_write::committer::PostgresAtomicCommitter;
use andromeda_postgresql_context_store::database_defaults::DatabaseDefaults;
use andromeda_postgresql_pool::database_url::DatabaseUrl;
use andromeda_subscription_forwarding::{mapping::ForwardedSubscriptionRouter, receiver::ReceiverEndpoint};
use andromeda_task_runtime::{supervisor::TaskSupervisor, wake_trigger::wake_channel};
use andromeda_tenancy::{error::TenancyError, state_factory::TenantStateFactory, tenant_ref::TenantRef};
use async_trait::async_trait;
use std::{
    collections::hash_map::DefaultHasher,
    hash::Hasher,
    sync::{Arc, OnceLock},
};
use tracing::debug;
use url::Url;

mod assembly_invariant;
mod background_lane;
mod background_pacer;
mod commit_consequence;
mod database_open;
mod due_work_check;
mod error;
#[cfg(test)]
mod held_change_fixture;
mod name_dictionaries;
pub(crate) mod obligation_source;
/// The record of the tenant databases the broker opened completely.
pub(crate) mod open_record;
mod pacer_activity;
mod pacer_verdict;
mod periodic_due;
/// Runtime ownership and ordered shutdown.
pub(crate) mod runtime;
mod services;
mod snapshot_services;
mod snapshot_subscriptions;
mod spatial;
mod storage;
pub(crate) mod subscription_services;
mod tasks;
mod temporal_history;
mod temporal_intent_task;
/// The connection pools one tenant's runtime holds open and closes last.
pub(crate) mod tenant_pools;
mod transport;
pub(crate) mod wake_reading;

/// Builds a tenant's runtime from the broker's configuration.
pub(crate) struct BrokerTenantFactory {
    /// Owner-provided configuration required to construct one tenant.
    config: Arc<TenantFactoryConfig>,
    /// The request-path base URL each tenant's serving pool is derived from.
    /// Reaches PostgreSQL through the pooler when one is configured.
    request_url: DatabaseUrl,
    /// The straight-to-PostgreSQL base URL each tenant's migration is derived
    /// from. Never a pooler: the migrator holds a session advisory lock.
    direct_url: DatabaseUrl,
    /// The MQTT pool the unnamed default tenant opened.
    ///
    /// Recorded here because `/readyz` reports on MQTT delivery and the pool
    /// belongs to a runtime the health router has no handle on. Written once:
    /// the unnamed default is the one tenant that is never evicted.
    default_mqtt_pool: OnceLock<Arc<MqttTransportPool>>,
    /// Process task scope from which every tenant supervisor derives cancellation.
    process_tasks: TaskSupervisor,
    /// The platform route from minted subscription identifiers to tenants.
    subscription_router: Arc<dyn ForwardedSubscriptionRouter>,
    /// The record of every complete open, whose standing lets a later open
    /// skip its checks.
    open_record: Arc<TenantOpenRecord>,
}

/// The tables tenant construction reads, kept for every tenant it builds.
struct TenantFactoryConfig {
    /// How a tenant's database is reached and its caches sized.
    database: DatabaseConfig,
    /// The session defaults reconciled on each tenant database it opens.
    database_defaults: DatabaseDefaults,
    /// What one request may cost, which bounds every write a tenant admits.
    request_limits: RequestLimitsConfig,
    /// How a tenant's expired resources are swept.
    expiry: ExpiryConfig,
    /// Entity batches, their side effects, and the spatial index.
    entity: EntityConfig,
    /// Forwarding to Context Sources and this broker's identity.
    federation: FederationConfig,
    /// How a tenant's `@context` documents are resolved.
    jsonld: JsonLdConfig,
    /// How a tenant's notifications are delivered.
    notifications: NotificationsConfig,
    /// How a tenant's Snapshots are kept and prepared.
    snapshot: SnapshotConfig,
    /// How long a tenant holds a paged query sent by POST, and how many.
    posted_query: PostedQueryConfig,
    /// How a tenant's Temporal Evolutions are read, recorded and stored.
    temporal: TemporalConfig,
    /// How tenants are provisioned and kept resident.
    tenancy: TenancyConfig,
    /// Which extensions a tenant serves.
    extensions: ExtensionsConfig,
    /// How every HTTP notification lays out its `Link` field lines, as the
    /// `[http]` table decides for responses.
    link_field: LinkFieldLayout,
    /// The `apiRoot` clients and peers reach the broker at (clause 6.2),
    /// when `server.public_url` configures one.
    public_url: Option<Url>,
    /// The receiver context sources notify this broker at, below that
    /// `apiRoot`, `None` when the distributed side of subscriptions is off.
    receiver: Option<ReceiverEndpoint>,
    /// The default tenant's alias in effect, from which each tenant's alias
    /// in the `Via` chain follows (Table 5.2.40-1).
    source_alias: ContextSourceAlias,
}

impl TenantFactoryConfig {
    /// The sections a tenant is built from, beside the alias in effect.
    fn new(config: &BrokerConfig, source_alias: ContextSourceAlias) -> TenantFactoryConfig {
        TenantFactoryConfig {
            database: config.database.clone(),
            database_defaults: database_defaults(config),
            request_limits: config.request_limits,
            expiry: config.expiry,
            entity: config.entity.clone(),
            federation: config.federation.clone(),
            jsonld: config.jsonld.clone(),
            notifications: config.notifications.clone(),
            snapshot: config.snapshot,
            posted_query: config.posted_query,
            temporal: config.temporal,
            tenancy: config.tenancy.clone(),
            extensions: config.extensions,
            link_field: config.http.link_field,
            public_url: config.server.public_url.clone(),
            receiver: advertised_receiver(&config.server),
            source_alias,
        }
    }
}

impl BrokerTenantFactory {
    /// A factory over the broker's configuration.
    pub(super) fn new(
        config: &BrokerConfig,
        source_alias: ContextSourceAlias,
        request_url: DatabaseUrl,
        direct_url: DatabaseUrl,
        process_tasks: TaskSupervisor,
        subscription_router: Arc<dyn ForwardedSubscriptionRouter>,
        open_record: Arc<TenantOpenRecord>,
    ) -> BrokerTenantFactory {
        BrokerTenantFactory {
            config: Arc::new(TenantFactoryConfig::new(config, source_alias)),
            request_url,
            direct_url,
            default_mqtt_pool: OnceLock::new(),
            process_tasks,
            subscription_router,
            open_record,
        }
    }

    /// The MQTT pool of the default tenant's runtime, once it has been built.
    pub(crate) fn default_mqtt_pool(&self) -> Option<Arc<MqttTransportPool>> {
        self.default_mqtt_pool.get().map(Arc::clone)
    }
}

#[async_trait]
impl TenantStateFactory for BrokerTenantFactory {
    type State = AndromedaState;
    type Runtime = BrokerTenantRuntime;

    async fn build(&self, tenant: &TenantRef, database: &TenantDatabaseName) -> Result<(Arc<AndromedaState>, BrokerTenantRuntime), TenancyError> {
        let serving_url = self.request_url.with_database_name(database);
        let migration_url = self.direct_url.with_database_name(database);
        let reading = self.open_record.take_reading(database, self.config.expiry.sweep_interval.duration());
        let access = TenantDatabaseAccess {
            name: database,
            serving_url: &serving_url,
            migration_url: &migration_url,
            open_record: &self.open_record,
            reading: reading.as_ref(),
        };
        let (state, runtime) = build_tenant_state(
            &self.config,
            &access,
            tenant,
            self.process_tasks.tenant(tenant_jitter_seed(tenant)),
            &self.subscription_router,
        )
        .await
        .map_err(|error| error.into_tenancy_error(tenant))?;

        if tenant.is_unnamed_default() && self.default_mqtt_pool.set(Arc::clone(runtime.mqtt_pool())).is_err() {
            debug!("the default tenant's MQTT pool was already recorded; /readyz keeps reporting on the first");
        }

        Ok((Arc::new(state), runtime))
    }
}

/// A stable per-tenant seed that spreads a tenant's scheduled background tasks
/// away from every other tenant's, so a burst of freshly provisioned tenants does
/// not run every shared task in lockstep and stampede the database. The unnamed
/// default is a singleton that never bursts, so it takes a fixed zero seed.
fn tenant_jitter_seed(tenant: &TenantRef) -> u64 {
    match tenant.tenant_name() {
        None => 0,
        Some(name) => {
            let mut hasher = DefaultHasher::new();
            hasher.write(name.as_str().as_bytes());
            hasher.finish()
        }
    }
}

/// Build every service, repository and worker one tenant needs.
///
/// Private to the factory: it is the factory's whole implementation, and the
/// route table has no business calling it.
async fn build_tenant_state(
    config: &TenantFactoryConfig,
    access: &TenantDatabaseAccess<'_>,
    tenant: &TenantRef,
    task_supervisor: TaskSupervisor,
    subscription_router: &Arc<dyn ForwardedSubscriptionRouter>,
) -> Result<(AndromedaState, BrokerTenantRuntime), TenantAssemblyError> {
    let signals = TenantSignals::new(config.notifications.evaluation.max_queued_changes);
    // The spatial catch-up drain's wake channel is created before the index it
    // serves, which holds its handle from the seed on.
    let (spatial_catch_up_wake, spatial_catch_up_receiver) = wake_channel();
    let storage = initialize_storage(config, access, tenant, spatial_catch_up_signal(spatial_catch_up_wake)).await?;
    let opening = storage.opening;
    // One pacer for every background pass the tenant runs, created before the
    // first of them is registered, so one obligation read decides for all of
    // them while the tenant is quiet.
    let obligations: Arc<dyn ObligationSource> = Arc::new(TenantObligations::new(
        &storage.pool,
        config.receiver.clone(),
        history_schedule(&config.temporal.storage)?,
        opening.columnstore(),
    ));
    let pacer = BackgroundPacer::new(config.expiry.sweep_interval.duration(), obligations);
    // The wake probe's reading is the pacer's first verdict, so a tenant woken
    // for its due work reads its obligations once.
    let pacer = Arc::new(match access.reading {
        Some(reading) => pacer.seeded(reading.obligations, reading.read_at, reading.read_at_wall),
        None => pacer,
    });
    let periodic_due = Arc::new(PeriodicDue::default());
    let temporal = compose_temporal_history(
        &storage.pool,
        &storage.temporal_repo,
        &config.temporal.history,
        config.request_limits.timeout.duration(),
        &task_supervisor,
        &pacer,
    )?;
    // Every write path reaches the `current_attributes` rows through this
    // complete atomic commit implementation, which writes them in the
    // transaction that mutates the entity.
    // The consequence drains' wake channels are created here, before the drains
    // are registered, so the committer can hold their wake handles while the
    // drains are still being assembled; a commit that races assembly and wakes
    // through a retained handle is not lost, and the drain reads it on its first
    // pass. The receivers are handed to registration below. The
    // notification-delivery drain runs under either delivery mode, for the
    // deliveries the tenant database already queues; only a durable commit
    // queues new ones, so only a durable committer holds its wake handle.
    let (side_effect_wake, side_effect_receiver) = wake_channel();
    let (notification_wake, notification_receiver) = wake_channel();
    let committed_notification_wake = config.notifications.delivery.is_durable().then_some(notification_wake);
    // The Snapshot status-delivery drain's wake channel follows the same
    // pattern: created before the service and drain exist so the create-time and
    // update paths can hold a wake handle while the drain is still assembling. A
    // wake raised before the drain's first read is retained by the one-slot
    // channel, so a Snapshot created the instant a tenant loads is not left to
    // the drain's idle fallback.
    let (snapshot_status_wake, snapshot_status_receiver) = wake_channel();
    let snapshot_delivery_signal = snapshot_delivery_signal(snapshot_status_wake.clone());
    let snapshot_preparation_slots = register_snapshot_preparation_slots(&task_supervisor, config.snapshot.preparation.max_concurrent)?;
    let consequence_publisher: Arc<dyn CommitConsequencePublisher> =
        Arc::new(RuntimeCommitConsequencePublisher::new(committed_notification_wake, side_effect_wake));
    let writes: Arc<dyn ContextCommitter> = Arc::new(PostgresAtomicCommitter::new(
        &storage.pool,
        temporal.history_mode,
        config.temporal.history.core_writes,
        Arc::clone(&storage.attribute_names),
        Arc::clone(&storage.entity_type_names),
        consequence_publisher,
    ));
    let writes = indexed_commits(writes, &storage.spatial, tenant)?;
    let dispatcher = construct_dispatcher(&config.notifications.delivery, config.link_field)?;
    let services = construct_services(
        config,
        &storage,
        &signals,
        &dispatcher,
        &temporal.ports,
        TenantServiceCollaborators {
            writes: &writes,
            subscription_router,
            snapshot_delivery_signal,
            snapshot_preparation_slots,
        },
    )?;
    // Before the tenant serves a request, so every companion and copy placed
    // before a change of receiver owes the new one and none placed after it does.
    if let Some(forwarding) = &services.state.subscription_forwarding {
        forwarding.adopt_receiver().await?;
    }
    let channels = TenantTaskChannels {
        signals,
        notification_wake: notification_receiver,
        side_effect_wake: side_effect_receiver,
        snapshot_status_wake,
        snapshot_status_receiver,
        spatial_catch_up_wake: spatial_catch_up_receiver,
        pacer: Arc::clone(&pacer),
        periodic: PeriodicPacing {
            ceiling: config.notifications.periodic.max_poll_interval.duration(),
            pacer: Arc::clone(&pacer),
            due: Arc::clone(&periodic_due),
        },
    };
    // Before the tasks start, so the record's read never runs beside the
    // tenant's first background passes.
    match opening {
        TenantOpening::Verified(_) => {}
        TenantOpening::Checked(columnstore) => access.open_record.record_checked_open(access.name, &storage.pool, columnstore).await,
    }
    let supervision = supervise_tasks(config, &storage, &services, &writes, &dispatcher, task_supervisor, channels)?;
    Ok((
        services.state,
        BrokerTenantRuntime::new(
            storage.hit_flush,
            supervision,
            dispatcher,
            TenantPools {
                serving: storage.pool,
                planned_sessions: storage.planned_sessions,
            },
            pacer,
            periodic_due,
        ),
    ))
}
