//! The admissions a creating request naming a tenant not provisioned yet is
//! judged by, built once when the broker starts.
//!
//! A tenant the registry holds no row for has no stored and no cached
//! `@context`, so an engine built from the same `[jsonld]` table and the same
//! recogniser of the broker's own hosted contexts, but with no store behind it,
//! answers every context admission exactly as that tenant's fresh engine
//! would. Each binding's unprovisioned admission is built over that engine by
//! the functions a tenant's own admissions are built by, so a request is
//! refused before its tenant's database is built exactly when the new tenant
//! would refuse it.

use crate::creation_admission::{entity_write_admission, registration_admission, subscription_route_admission, temporal_write_admission};
use andromeda_configuration::broker_config::BrokerConfig;
use andromeda_entity::write_admission::EntityWriteAdmission;
use andromeda_http_context_registry::hosted_context_reference::TenantHostedContexts;
use andromeda_http_subscription::state::SubscriptionRouteAdmission;
use andromeda_jsonld::{configured_engine::build_unstored_engine, error::JsonLdError};
use andromeda_registration::registration_admission::RegistrationAdmission;
use andromeda_temporal::temporal_write_admission::TemporalWriteAdmission;
use std::sync::Arc;

/// The admission of every binding whose routes create resources, for tenants
/// not provisioned yet.
pub(crate) struct UnprovisionedAdmissions {
    /// The entity binding's: Create Entity and Batch Entity Creation.
    pub(crate) entity: EntityWriteAdmission,
    /// The temporal binding's: Create or Update Temporal Evolution.
    pub(crate) temporal: TemporalWriteAdmission,
    /// The subscription binding's: both subscription creates.
    pub(crate) subscription: SubscriptionRouteAdmission,
    /// The registration binding's: Register Context Source.
    pub(crate) registration: RegistrationAdmission,
}

impl UnprovisionedAdmissions {
    /// Build every unprovisioned admission over one engine with no store,
    /// configured as every tenant's engine is.
    ///
    /// # Errors
    ///
    /// Returns the failure of building the engine the `[jsonld]` table
    /// describes, which a tenant's engine would fail with too.
    pub(crate) fn new(config: &BrokerConfig) -> Result<UnprovisionedAdmissions, JsonLdError> {
        let engine = build_unstored_engine(&config.jsonld, Arc::new(TenantHostedContexts::new(config.server.public_url.clone())))?;
        Ok(UnprovisionedAdmissions {
            entity: entity_write_admission(engine.clone(), &config.request_limits, &config.entity.batch),
            temporal: temporal_write_admission(engine.clone(), &config.request_limits),
            subscription: subscription_route_admission(&engine, &config.request_limits, &config.extensions),
            registration: registration_admission(engine, &config.request_limits),
        })
    }
}
