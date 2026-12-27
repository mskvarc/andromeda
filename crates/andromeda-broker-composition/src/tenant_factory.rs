//! Building one tenant's runtime, as the tenancy crate's factory port.
//!
//! The composition root implements this and nothing else can: building a
//! tenant's runtime means naming every service, repository and worker the
//! broker has, which is exactly what `andromeda-tenancy` must not see.

use crate::{
    configuration::section_admission::database_defaults,
    tenant_factory::{
        database_open::TenantDatabaseAccess,
        open_record::TenantOpenRecord,
        runtime::BrokerTenantRuntime,
        subscription_services::placement_terms,
        tenant_build::build_tenant_services,
    },
    tenant_services::TenantServices,
};
use andromeda_configuration::{
    broker_config::BrokerConfig,
    schema::{
        database::DatabaseConfig,
        entity::EntityConfig,
        expiry::ExpiryConfig,
        extensions::ExtensionsConfig,
        federation::forwarding::ForwardingConfigError,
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
use andromeda_delivery::mqtt::pool::MqttTransportPool;
use andromeda_federation::federation_settings::FederationSettings;
use andromeda_ngsi_ld_lexicon::{context_source_alias::ContextSourceAlias, tenant_database_name::TenantDatabaseName};
use andromeda_postgresql_context_store::database_defaults::DatabaseDefaults;
use andromeda_postgresql_pool::database_url::DatabaseUrl;
use andromeda_subscription_forwarding::{mapping::ForwardedSubscriptionRouter, placement_terms::PlacementTerms};
use andromeda_task_runtime::supervisor::TaskSupervisor;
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
mod background_pacer;
/// The one-connection pool of a tenant runtime's build and background work.
pub(crate) mod background_pool;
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
mod subscription_steps;
mod tasks;
mod temporal_history;
mod temporal_intent_task;
mod tenant_build;
/// The connection pools one tenant's runtime holds open and closes last.
pub(crate) mod tenant_pools;
mod tenant_stores;
mod transport;
pub(crate) mod wake_reading;

/// Builds a tenant's runtime from the broker's configuration.
pub(crate) struct BrokerTenantFactory {
    /// Owner-provided configuration required to construct one tenant.
    config: Arc<TenantFactoryConfig>,
    /// The request-path base URL each tenant's serving and background pools
    /// are derived from. Reaches PostgreSQL through the pooler when one is
    /// configured.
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
    /// Forwarding to Context Sources, and the budget of their answers every
    /// tenant shares.
    federation: FederationSettings,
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
    /// The terms the copies of subscriptions are placed under, their receiver
    /// below that `apiRoot`, `None` when the distributed side of subscriptions
    /// is off.
    placement_terms: Option<PlacementTerms>,
    /// The default tenant's alias in effect, from which each tenant's alias
    /// in the `Via` chain follows (Table 5.2.40-1).
    source_alias: ContextSourceAlias,
}

impl TenantFactoryConfig {
    /// The sections a tenant is built from, beside the alias in effect.
    ///
    /// # Errors
    ///
    /// Returns [`ForwardingConfigError`] for an answer size past the platform's
    /// address width, which configuration loading refuses.
    fn new(config: &BrokerConfig, source_alias: ContextSourceAlias) -> Result<TenantFactoryConfig, ForwardingConfigError> {
        Ok(TenantFactoryConfig {
            database: config.database.clone(),
            database_defaults: database_defaults(config),
            request_limits: config.request_limits,
            expiry: config.expiry,
            entity: config.entity.clone(),
            federation: FederationSettings::configured(config.federation.clone(), &config.request_limits)?,
            jsonld: config.jsonld.clone(),
            notifications: config.notifications.clone(),
            snapshot: config.snapshot,
            posted_query: config.posted_query,
            temporal: config.temporal,
            tenancy: config.tenancy.clone(),
            extensions: config.extensions,
            link_field: config.http.link_field,
            public_url: config.server.public_url.clone(),
            placement_terms: placement_terms(&config.server, &config.federation.query),
            source_alias,
        })
    }
}

impl BrokerTenantFactory {
    /// A factory over the broker's configuration.
    ///
    /// # Errors
    ///
    /// As the settings each tenant is built from are refused.
    pub(super) fn new(
        config: &BrokerConfig,
        source_alias: ContextSourceAlias,
        request_url: DatabaseUrl,
        direct_url: DatabaseUrl,
        process_tasks: TaskSupervisor,
        subscription_router: Arc<dyn ForwardedSubscriptionRouter>,
        open_record: Arc<TenantOpenRecord>,
    ) -> Result<BrokerTenantFactory, ForwardingConfigError> {
        Ok(BrokerTenantFactory {
            config: Arc::new(TenantFactoryConfig::new(config, source_alias)?),
            request_url,
            direct_url,
            default_mqtt_pool: OnceLock::new(),
            process_tasks,
            subscription_router,
            open_record,
        })
    }

    /// The MQTT pool of the default tenant's runtime, once it has been built.
    pub(crate) fn default_mqtt_pool(&self) -> Option<Arc<MqttTransportPool>> {
        self.default_mqtt_pool.get().map(Arc::clone)
    }
}

#[async_trait]
impl TenantStateFactory for BrokerTenantFactory {
    type State = TenantServices;
    type Runtime = BrokerTenantRuntime;

    async fn build(&self, tenant: &TenantRef, database: &TenantDatabaseName) -> Result<(Arc<TenantServices>, BrokerTenantRuntime), TenancyError> {
        let serving_url = self.request_url.with_database_name(database);
        let migration_url = self.direct_url.with_database_name(database);
        let reading = self.open_record.take_reading(database, self.config.expiry.sweep_interval.duration()).await;
        let access = TenantDatabaseAccess {
            name: database,
            serving_url: &serving_url,
            migration_url: &migration_url,
            open_record: &self.open_record,
            reading: reading.as_ref(),
        };
        let (services, runtime) = build_tenant_services(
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

        Ok((Arc::new(services), runtime))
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
