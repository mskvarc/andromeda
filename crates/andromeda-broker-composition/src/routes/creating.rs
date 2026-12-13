//! The route fragments of the bindings whose routes create resources, each
//! judging a creating request that names a tenant not provisioned yet with
//! its unprovisioned admission before the tenant is provisioned.

use crate::{
    routes::{
        entity::BrokerEntityStateResolver,
        registration::BrokerRegistrationStateResolver,
        subscription::BrokerSubscriptionStateResolver,
        temporal::BrokerTemporalStateResolver,
    },
    tenant_factory::BrokerTenantFactory,
    unprovisioned_admissions::UnprovisionedAdmissions,
};
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_http_entity::routes::EntityRoutes;
use andromeda_http_extraction::accept_language::AcceptLanguageReading;
use andromeda_http_registration::routes::RegistrationRoutes;
use andromeda_http_subscription::routes::SubscriptionRoutes;
use andromeda_http_temporal::routes::TemporalRoutes;
use andromeda_postgresql_context_store::tenant_registry::PostgresTenantRegistry;
use andromeda_tenancy::runtime::TenantRuntimeManager;
use std::sync::Arc;

/// The route fragments of the four creating bindings.
pub(crate) struct CreatingRoutes {
    /// Entity, entity-operation, type and attribute routes.
    pub(crate) entity: EntityRoutes,
    /// Temporal routes.
    pub(crate) temporal: TemporalRoutes,
    /// Context Source Registration routes.
    pub(crate) registration: RegistrationRoutes,
    /// Subscription and Context Source Registration Subscription routes.
    pub(crate) subscription: SubscriptionRoutes,
}

impl CreatingRoutes {
    /// The creating bindings' routes over `tenants`, judging a request to a
    /// tenant not provisioned yet with `unprovisioned`, under the extensions
    /// `enabled` and the `Accept-Language` reading `accept_language`.
    pub(crate) fn new(
        tenants: &Arc<TenantRuntimeManager<PostgresTenantRegistry, BrokerTenantFactory>>,
        unprovisioned: UnprovisionedAdmissions,
        enabled: EnabledExtensions,
        accept_language: AcceptLanguageReading,
    ) -> CreatingRoutes {
        let UnprovisionedAdmissions {
            entity,
            temporal,
            subscription,
            registration,
        } = unprovisioned;
        CreatingRoutes {
            entity: EntityRoutes::new(Arc::new(BrokerEntityStateResolver::new(Arc::clone(tenants), entity)), enabled, accept_language),
            temporal: TemporalRoutes::new(
                Arc::new(BrokerTemporalStateResolver::new(Arc::clone(tenants), temporal)),
                enabled,
                accept_language,
            ),
            registration: RegistrationRoutes::new(Arc::new(BrokerRegistrationStateResolver::new(Arc::clone(tenants), registration))),
            subscription: SubscriptionRoutes::new(Arc::new(BrokerSubscriptionStateResolver::new(Arc::clone(tenants), subscription))),
        }
    }
}
