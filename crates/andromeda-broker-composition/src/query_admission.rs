//! What the queries and filters a request writes are admitted under, as the
//! configuration decides it for every tenant alike.

use andromeda_configuration::schema::{extensions::ExtensionsConfig, request_limits::RequestLimitsConfig};
use andromeda_entity::configured_policy::{filter_complexity_limits, geometry_census_limits};
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_ngsi_ld_query::geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand};
use andromeda_subscription::filter_admission::SubscriptionFilterAdmission;

/// Whether a `near` may carry both distances: only with the
/// `near_distance_band` extension, which conformance mode forces off.
pub(crate) fn near_distance_band(enabled: EnabledExtensions) -> NearDistanceBand {
    if enabled.near_distance_band_enabled() {
        NearDistanceBand::Admitted
    } else {
        NearDistanceBand::Refused
    }
}

/// What every geo-query a request writes is admitted under.
pub(crate) fn geo_query_admission(request_limits: &RequestLimitsConfig, extensions: &ExtensionsConfig) -> GeoQueryAdmission {
    GeoQueryAdmission::new(geometry_census_limits(request_limits), near_distance_band(EnabledExtensions::from(extensions)))
}

/// What a `geoQ`, a `q` and a `csf` a subscription writes are admitted under.
pub(crate) fn subscription_filter_admission(request_limits: &RequestLimitsConfig, extensions: &ExtensionsConfig) -> SubscriptionFilterAdmission {
    SubscriptionFilterAdmission {
        geo_q: geo_query_admission(request_limits, extensions),
        q_complexity: filter_complexity_limits(request_limits),
        language_targeting: EnabledExtensions::from(extensions).language_targeting(),
    }
}
