//! Context-source registration policy (ETSI GS CIM 009 clause 5.9).

use crate::{
    entity_probe::RegisteredEntityProbe,
    registration_admission::RegistrationAdmission,
    registration_census::RegistrationCensus,
    removal_hook::RegistrationRemovalHook,
    store::RegistrationStore,
};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_model::notification::CsrChangeEvent;
use andromeda_ngsi_ld_query::{filter::compilation::FilterAdmission, geo::admission::GeoQueryAdmission};
use futures::future::BoxFuture;
use std::sync::Arc;

mod context_source_endpoint;
mod context_source_properties;
mod create;
/// The members of a `ContextSourceRegistration` payload.
pub mod csr_member;
mod delete;
/// The entity-store questions proxied-registration admission asks.
pub mod entity_probe;
/// Registration policy failures.
pub mod error;
pub mod expiry;
#[cfg(test)]
mod fixed_probe;
#[cfg(test)]
mod fixed_store;
mod forwarding_context;
mod geometry;
mod identifier;
pub mod information_compaction;
mod information_expansion;
mod member_presence;
mod mode_rules;
pub mod query;
/// The validation a registration create runs before it reads or writes anything.
pub mod registration_admission;
/// The Create and Update Context Source Registration request body.
pub mod registration_body;
mod registration_body_reading;
/// How many registrations a tenant holds.
pub mod registration_census;
mod registration_compaction;
/// The typed reasons a registration collides with existing context data.
pub mod registration_conflict_reason;
/// The invariants registration policy relies on.
pub mod registration_invariant;
/// The typed reasons a registration request is rejected as `BadRequestData`.
pub mod registration_validation_reason;
/// The distributed side of removing a registration, as a port.
pub mod removal_hook;
/// Fully resolved registration update values and merge policy.
pub mod resolved_update;
mod retrieve;
#[cfg(test)]
mod service_fixture;
/// The registration store port, and the parameter shapes it takes.
pub mod store;
mod update;
mod validation;
mod value_object_watch;

/// Service for managing NGSI-LD context source registrations.
pub struct RegistrationService {
    /// Persists and reads the registrations.
    repo: Arc<dyn RegistrationStore>,
    /// How many registrations the tenant holds, counted as they are created
    /// and deleted.
    census: RegistrationCensus,
    /// Looks into the local entity store when a proxied registration is admitted.
    entity_probe: Arc<dyn RegisteredEntityProbe>,
    /// The store-free validation of a create, which also bounds the geometry
    /// and checks the forwarding `@context` an update writes, and whose
    /// JSON-LD processor every registration operation uses.
    admission: RegistrationAdmission,
    /// Receives each committed registration change; `None` publishes nothing.
    change_sink: Option<Arc<dyn RegistrationChangeSink>>,
    /// The distributed side of removing a registration; `None` until one is attached.
    removal_hook: Option<Arc<dyn RegistrationRemovalHook>>,
    /// What a discovery geo-query is admitted under.
    geo_admission: GeoQueryAdmission,
    /// What a discovery query's `q` is admitted under: the broker's
    /// complexity limits (clause 5.5.6) and `q_target_languages` level.
    filter_admission: FilterAdmission,
}

/// Publishes registration lifecycle changes without coupling policy to a runtime transport.
pub trait RegistrationChangeSink: Send + Sync + 'static {
    /// Publish one committed registration change.
    ///
    /// The returned future resolves once the change is handed over, which may
    /// wait while the consumer catches up: clause 5.11.7 owes a notification
    /// for every change of a matching registration, so none is dropped. The
    /// change has already committed, so dropping the future does not withdraw
    /// it.
    fn publish(&self, event: CsrChangeEvent) -> BoxFuture<'static, ()>;
}

impl RegistrationService {
    /// Create a context-source registration service backed by the supplied
    /// store and the census of what it holds, the local-entity probe
    /// proxied-registration admission consults, and the store-free validation
    /// `admission`, whose JSON-LD processor every operation uses, a discovery
    /// query admitted under `geo_admission` and `filter_admission`.
    #[must_use]
    pub fn new(
        repo: Arc<dyn RegistrationStore>,
        census: RegistrationCensus,
        entity_probe: Arc<dyn RegisteredEntityProbe>,
        admission: RegistrationAdmission,
        change_sink: Option<Arc<dyn RegistrationChangeSink>>,
        geo_admission: GeoQueryAdmission,
        filter_admission: FilterAdmission,
    ) -> RegistrationService {
        RegistrationService {
            repo,
            census,
            entity_probe,
            admission,
            change_sink,
            removal_hook: None,
            geo_admission,
            filter_admission,
        }
    }

    /// Attach the distributed side of registration removal.
    #[must_use]
    pub fn with_removal_hook(mut self, hook: Arc<dyn RegistrationRemovalHook>) -> RegistrationService {
        self.removal_hook = Some(hook);
        self
    }

    /// The JSON-LD processor registrations are expanded and compacted with,
    /// which also resolves the `@context` a registration response names
    /// (clause 5.2.3).
    #[must_use]
    pub const fn engine(&self) -> &JsonLdEngine {
        self.admission.engine()
    }

    /// The store-free validation a create body passes before
    /// [`RegistrationService::create`] takes it.
    #[must_use]
    pub const fn admission(&self) -> &RegistrationAdmission {
        &self.admission
    }

    /// Hand `event` to the change sink, waiting while its consumer catches up; does
    /// nothing without a sink.
    async fn emit_csr_change(&self, event: CsrChangeEvent) {
        if let Some(ref sink) = self.change_sink {
            sink.publish(event).await;
        }
    }
}

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-json-literal",
        "andromeda-jsonld",
        "andromeda-linked-retrieval",
        "andromeda-ngsi-ld-compaction",
        "andromeda-ngsi-ld-geometry",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-model",
        "andromeda-ngsi-ld-number",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-representation",
        "andromeda-ngsi-ld-request",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-persistence-failure",
    ],
    allow_workspace_dev_dependencies: [],
    allow_production_dependencies: [],
}
