//! The [`RegistrationService`] policy unit tests run against.

use crate::{
    RegistrationChangeSink,
    RegistrationService,
    fixed_store::FixedStore,
    registration_admission::RegistrationAdmission,
    registration_census::RegistrationCensus,
    store::registration_records::RegistrationRecords,
};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_geometry::geometry_census::{GeometryCensusLimits, GeometryPositionLimit};
use andromeda_ngsi_ld_model::notification::CsrChangeEvent;
use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
use andromeda_ngsi_ld_query::{
    filter::{compilation::FilterAdmission, complexity::FilterComplexityLimits, language_targeting::LanguageTargeting},
    geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand},
};
use futures::future::{self, BoxFuture};
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};

/// Every change event a service published, in order.
#[derive(Default)]
pub(crate) struct RecordingSink(pub(crate) Mutex<Vec<CsrChangeEvent>>);

impl RegistrationChangeSink for RecordingSink {
    fn publish(&self, event: CsrChangeEvent) -> BoxFuture<'static, ()> {
        self.0.lock().expect("event log").push(event);
        Box::pin(future::ready(()))
    }
}

/// An engine with remote context fetching disabled, so a remote context can
/// only fail to load.
pub(crate) fn offline_engine() -> JsonLdEngine {
    JsonLdEngine::builder().allow_remote(false).build().expect("engine builds")
}

/// Geometry limits no fixture reaches.
pub(crate) fn geometry_limits() -> GeometryCensusLimits {
    GeometryCensusLimits {
        positions: GeometryPositionLimit::new(NonZeroUsize::MIN.saturating_add(999_999)),
        values: JsonValueLimit::new(NonZeroUsize::MIN.saturating_add(999_999)),
    }
}

/// A service over `store` reading contexts through `engine`, publishing its change events to `sink`, under the broker's
/// default `q` limits (1000 comparisons, 16 levels) and the specification's
/// target languages, with geometry limits no
/// fixture reaches, counting none of the store's registrations.
pub(crate) fn service_over(store: Arc<FixedStore>, engine: JsonLdEngine, sink: Option<Arc<dyn RegistrationChangeSink>>) -> RegistrationService {
    service_counting(store, RegistrationCensus::new(0), engine, sink)
}

/// A service like [`service_over`] that counts its registrations in `census`.
pub(crate) fn service_counting(
    store: Arc<FixedStore>,
    census: RegistrationCensus,
    engine: JsonLdEngine,
    sink: Option<Arc<dyn RegistrationChangeSink>>,
) -> RegistrationService {
    RegistrationService::new(
        Arc::clone(&store) as Arc<dyn RegistrationRecords>,
        store,
        census,
        RegistrationAdmission::new(engine, geometry_limits()),
        sink,
        GeoQueryAdmission::new(geometry_limits(), NearDistanceBand::Refused),
        FilterAdmission {
            complexity: FilterComplexityLimits::new(NonZeroUsize::MIN.saturating_add(999), NonZeroUsize::MIN.saturating_add(15)),
            language_targeting: LanguageTargeting::Specification,
        },
    )
}
