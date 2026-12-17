//! What a `context_source_registrations` row that no longer reads back as a
//! registration looks like.
//!
//! The broker only ever writes values it validated, so each variant is a column
//! holding something the broker never wrote: a restore from another release, or
//! manual surgery. Each names the column and carries the parser's own rejection.

use crate::csource_registration::stored_information_error::StoredInformationError;
use andromeda_ngsi_ld_lexicon::{
    context_source_pseudonym::ContextSourcePseudonymError,
    dereferenceable_uri::NotDereferenceable,
    duration::error::Iso8601DurationError,
    identifier::IdentifierParseError,
    non_empty_text::NonEmptyTextError,
    positive_milliseconds::PositiveMillisecondsError,
    scope::path::ScopePathError,
    tenant::InvalidTenantName,
};
use andromeda_ngsi_ld_number::{JsonNumberError, json_value::json_error_text::JsonErrorText};
use andromeda_ngsi_ld_query::dataset_selector::DatasetSelectorError;
use andromeda_postgresql_encoding::ewkb::EwkbError;
use andromeda_postgresql_stored_values::registry::UnknownCompactCode;
use mediatype::MediaTypeError;
use thiserror::Error;

/// A stored registration column that does not parse back into its domain type.
#[derive(Debug, Error)]
pub enum StoredRegistrationError {
    /// The `id` column is not a URI.
    #[error("a stored registration id is not a URI: {0}")]
    Id(#[source] IdentifierParseError),
    /// The `registration_name` column is empty text.
    #[error("a stored registrationName is not non-empty text: {0}")]
    RegistrationName(#[source] NonEmptyTextError),
    /// The `description` column is empty text.
    #[error("a stored registration description is not non-empty text: {0}")]
    Description(#[source] NonEmptyTextError),
    /// The `tenant` column is not a tenant name.
    #[error("a stored registration tenant is not a tenant name: {0}")]
    Tenant(#[source] InvalidTenantName),
    /// The `registration_information` rows do not assemble to an
    /// `information`.
    #[error("a stored registration information does not assemble: {0}")]
    Information(#[from] StoredInformationError),
    /// One `dataset_ids` element is not a dataset selector.
    #[error("a stored registration datasetId is not a dataset selector: {0}")]
    DatasetId(#[source] Box<DatasetSelectorError>),
    /// One `scope` label path does not convert back to a scope.
    #[error("a stored registration scope label path is not a scope: {0}")]
    Scope(#[source] ScopePathError),
    /// The `observation_interval_*` columns are not a clause 5.2.11 interval.
    #[error("a stored registration observationInterval is not an interval: {0}")]
    ObservationInterval(#[source] StoredIntervalError),
    /// The `management_interval_*` columns are not a clause 5.2.11 interval.
    #[error("a stored registration managementInterval is not an interval: {0}")]
    ManagementInterval(#[source] StoredIntervalError),
    /// The `location` column is not EWKB of a geometry the broker writes.
    #[error("a stored registration location is not a geometry: {0}")]
    Location(#[source] EwkbError),
    /// The `observation_space` column is not EWKB of a geometry the broker writes.
    #[error("a stored registration observationSpace is not a geometry: {0}")]
    ObservationSpace(#[source] EwkbError),
    /// The `operation_space` column is not EWKB of a geometry the broker writes.
    #[error("a stored registration operationSpace is not a geometry: {0}")]
    OperationSpace(#[source] EwkbError),
    /// The `location_members` column is no object of the `bbox` and the
    /// foreign members of a geometry.
    #[error("the stored bbox and foreign members of a registration location do not deserialize: {}", JsonErrorText::new(.0))]
    LocationMembers(#[source] sonic_rs::Error),
    /// The `observation_space_members` column is no object of the `bbox` and
    /// the foreign members of a geometry.
    #[error("the stored bbox and foreign members of a registration observationSpace do not deserialize: {}", JsonErrorText::new(.0))]
    ObservationSpaceMembers(#[source] sonic_rs::Error),
    /// The `operation_space_members` column is no object of the `bbox` and the
    /// foreign members of a geometry.
    #[error("the stored bbox and foreign members of a registration operationSpace do not deserialize: {}", JsonErrorText::new(.0))]
    OperationSpaceMembers(#[source] sonic_rs::Error),
    /// The `additional_properties` column does not deserialize.
    #[error("a stored registration's Context Source Properties do not deserialize: {}", JsonErrorText::new(.0))]
    AdditionalProperties(#[source] sonic_rs::Error),
    /// The `endpoint` column is not a dereferenceable URI.
    #[error("a stored registration endpoint is not a dereferenceable URI: {0}")]
    Endpoint(#[source] NotDereferenceable),
    /// The `accept` column is not a media type.
    #[error("a stored registration accept member is not a media type: {0}")]
    Accept(#[source] MediaTypeError),
    /// The `mode` column holds a code the forwarding-mode registry never assigned.
    #[error("a stored registration mode is not a known code: {0}")]
    Mode(#[source] UnknownCompactCode),
    /// One `operations` element holds a code the operation registry never assigned.
    #[error("a stored registration operation is not a known code: {0}")]
    Operation(#[source] UnknownCompactCode),
    /// The `refresh_rate_interval` column holds an interval no ISO 8601
    /// duration is held as.
    #[error("a stored registration refreshRate is no duration: {0}")]
    RefreshRate(#[source] Iso8601DurationError),
    /// A `management_*` column holds a member of a registration that declares
    /// no `management`.
    #[error("a stored registration holds management members without declaring management")]
    UndeclaredManagement,
    /// The `management_cache_duration_interval` column holds an interval no
    /// ISO 8601 duration is held as.
    #[error("a stored registration management cacheDuration is no duration: {0}")]
    ManagementCacheDuration(#[source] Iso8601DurationError),
    /// The `management_cooldown_milliseconds` column is not a positive number
    /// of milliseconds.
    #[error("a stored registration management cooldown is not a positive number of milliseconds: {0}")]
    ManagementCooldown(#[source] StoredMillisecondsError),
    /// The `management_timeout_milliseconds` column is not a positive number
    /// of milliseconds.
    #[error("a stored registration management timeout is not a positive number of milliseconds: {0}")]
    ManagementTimeout(#[source] StoredMillisecondsError),
    /// The `context_source_info_*` columns are not two arrays of one length,
    /// or one is present without the other.
    #[error("a stored registration contextSourceInfo does not pair each key with one value")]
    ContextSourceInfoPairs {
        /// How many keys are stored; `None` when the column is `NULL`.
        keys: Option<usize>,
        /// How many values are stored; `None` when the column is `NULL`.
        values: Option<usize>,
    },
    /// The `context_source_alias` column is not a pseudonym.
    #[error("a stored registration contextSourceAlias is not a pseudonym: {0}")]
    ContextSourceAlias(#[source] ContextSourcePseudonymError),
    /// The `status` column holds a code the status registry never assigned.
    #[error("a stored registration status is not a known code: {0}")]
    Status(#[source] UnknownCompactCode),
}

/// Why a stored decimal is not a period in milliseconds (Table 5.2.34-1).
#[derive(Debug, Error)]
pub enum StoredMillisecondsError {
    /// The decimal lies past the range of a JSON number the broker holds.
    #[error(transparent)]
    Range(#[from] JsonNumberError),
    /// The number is zero or negative.
    #[error(transparent)]
    NotPositive(#[from] PositiveMillisecondsError),
}

/// Why a pair of stored interval columns is not a clause 5.2.11 interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum StoredIntervalError {
    /// An `endAt` is stored without a `startAt`, which Table 5.2.11-1 makes
    /// mandatory.
    #[error("an endAt is stored without a startAt")]
    EndWithoutStart,
    /// The stored `endAt` is not after the stored `startAt`.
    #[error("the stored endAt is not after the stored startAt")]
    EndNotAfterStart,
}
