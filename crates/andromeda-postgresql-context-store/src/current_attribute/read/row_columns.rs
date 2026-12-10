//! The columns a statement selects a `current_attributes` row as, in the
//! order it selects them, and the type the reader decodes each as.
//!
//! [`select_row_columns`] selects the columns in the order of [`RowColumn`]
//! and the reader reads them by position in the same order, so the statement
//! and its reader share one list. A statement that leaves the instance's own
//! system times unread still selects every column under its name and type, a
//! typed null in place of each of the two, so one check of the result's
//! columns serves either read.

use crate::{column_contract, current_attribute::read::Rows, result_columns::ColumnContract};
use andromeda_ngsi_ld_query::projection::instance_system_times::InstanceSystemTimes;
use andromeda_postgresql_attribute_instance::{
    stored_number::StoredNumber,
    sub_attribute::{EwkbGeometry, SubAttributeRecord},
};
use andromeda_postgresql_schema::{current::CurrentAttributes, string_value_column::StringValueColumn, uri_value_column::UriValueColumn};
use andromeda_postgresql_seaquery::{cast::typed_null, pg_type::PostgresType};
use andromeda_postgresql_stored_form::hoisted_instance::written_geometry;
use chrono::{DateTime, Utc};
use sea_query::{Expr, Func, IntoIden, SelectStatement, TableRef};
use serde_json::value::RawValue;
use sqlx::types::Json;
use strum::EnumCount;

/// The columns a statement selects a row under, in the order it selects them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumCount)]
pub enum RowColumn {
    /// `ordinal`, null on the left join of an Entity without rows.
    Ordinal,
    /// `created_at`.
    CreatedAt,
    /// `modified_at`.
    ModifiedAt,
    /// `sub_attributes`, null when the instance has none.
    SubAttributes,
    /// `attribute_name_key`.
    AttributeNameKey,
    /// `dataset_key`, the grain key of the instance's `datasetId`.
    DatasetKey,
    /// `attribute_kind`.
    AttributeKind,
    /// `value_kind`.
    ValueKind,
    /// `value_number`.
    ValueNumber,
    /// `value_boolean`.
    ValueBoolean,
    /// `value_date_time`.
    ValueDateTime,
    /// `value_geometry`.
    ValueGeometry,
    /// `value_geometry_members`.
    ValueGeometryMembers,
    /// `value_object`.
    ValueObject,
    /// `value_datatype_key`.
    ValueDatatypeKey,
    /// `value_language`.
    ValueLanguage,
    /// `value_type_key`.
    ValueTypeKey,
    /// `object_type_keys`.
    ObjectTypeKeys,
    /// `unit_code_id`.
    UnitCodeId,
    /// `observed_at`.
    ObservedAt,
    /// `expires_at`.
    ExpiresAt,
    /// `value_string`, or `value_long_text` past the length split.
    ValueString,
    /// `value_uri`, or `value_long_uri` past the length split.
    ValueUri,
}

impl RowColumn {
    /// The `current_attributes` column, or for a length-split field the
    /// indexed column it is selected under.
    #[must_use]
    pub const fn column(self) -> CurrentAttributes {
        match self {
            RowColumn::Ordinal => CurrentAttributes::Ordinal,
            RowColumn::CreatedAt => CurrentAttributes::CreatedAt,
            RowColumn::ModifiedAt => CurrentAttributes::ModifiedAt,
            RowColumn::SubAttributes => CurrentAttributes::SubAttributes,
            RowColumn::AttributeNameKey => CurrentAttributes::AttributeNameKey,
            RowColumn::DatasetKey => CurrentAttributes::DatasetKey,
            RowColumn::AttributeKind => CurrentAttributes::AttributeKind,
            RowColumn::ValueKind => CurrentAttributes::ValueKind,
            RowColumn::ValueNumber => CurrentAttributes::ValueNumber,
            RowColumn::ValueBoolean => CurrentAttributes::ValueBoolean,
            RowColumn::ValueDateTime => CurrentAttributes::ValueDateTime,
            RowColumn::ValueGeometry => CurrentAttributes::ValueGeometry,
            RowColumn::ValueGeometryMembers => CurrentAttributes::ValueGeometryMembers,
            RowColumn::ValueObject => CurrentAttributes::ValueObject,
            RowColumn::ValueDatatypeKey => CurrentAttributes::ValueDatatypeKey,
            RowColumn::ValueLanguage => CurrentAttributes::ValueLanguage,
            RowColumn::ValueTypeKey => CurrentAttributes::ValueTypeKey,
            RowColumn::ObjectTypeKeys => CurrentAttributes::ObjectTypeKeys,
            RowColumn::UnitCodeId => CurrentAttributes::UnitCodeId,
            RowColumn::ObservedAt => CurrentAttributes::ObservedAt,
            RowColumn::ExpiresAt => CurrentAttributes::ExpiresAt,
            RowColumn::ValueString => StringValueColumn::Indexed.column(),
            RowColumn::ValueUri => UriValueColumn::Indexed.column(),
        }
    }

    /// How a statement reading the instance's own system times as
    /// `instance_times` asks selects the column.
    const fn selection(self, instance_times: InstanceSystemTimes) -> ColumnSelection {
        match (self, instance_times) {
            (RowColumn::CreatedAt | RowColumn::ModifiedAt, InstanceSystemTimes::Unneeded) => ColumnSelection::TypedNull(PostgresType::Timestamptz),
            (RowColumn::ValueString, InstanceSystemTimes::Needed | InstanceSystemTimes::Unneeded) => ColumnSelection::LengthSplit {
                indexed: StringValueColumn::Indexed.column(),
                overflow: StringValueColumn::Overflow.column(),
            },
            (RowColumn::ValueUri, InstanceSystemTimes::Needed | InstanceSystemTimes::Unneeded) => ColumnSelection::LengthSplit {
                indexed: UriValueColumn::Indexed.column(),
                overflow: UriValueColumn::Overflow.column(),
            },
            (RowColumn::ValueGeometry, InstanceSystemTimes::Needed | InstanceSystemTimes::Unneeded) => ColumnSelection::WrittenGeometry,
            (
                RowColumn::Ordinal
                | RowColumn::SubAttributes
                | RowColumn::AttributeNameKey
                | RowColumn::DatasetKey
                | RowColumn::AttributeKind
                | RowColumn::ValueKind
                | RowColumn::ValueNumber
                | RowColumn::ValueBoolean
                | RowColumn::ValueDateTime
                | RowColumn::ValueGeometryMembers
                | RowColumn::ValueObject
                | RowColumn::ValueDatatypeKey
                | RowColumn::ValueLanguage
                | RowColumn::ValueTypeKey
                | RowColumn::ObjectTypeKeys
                | RowColumn::UnitCodeId
                | RowColumn::ObservedAt
                | RowColumn::ExpiresAt,
                InstanceSystemTimes::Needed | InstanceSystemTimes::Unneeded,
            )
            | (RowColumn::CreatedAt | RowColumn::ModifiedAt, InstanceSystemTimes::Needed) => ColumnSelection::Column,
        }
    }
}

/// How a statement selects one [`RowColumn`], under the column's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColumnSelection {
    /// The column itself.
    Column,
    /// The two columns a length-split field is held in, as one: the indexed
    /// one, or else the overflow one.
    LengthSplit {
        /// The column within the B-tree bound, whose name the field is
        /// selected under.
        indexed: CurrentAttributes,
        /// The column past the B-tree bound.
        overflow: CurrentAttributes,
    },
    /// A null of the column's type, the column left unread.
    TypedNull(PostgresType),
    /// The geometry as written, which the hoisted row's location row holds
    /// for it ([`written_geometry`]).
    WrittenGeometry,
}

column_contract! {
    RowColumn named CurrentAttributes, by RowColumn::column;
    'r {
        /// The row's `ordinal`, `None` on the left join of an Entity without
        /// rows.
        Ordinal => ordinal: Option<i32>,
        /// The row's `created_at`.
        CreatedAt => created_at: DateTime<Utc>,
        /// The row's `modified_at`.
        ModifiedAt => modified_at: DateTime<Utc>,
        /// The row's `sub_attributes` elements, `None` when it has none.
        SubAttributes => sub_attributes: Option<Vec<SubAttributeRecord>>,
        /// The row's `attribute_name_key`.
        AttributeNameKey => attribute_name_key: i32,
        /// The row's `dataset_key`, borrowed from the row.
        DatasetKey => dataset_key: &'r str,
        /// The row's `attribute_kind`.
        AttributeKind => attribute_kind: i16,
        /// The row's `value_kind`.
        ValueKind => value_kind: i16,
        /// The row's `value_number`.
        ValueNumber => value_number: Option<StoredNumber>,
        /// The row's `value_boolean`.
        ValueBoolean => value_boolean: Option<bool>,
        /// The row's `value_date_time`.
        ValueDateTime => value_date_time: Option<DateTime<Utc>>,
        /// The row's `value_geometry`.
        ValueGeometry => value_geometry: Option<EwkbGeometry>,
        /// The row's `value_geometry_members`.
        ValueGeometryMembers => value_geometry_members: Option<Json<Box<RawValue>>>,
        /// The row's `value_object`.
        ValueObject => value_object: Option<Json<Box<RawValue>>>,
        /// The row's `value_datatype_key`.
        ValueDatatypeKey => value_datatype_key: Option<i32>,
        /// The row's `value_language`.
        ValueLanguage => value_language: Option<String>,
        /// The row's `value_type_key`.
        ValueTypeKey => value_type_key: Option<i32>,
        /// The row's `object_type_keys`.
        ObjectTypeKeys => object_type_keys: Option<Vec<i32>>,
        /// The row's `unit_code_id`.
        UnitCodeId => unit_code_id: Option<i16>,
        /// The row's `observed_at`.
        ObservedAt => observed_at: Option<DateTime<Utc>>,
        /// The row's `expires_at`.
        ExpiresAt => expires_at: Option<DateTime<Utc>>,
        /// The row's String, on whichever side of the length split it sits.
        ValueString => value_string: Option<String>,
        /// The row's URI, on whichever side of the length split it sits.
        ValueUri => value_uri: Option<String>,
    }
}

/// The key of the Entity a row of
/// [`rows_of`](crate::current_attribute::read::rows_of) belongs to, selected
/// ahead of the row's columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumCount)]
pub enum RowKey {
    /// `entity_key`.
    EntityKey,
}

impl RowKey {
    /// The `current_attributes` column.
    #[must_use]
    pub const fn column(self) -> CurrentAttributes {
        match self {
            RowKey::EntityKey => CurrentAttributes::EntityKey,
        }
    }
}

column_contract! {
    RowKey named CurrentAttributes, by RowKey::column;
    'r {
        /// The key of the Entity the row belongs to.
        EntityKey => entity_key: i64,
    }
}

/// Add the columns a row is decoded from to `select`, read from
/// [`Rows`](crate::current_attribute::read::Rows) in the order of
/// [`RowColumn`], the instance's own `created_at` and `modified_at` selected
/// as typed nulls when `instance_times` lets the read leave them out, and the
/// geometry of the hoisted row read from its location row in `location`.
pub(super) fn select_row_columns(select: &mut SelectStatement, location: &TableRef, instance_times: InstanceSystemTimes) {
    for column in RowColumn::ORDER.iter().copied() {
        match column.selection(instance_times) {
            ColumnSelection::Column => {
                select.column((Rows, column.column()));
            }
            ColumnSelection::LengthSplit { indexed, overflow } => {
                select.expr_as(Func::coalesce([Expr::col((Rows, indexed)), Expr::col((Rows, overflow))]), indexed);
            }
            ColumnSelection::TypedNull(ty) => {
                select.expr_as(typed_null(ty), column.column());
            }
            ColumnSelection::WrittenGeometry => {
                select.expr_as(written_geometry(&Rows.into_iden(), location.clone()), column.column());
            }
        }
    }
}
