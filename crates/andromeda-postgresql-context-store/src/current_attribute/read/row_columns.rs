//! The columns a statement selects a `current_attributes` row as, in the
//! order it selects them, and the type the reader decodes each as.
//!
//! [`select_row_columns`] selects the columns in the order of [`RowColumn`]
//! and the reader reads them by position in the same order, so the statement
//! and its reader share one list.

use crate::{column_contract, current_attribute::read::Rows, result_columns::ColumnContract};
use andromeda_postgresql_attribute_instance::{
    stored_number::StoredNumber,
    sub_attribute::{EwkbGeometry, SubAttributeRecord},
};
use andromeda_postgresql_schema::{current::CurrentAttributes, string_value_column::StringValueColumn, uri_value_column::UriValueColumn};
use chrono::{DateTime, Utc};
use sea_query::{Expr, Func, SelectStatement};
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

    /// The two columns a length-split field is held in, the indexed one
    /// first, which a statement selects as one; `None` for a column selected
    /// as itself.
    const fn length_split(self) -> Option<(CurrentAttributes, CurrentAttributes)> {
        match self {
            RowColumn::ValueString => Some((StringValueColumn::Indexed.column(), StringValueColumn::Overflow.column())),
            RowColumn::ValueUri => Some((UriValueColumn::Indexed.column(), UriValueColumn::Overflow.column())),
            RowColumn::Ordinal
            | RowColumn::CreatedAt
            | RowColumn::ModifiedAt
            | RowColumn::SubAttributes
            | RowColumn::AttributeNameKey
            | RowColumn::DatasetKey
            | RowColumn::AttributeKind
            | RowColumn::ValueKind
            | RowColumn::ValueNumber
            | RowColumn::ValueBoolean
            | RowColumn::ValueDateTime
            | RowColumn::ValueGeometry
            | RowColumn::ValueGeometryMembers
            | RowColumn::ValueObject
            | RowColumn::ValueDatatypeKey
            | RowColumn::ValueLanguage
            | RowColumn::ValueTypeKey
            | RowColumn::ObjectTypeKeys
            | RowColumn::UnitCodeId
            | RowColumn::ObservedAt
            | RowColumn::ExpiresAt => None,
        }
    }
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
/// [`RowColumn`].
pub fn select_row_columns(select: &mut SelectStatement) {
    for column in RowColumn::ORDER.iter().copied() {
        match column.length_split() {
            Some((indexed, overflow)) => {
                select.expr_as(Func::coalesce([Expr::col((Rows, indexed)), Expr::col((Rows, overflow))]), indexed);
            }
            None => {
                select.column((Rows, column.column()));
            }
        }
    }
}
