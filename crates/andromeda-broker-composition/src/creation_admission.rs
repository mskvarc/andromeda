//! Building the admissions a creating request is judged by from the
//! configuration and an engine.
//!
//! A tenant's services are built with these over the tenant's own engine, and
//! the broker-wide unprovisioned admissions over an engine with no store, so
//! a request naming a tenant not provisioned yet is judged by exactly the
//! rules the tenant's own admission would apply.

use crate::{
    blocking_executor::TokioBlockingExecutor,
    event::subscription_endpoint_validator::DeliverySubscriptionEndpointValidator,
    query_admission::subscription_filter_admission,
};
use andromeda_configuration::schema::{entity::batch::EntityBatchConfig, extensions::ExtensionsConfig, request_limits::RequestLimitsConfig};
use andromeda_entity::{
    batch::execution::BatchExecutionConfig,
    configured_policy::{geometry_census_limits, payload_budget},
    write_admission::EntityWriteAdmission,
};
use andromeda_http_subscription::state::SubscriptionRouteAdmission;
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_registration::registration_admission::RegistrationAdmission;
use andromeda_subscription::{
    csource::CsrSubscriptionVariant,
    entity::EntitySubscriptionVariant,
    filter_admission::SubscriptionFilterAdmission,
    subscription_admission::SubscriptionAdmission,
};
use andromeda_temporal::temporal_write_admission::TemporalWriteAdmission;
use std::sync::Arc;

/// How a batch operation is chunked and run, as `batch` configures it.
pub(crate) const fn batch_execution(batch: &EntityBatchConfig) -> BatchExecutionConfig {
    BatchExecutionConfig {
        chunk_concurrency: batch.max_concurrent_chunks.get(),
        chunk_write_concurrency: batch.max_concurrent_chunk_writes.get(),
        chunk_size: batch.chunk_size.get(),
        large_threshold: batch.large_threshold.get(),
        prepare_blocking_threshold: batch.prepare_blocking_threshold.get(),
        async_side_effect_threshold: batch.async_side_effect_threshold.get(),
    }
}

/// The clause 5.5.4 screening of every entity write, expanding with
/// `engine`.
pub(crate) fn entity_write_admission(engine: JsonLdEngine, request_limits: &RequestLimitsConfig, batch: &EntityBatchConfig) -> EntityWriteAdmission {
    EntityWriteAdmission::new(engine, payload_budget(request_limits), Arc::new(TokioBlockingExecutor), batch_execution(batch))
}

/// The screening of a created or updated Temporal Evolution, expanding with
/// `engine`; a temporal write is admitted under the budget a Core write is.
pub(crate) const fn temporal_write_admission(engine: JsonLdEngine, request_limits: &RequestLimitsConfig) -> TemporalWriteAdmission {
    TemporalWriteAdmission::new(engine, payload_budget(request_limits))
}

/// The validation of an entity subscription create, resolving contexts with
/// `engine` and admitting filters under `filters`.
pub(crate) fn entity_subscription_admission(engine: JsonLdEngine, filters: SubscriptionFilterAdmission) -> SubscriptionAdmission<EntitySubscriptionVariant> {
    SubscriptionAdmission::new(
        engine.clone(),
        EntitySubscriptionVariant::new(engine),
        Arc::new(DeliverySubscriptionEndpointValidator),
        filters,
    )
}

/// The validation of a Context Source Registration Subscription create,
/// resolving contexts with `engine` and admitting filters under `filters`.
pub(crate) fn csource_subscription_admission(engine: JsonLdEngine, filters: SubscriptionFilterAdmission) -> SubscriptionAdmission<CsrSubscriptionVariant> {
    SubscriptionAdmission::new(
        engine.clone(),
        CsrSubscriptionVariant::new(engine),
        Arc::new(DeliverySubscriptionEndpointValidator),
        filters,
    )
}

/// The validation both subscription creates of a binding run, over `engine`.
pub(crate) fn subscription_route_admission(
    engine: &JsonLdEngine,
    request_limits: &RequestLimitsConfig,
    extensions: &ExtensionsConfig,
) -> SubscriptionRouteAdmission {
    let filters = subscription_filter_admission(request_limits, extensions);
    SubscriptionRouteAdmission {
        subscriptions: Arc::new(entity_subscription_admission(engine.clone(), filters)),
        csource_subscriptions: Arc::new(csource_subscription_admission(engine.clone(), filters)),
    }
}

/// The validation of a Context Source Registration create, expanding with
/// `engine`; a registration's geometry stays within the limits a geometry
/// standing on its own is admitted under.
pub(crate) const fn registration_admission(engine: JsonLdEngine, request_limits: &RequestLimitsConfig) -> RegistrationAdmission {
    RegistrationAdmission::new(engine, geometry_census_limits(request_limits))
}
