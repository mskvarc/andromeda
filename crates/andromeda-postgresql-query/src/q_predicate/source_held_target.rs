//! The Relationship instances naming an entity a context source holds (clause
//! 4.5.23.1).
//!
//! A hop is compiled to a read of the entities the store holds. The entities
//! context sources hold are judged before the statement is built, and the ones
//! that hold are named here: an instance of the Relationship meets the test
//! when its `objectType` declares its objects Internal Linked Entities and one
//! of them is among those named.
//!
//! The identifiers bind as one array however many there are.

use crate::q_predicate::{instance_row::InstanceRow, traversal::relationship_kinds, value_column::ValueColumn};
use andromeda_json_literal::json_text::quoted;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::filter::reading::source_held_targets::SourceHeldTargets;
use andromeda_postgresql_schema::{
    current::{CurrentAttributes, SubAttribute},
    temporal::AttributeHistory,
};
use andromeda_postgresql_seaquery::{
    cast::cast,
    pg_array::{any, is_any_of},
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
};
use andromeda_postgresql_stored_values::value_placement::ValueField;
use sea_query::{Condition, Expr, ExprTrait, SimpleExpr};

/// Whether the instance is an annotated Relationship or `ListRelationship`
/// naming one of `targets`.
pub(crate) fn names_target(targets: &SourceHeldTargets, row: InstanceRow) -> Condition {
    annotated_relationship(row).add(
        Condition::any()
            .add(single_object_among(targets, row))
            .add(several_objects_naming(targets, row)),
    )
}

/// Whether the instance is a Relationship or `ListRelationship` carrying an
/// `objectType`.
pub(crate) fn annotated_relationship(row: InstanceRow) -> Condition {
    let object_types = row.field(
        CurrentAttributes::ObjectTypeKeys,
        AttributeHistory::ObjectTypeKeys,
        SubAttribute::ObjectTypeKeys,
    );
    Condition::all()
        .add(Expr::expr(row.attribute_family()).is_in(relationship_kinds()))
        .add(object_types.is_not_null())
}

/// Whether the instance's one object is among `targets`.
///
/// A single object is in the URI field. An entity a source holds has an
/// [`Identifier`], which the field's B-tree bound covers, so the overflow column
/// of longer objects names none.
pub(crate) fn single_object_among(targets: &SourceHeldTargets, row: InstanceRow) -> SimpleExpr {
    is_any_of(row.value(ValueColumn::Field(ValueField::Uri)), targets.ids().iter().map(Identifier::to_string))
}

/// Whether one of the instance's several objects is among `targets`.
///
/// Several objects are an array of their texts in the structured value, which
/// contains the array of one of them. The containment is the test the index
/// over the structured value answers.
pub(crate) fn several_objects_naming(targets: &SourceHeldTargets, row: InstanceRow) -> SimpleExpr {
    let alone: Vec<String> = targets.ids().iter().map(|id| format!("[{}]", quoted(id.as_str()))).collect();
    row.value(ValueColumn::Field(ValueField::Object))
        .array_contains(any(cast(Expr::val(alone), PostgresType::JsonbArray)))
}
