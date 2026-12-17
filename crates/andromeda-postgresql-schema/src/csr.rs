//! The `context_source_registrations` relation and its columns.
//!
//! Named through an [`Iden`] enum rather than hand-quoted strings: a column
//! rename moves every reference with it, and a typo becomes a compile error
//! instead of a query that silently selects nothing. Some columns still project
//! through a function or cast, such as `ST_AsEWKB(...)` and `::text[]`, but
//! even those name their column and their output alias through
//! this enum in the statement builder.

use sea_query::Iden;

/// The columns of the `context_source_registrations` relation.
#[derive(Iden, Clone, Copy)]
pub enum Csr {
    /// The `context_source_registrations` table.
    #[iden = "context_source_registrations"]
    Table,
    /// Primary key: the registration's URI identifier.
    Id,
    /// Human-readable registration name.
    RegistrationName,
    /// Free-text description.
    Description,
    /// The rendering revision that produced the registration's
    /// `registration_information.entity_id_pattern_form` values; `NULL` when it
    /// declares no `idPattern`.
    EntityIdPatternFormsRevision,
    /// The `datasetId` list of attribute instances the source provides.
    DatasetIds,
    /// Owning tenant.
    Tenant,
    /// `observationInterval.startAt`; `NULL` when the member is absent.
    ObservationIntervalStart,
    /// `observationInterval.endAt`; `NULL` when absent or open.
    ObservationIntervalEnd,
    /// `managementInterval.startAt`; `NULL` when the member is absent.
    ManagementIntervalStart,
    /// `managementInterval.endAt`; `NULL` when absent or open.
    ManagementIntervalEnd,
    /// `PostGIS` geometry of the registration `location`, as written.
    Location,
    /// The `ST_MakeValid` form of an invalid written `location`, NULL when
    /// the written one is valid.
    LocationValid,
    /// The rectangle the written `location` covers read with great-circle
    /// edges, NULL where it stays within the tolerance of the planar bounding
    /// box; the spatial index keys this box when present.
    LocationReach,
    /// The `bbox` and the foreign members written beside the positions of
    /// `location`, as one JSON object; NULL when it has neither.
    LocationMembers,
    /// `PostGIS` geometry of the `observationSpace`, as written.
    ObservationSpace,
    /// The `ST_MakeValid` form of an invalid written `observationSpace`, NULL
    /// when the written one is valid.
    ObservationSpaceValid,
    /// The rectangle the written `observationSpace` covers read with great-circle
    /// edges, NULL where it stays within the tolerance of the planar bounding
    /// box; the spatial index keys this box when present.
    ObservationSpaceReach,
    /// The `bbox` and the foreign members written beside the positions of
    /// `observationSpace`, as one JSON object; NULL when it has neither.
    ObservationSpaceMembers,
    /// `PostGIS` geometry of the `operationSpace`, as written.
    OperationSpace,
    /// The `ST_MakeValid` form of an invalid written `operationSpace`, NULL
    /// when the written one is valid.
    OperationSpaceValid,
    /// The rectangle the written `operationSpace` covers read with great-circle
    /// edges, NULL where it stays within the tolerance of the planar bounding
    /// box; the spatial index keys this box when present.
    OperationSpaceReach,
    /// The `bbox` and the foreign members written beside the positions of
    /// `operationSpace`, as one JSON object; NULL when it has neither.
    OperationSpaceMembers,
    /// Expiry instant, after which the registration is gone.
    ExpiresAt,
    /// The context source endpoint URI.
    Endpoint,
    /// The endpoint's `accept` media type.
    Accept,
    /// The forwarding mode code (`CsrModeCode`).
    Mode,
    /// The operation codes the source serves (`CsrOperationCode`).
    Operations,
    /// The registration's scopes, as `ltree` label paths a `scopeQ` matches.
    ScopePaths,
    /// The registration's scopes as they were written, in the order of `scope_paths`.
    VerbatimScopePaths,
    /// The refresh rate the source advertises, as months, days and microseconds.
    RefreshRateInterval,
    /// Whether the registration declares a `management` member, empty or not.
    IsManagementDeclared,
    /// `management.cacheDuration`, as months, days and microseconds.
    ManagementCacheDurationInterval,
    /// `management.cooldown`, the exact number of milliseconds.
    ManagementCooldownMilliseconds,
    /// `management.localOnly`.
    ManagementLocalOnly,
    /// `management.timeout`, the exact number of milliseconds.
    ManagementTimeoutMilliseconds,
    /// The `contextSourceInfo` keys, in written order.
    ContextSourceInfoKeys,
    /// The `contextSourceInfo` values, parallel to the keys.
    ContextSourceInfoValues,
    /// The context source alias.
    ContextSourceAlias,
    /// Creation instant (clause 4.8 system attribute).
    CreatedAt,
    /// Last-modification instant (clause 4.8 system attribute).
    ModifiedAt,
    /// The `additionalProperties` JSONB bag of unmodelled members.
    AdditionalProperties,
    /// The Context Source Property document a `csf` filter reads (clause 4.9).
    ContextSourceProperties,
}

/// The `registration_delivery_state` relation: the forwarding statistics and health of
/// one registration (Table 5.2.9-2), split off the registration row because
/// every forwarded request moves them.
#[derive(Iden, Clone, Copy)]
pub enum RegistrationDeliveryState {
    /// The `registration_delivery_state` table.
    Table,
    /// Primary key and foreign key to the owning registration.
    RegistrationId,
    /// Count of forwarded requests.
    TimesSent,
    /// Count of forwarded requests that failed.
    TimesFailed,
    /// Instant of the last successful contact.
    LastSuccess,
    /// Instant of the last failed contact.
    LastFailure,
    /// The health status code (`CsrStatusCode`).
    Status,
}

/// The `registration_information` relation: a registration's `information`
/// (clause 5.2.10), one row per `EntityInfo` of an item, or one row without
/// entity columns for an item without `entities`. Absence is `NULL`.
#[derive(Iden, Clone, Copy)]
pub enum RegistrationInformation {
    /// The `registration_information` table.
    Table,
    /// Foreign key to the owning `context_source_registrations` row.
    RegistrationId,
    /// The item's position in `information`, from 0.
    ItemOrdinal,
    /// The `EntityInfo`'s position in the item's `entities`, from 0; 0 for an
    /// item without `entities`.
    SelectorOrdinal,
    /// The `EntityInfo` type names in written order; `NULL` for an item
    /// without `entities`.
    EntityTypes,
    /// How Table 5.2.8-1 `type` was written: 1 one name, 2 an array.
    EntityTypeShape,
    /// The `EntityInfo` `id`, or `NULL`.
    EntityId,
    /// The `EntityInfo` `idPattern` as written, or `NULL`.
    EntityIdPattern,
    /// The portable restatement of `EntityIdPattern` the store evaluates in
    /// its place; `NULL` exactly when the pattern is.
    EntityIdPatternForm,
    /// The item's `propertyNames` as `attribute_names` keys; `NULL` when
    /// absent.
    PropertyNameKeys,
    /// The item's `relationshipNames` as `attribute_names` keys; `NULL` when
    /// absent.
    RelationshipNameKeys,
}

#[cfg(test)]
mod tests {
    use crate::csr::{Csr, RegistrationDeliveryState, RegistrationInformation};
    use pretty_assertions::assert_eq;
    use sea_query::Iden;

    #[test]
    fn csr_table_name() {
        assert_eq!(Csr::Table.to_string(), "context_source_registrations");
    }

    #[test]
    fn csr_column_names() {
        assert_eq!(Csr::Id.to_string(), "id");
        assert_eq!(Csr::RegistrationName.to_string(), "registration_name");
        assert_eq!(Csr::DatasetIds.to_string(), "dataset_ids");
        assert_eq!(Csr::ObservationIntervalStart.to_string(), "observation_interval_start");
        assert_eq!(Csr::IsManagementDeclared.to_string(), "is_management_declared");
        assert_eq!(Csr::ContextSourceInfoKeys.to_string(), "context_source_info_keys");
        assert_eq!(Csr::ObservationSpace.to_string(), "observation_space");
        assert_eq!(Csr::LocationValid.to_string(), "location_valid");
        assert_eq!(Csr::ObservationSpaceValid.to_string(), "observation_space_valid");
        assert_eq!(Csr::OperationSpaceValid.to_string(), "operation_space_valid");
        assert_eq!(Csr::LocationReach.to_string(), "location_reach");
        assert_eq!(Csr::ObservationSpaceReach.to_string(), "observation_space_reach");
        assert_eq!(Csr::OperationSpaceReach.to_string(), "operation_space_reach");
        assert_eq!(Csr::LocationMembers.to_string(), "location_members");
        assert_eq!(Csr::ObservationSpaceMembers.to_string(), "observation_space_members");
        assert_eq!(Csr::OperationSpaceMembers.to_string(), "operation_space_members");
        assert_eq!(Csr::AdditionalProperties.to_string(), "additional_properties");
        assert_eq!(Csr::ContextSourceProperties.to_string(), "context_source_properties");
    }

    #[test]
    fn registration_delivery_state_column_names() {
        assert_eq!(RegistrationDeliveryState::Table.to_string(), "registration_delivery_state");
        assert_eq!(RegistrationDeliveryState::RegistrationId.to_string(), "registration_id");
        assert_eq!(RegistrationDeliveryState::TimesSent.to_string(), "times_sent");
        assert_eq!(RegistrationDeliveryState::Status.to_string(), "status");
    }

    #[test]
    fn registration_information_column_names() {
        assert_eq!(RegistrationInformation::Table.to_string(), "registration_information");
        assert_eq!(RegistrationInformation::EntityTypes.to_string(), "entity_types");
        assert_eq!(RegistrationInformation::PropertyNameKeys.to_string(), "property_name_keys");
        assert_eq!(RegistrationInformation::EntityIdPatternForm.to_string(), "entity_id_pattern_form");
        assert_eq!(RegistrationInformation::SelectorOrdinal.to_string(), "selector_ordinal");
    }
}
