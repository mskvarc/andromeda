//! The history columns an entry of a temporal append intent is recorded in.
//!
//! An entry holds the columns its history row will hold, so recording it and
//! reading it while it is still queued take the same values from it: the
//! application inserts them, the live history sources project them, and the
//! one mapping here keeps the two from disagreeing.
//!
//! An entry also keeps the `instanceId` its write supplied, which a row whose
//! UUID spells the identifier already does not repeat.

use andromeda_postgresql_schema::{
    temporal::{AttributeHistory, ScopeHistory},
    temporal_intent::TemporalEntry,
};
use andromeda_postgresql_seaquery::{
    cast::cast,
    pg_type::PostgresType,
    postgis::{reach_or_geometry, repaired_when_invalid},
};
use sea_query::{CaseStatement, ExprTrait, SimpleExpr};

/// How an entry field's value is recorded in its column.
#[derive(Clone, Copy)]
enum Recorded {
    /// As the entry holds it.
    AsHeld,
    /// The repaired form of a geometry, NULL when the geometry is valid.
    RepairedWhenInvalid,
    /// A label path, cast to the `ltree` a `scopeQ` matches.
    AsLtree,
    /// As the entry holds it, NULL beside a `generated_instance_id`, which
    /// identifies the instance alone.
    UnlessGenerated,
}

impl Recorded {
    /// `value` as it is recorded, `field` reading one field of its entry.
    fn of(self, value: SimpleExpr, field: impl Fn(TemporalEntry) -> SimpleExpr) -> SimpleExpr {
        match self {
            Recorded::AsHeld => value,
            Recorded::RepairedWhenInvalid => repaired_when_invalid(value),
            Recorded::AsLtree => cast(value, PostgresType::Ltree),
            Recorded::UnlessGenerated => CaseStatement::new().case(field(TemporalEntry::GeneratedInstanceId).is_null(), value).into(),
        }
    }
}

/// The `attribute_history` value columns, each beside the entry field it is
/// recorded from and how, in the table's column order.
const ATTRIBUTE_FIELDS: [(AttributeHistory, TemporalEntry, Recorded); 25] = [
    (AttributeHistory::AttributeKind, TemporalEntry::AttributeKind, Recorded::AsHeld),
    (AttributeHistory::ValueKind, TemporalEntry::ValueKind, Recorded::AsHeld),
    (AttributeHistory::ObservedAt, TemporalEntry::ObservedAt, Recorded::AsHeld),
    (AttributeHistory::CreatedAt, TemporalEntry::CreatedAt, Recorded::AsHeld),
    (AttributeHistory::ModifiedAt, TemporalEntry::ModifiedAt, Recorded::AsHeld),
    (AttributeHistory::DeletedAt, TemporalEntry::DeletedAt, Recorded::AsHeld),
    (AttributeHistory::ValueDateTime, TemporalEntry::ValueDateTime, Recorded::AsHeld),
    (AttributeHistory::ExpiresAt, TemporalEntry::ExpiresAt, Recorded::AsHeld),
    (AttributeHistory::GeneratedInstanceId, TemporalEntry::GeneratedInstanceId, Recorded::AsHeld),
    (AttributeHistory::ValueTypeKey, TemporalEntry::ValueTypeKey, Recorded::AsHeld),
    (AttributeHistory::ValueDatatypeKey, TemporalEntry::ValueDatatypeKey, Recorded::AsHeld),
    (AttributeHistory::UnitCodeId, TemporalEntry::UnitCodeId, Recorded::AsHeld),
    (AttributeHistory::ValueBoolean, TemporalEntry::ValueBoolean, Recorded::AsHeld),
    (
        AttributeHistory::VerbatimInstanceId,
        TemporalEntry::VerbatimInstanceId,
        Recorded::UnlessGenerated,
    ),
    (AttributeHistory::ValueNumber, TemporalEntry::ValueNumber, Recorded::AsHeld),
    (AttributeHistory::ValueString, TemporalEntry::ValueString, Recorded::AsHeld),
    (AttributeHistory::ValueLanguage, TemporalEntry::ValueLanguage, Recorded::AsHeld),
    (AttributeHistory::ValueGeometry, TemporalEntry::ValueGeometry, Recorded::AsHeld),
    (
        AttributeHistory::ValueGeometryValid,
        TemporalEntry::ValueGeometry,
        Recorded::RepairedWhenInvalid,
    ),
    (AttributeHistory::ValueGeometryReach, TemporalEntry::ValueGeometryReach, Recorded::AsHeld),
    (AttributeHistory::ValueGeometryMembers, TemporalEntry::ValueGeometryMembers, Recorded::AsHeld),
    (AttributeHistory::ValueObject, TemporalEntry::ValueObject, Recorded::AsHeld),
    (AttributeHistory::ValueUri, TemporalEntry::ValueUri, Recorded::AsHeld),
    (AttributeHistory::ObjectTypeKeys, TemporalEntry::ObjectTypeKeys, Recorded::AsHeld),
    (AttributeHistory::SubAttributes, TemporalEntry::SubAttributes, Recorded::AsHeld),
];

/// The `scope_history` value columns, each beside the entry field it is
/// recorded from and how, in the table's column order.
const SCOPE_FIELDS: [(ScopeHistory, TemporalEntry, Recorded); 7] = [
    (ScopeHistory::ValueKind, TemporalEntry::ValueKind, Recorded::AsHeld),
    (ScopeHistory::ObservedAt, TemporalEntry::ObservedAt, Recorded::AsHeld),
    (ScopeHistory::CreatedAt, TemporalEntry::CreatedAt, Recorded::AsHeld),
    (ScopeHistory::ModifiedAt, TemporalEntry::ModifiedAt, Recorded::AsHeld),
    (ScopeHistory::DeletedAt, TemporalEntry::DeletedAt, Recorded::AsHeld),
    (ScopeHistory::ScopePath, TemporalEntry::ScopePath, Recorded::AsLtree),
    (ScopeHistory::VerbatimScopePath, TemporalEntry::VerbatimScopePath, Recorded::AsHeld),
];

/// The `attribute_history` value columns, in the table's column order, beside
/// the identity (`recorded_at`, `write_id`, `write_ordinal`) and the stream.
#[must_use]
pub fn attribute_value_columns() -> [AttributeHistory; 25] {
    ATTRIBUTE_FIELDS.map(|(column, ..)| column)
}

/// The `scope_history` value columns, in the table's column order, beside the
/// identity and the temporal entity.
#[must_use]
pub fn scope_value_columns() -> [ScopeHistory; 7] {
    SCOPE_FIELDS.map(|(column, ..)| column)
}

/// Every `attribute_history` value column beside the value an attribute entry
/// records in it, `field` reading one field of the entry.
///
/// The geometry is recorded as written, and `value_geometry_valid` derives
/// its repaired form from the same field: the one value the entry does not
/// hold as it is recorded. The `instanceId` its write supplied is recorded as
/// text only where no UUID spells it, so a row names its instance once.
pub fn attribute_entry_values(field: impl Fn(TemporalEntry) -> SimpleExpr) -> [(AttributeHistory, SimpleExpr); 25] {
    ATTRIBUTE_FIELDS.map(|(column, entry, recorded)| (column, recorded.of(field(entry), &field)))
}

/// What a stream extent grows by for an attribute entry, `field` reading one
/// field of the entry: the great-circle reach the entry records, else the
/// geometry it records as written, `NULL` for an entry holding no geometry.
///
/// The reach covers the repaired form as well, so an extent grown from it
/// holds every geometry a relation judges.
pub fn recorded_extent(field: impl Fn(TemporalEntry) -> SimpleExpr) -> SimpleExpr {
    reach_or_geometry(field(TemporalEntry::ValueGeometryReach), [field(TemporalEntry::ValueGeometry)])
}

/// Every `scope_history` value column beside the value a Scope entry records
/// in it, `field` reading one field of the entry.
///
/// The label path is cast to the `ltree` a `scopeQ` matches.
pub fn scope_entry_values(field: impl Fn(TemporalEntry) -> SimpleExpr) -> [(ScopeHistory, SimpleExpr); 7] {
    SCOPE_FIELDS.map(|(column, entry, recorded)| (column, recorded.of(field(entry), &field)))
}

#[cfg(test)]
mod tests {
    use crate::history_entry_values::{attribute_entry_values, recorded_extent, scope_entry_values};
    use andromeda_postgresql_schema::temporal_intent::TemporalEntry;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, Iden, Query, SelectStatement, SimpleExpr};

    /// One statement projecting every recorded value under its column name.
    fn rendered(values: impl IntoIterator<Item = (String, SimpleExpr)>) -> SelectStatement {
        let mut select = Query::select();
        for (column, value) in values {
            select.expr_as(value, Alias::new(column));
        }
        select
    }

    /// An `instanceId` a write supplied in the form the broker mints is
    /// recorded as its UUID alone, whatever text its entry keeps of it.
    #[test]
    fn an_attribute_entry_records_each_field_in_its_column_and_the_geometry_as_written_beside_its_repair() {
        let statement =
            rendered(attribute_entry_values(|field: TemporalEntry| Expr::col((Alias::new("e"), field))).map(|(column, value)| (column.to_string(), value)));
        assert_statement_snapshot!(
            "entry-values-an-attribute-entry-records-each-field-in-its-column-and-the-geometry-as-written-beside-its-repair",
            statement
        );
    }

    #[test]
    fn an_extent_grows_by_the_recorded_reach_else_the_recorded_geometry() {
        let entry = |field: TemporalEntry| Expr::col((Alias::new("e"), field));
        let values = rendered(attribute_entry_values(entry).map(|(column, value)| (column.to_string(), value)));
        assert_statement_snapshot!("entry-values-an-extent-grows-by-the-recorded-reach-else-the-recorded-geometry-1", values);
        assert_statement_snapshot!(
            "entry-values-an-extent-grows-by-the-recorded-reach-else-the-recorded-geometry-2",
            rendered([("extent".to_owned(), recorded_extent(entry))])
        );
    }

    /// Clause 4.5.6 gives the temporal Scope no `instanceId`, so a Scope row
    /// records no instance identity.
    #[test]
    fn a_scope_entry_records_its_label_path_as_an_ltree_and_no_instance_identity() {
        let statement =
            rendered(scope_entry_values(|field: TemporalEntry| Expr::col((Alias::new("e"), field))).map(|(column, value)| (column.to_string(), value)));
        assert_statement_snapshot!(
            "entry-values-a-scope-entry-records-its-label-path-as-an-ltree-and-no-instance-identity",
            statement
        );
    }
}
