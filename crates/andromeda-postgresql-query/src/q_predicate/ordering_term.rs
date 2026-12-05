//! The ordering Query Terms (`>`/`>=`/`<`/`<=`, clause 4.9) compiled against
//! one stored instance.

use crate::q_predicate::{
    instance_row::InstanceRow,
    json_literal_target::literal_ordered,
    language_map::{LanguageMap, LanguageSelection},
    language_term::some_string_ordered,
    own_value_arms::{OwnValueArms, orders_language_strings},
    typed_column::{typed_column_condition, typed_field_keys},
    value_object_guard::ValueObjectReading,
};
use andromeda_ngsi_ld_query::filter::reading::{comparator::Comparator, operand::Operand, order_relation::OrderRelation};
use sea_query::Condition;

/// Compare the instance's own value: the typed field holding the operand's
/// kind, for an operand a String compares with every string of a
/// `languageMap`, each of which clause 4.9 makes a target value when no target
/// language is given, and for an operand a JSON value compares with a JSON
/// literal.
///
/// A number or a boolean reads no `languageMap`, whose strings no such operand
/// orders against, so a row's probe reads that column's index and the JSON
/// literal a Property's value object holds; `reading` says which readings of
/// `value_object` the comparison reads.
#[must_use]
pub(crate) fn ordering_value(relation: OrderRelation, operand: &Operand, row: InstanceRow, reading: ValueObjectReading) -> Condition {
    ordering_arms(relation, operand, row).reading(reading).either()
}

/// The readings [`ordering_value`] disjoins.
#[must_use]
pub(crate) fn ordering_arms(relation: OrderRelation, operand: &Operand, row: InstanceRow) -> OwnValueArms {
    let language =
        orders_language_strings(operand).then(|| some_string_ordered(&LanguageMap::of_instance(row), LanguageSelection::AnyLanguage, relation, operand));
    OwnValueArms {
        typed: Condition::all().add(typed_column_condition(operand, Comparator::Ordered(relation), row)),
        keys: typed_field_keys(operand, Comparator::Ordered(relation), row),
        language,
        literal: literal_ordered(relation, operand, row),
    }
}
