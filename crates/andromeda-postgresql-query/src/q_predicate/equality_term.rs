//! The equality Query Terms (`==` with a value, a value list or a range,
//! clause 4.9) asserted against one stored instance; a complement of each is
//! their failure ([`verdict_condition`](crate::q_predicate::verdict_condition)).

use crate::q_predicate::{
    instance_row::InstanceRow,
    json_literal_target::{literal_carries, literal_within},
    language_map::{LanguageMap, LanguageSelection},
    language_term::some_string_in_range,
    own_value_arms::{OwnValueArms, orders_language_strings},
    structured_target::{carries_operand, contains_operand},
    typed_column::{typed_column_condition, typed_field_conditions, typed_field_keys},
    value_column::ValueColumn,
    value_object_guard::ValueObjectReading,
};
use andromeda_ngsi_ld_query::filter::reading::{comparator::Comparator, interval::Interval, operand::Operand, order_relation::OrderRelation};
use andromeda_postgresql_seaquery::literal::false_literal;
use andromeda_postgresql_stored_values::value_placement::ValueField;
use sea_query::{Condition, ExprTrait, SimpleExpr};

/// Whether the instance's own value equals one of `operands` (`==` with a
/// value or a value list), against the fields of one instance that can hold
/// the clause 4.9 target value of a path with no target language.
///
/// Clause 4.9 compares every member of a value list with the equality
/// operator, so the list holds when any of them matches. A target-language
/// path addresses `languageMap` keys instead, and is decided over the map's
/// strings one by one. The structured value and the JSON literal a Property
/// holds are read as `reading` says.
#[must_use]
pub(crate) fn equals_any_value(operands: &[Operand], row: InstanceRow, reading: ValueObjectReading) -> Condition {
    match operands {
        [operand] => carries_any_target_value(operand, row, reading),
        operands => operands
            .iter()
            .fold(Condition::any(), |cond, operand| cond.add(carries_any_target_value(operand, row, reading))),
    }
}

/// Whether any column that can hold an unqualified clause 4.9 target value
/// holds `operand`.
///
/// A scalar target lives in one typed column; a `LanguageProperty`'s
/// `languageMap`, a `ListProperty`'s `valueList`, a `ListRelationship`'s
/// `objectList`, a multi-term `VocabProperty`'s `vocab` and an array-valued
/// Property all live in `value_object`, where an equality "Is included in the
/// target value", and so does a JSON literal, read as the JSON it holds, each
/// where `reading` reads it. Clause 4.9 names each of them a target value, so
/// every reading is tested and disjoined; the row's own check constraint leaves
/// exactly one value column populated per row, and a stored structured value
/// is either a JSON literal or none, so at most one disjunct holds. Unequal is
/// the total negation of this same disjunction, so the two operators cannot
/// drift apart.
fn carries_any_target_value(operand: &Operand, row: InstanceRow, reading: ValueObjectReading) -> Condition {
    equality_arms(operand, row).reading(reading).either()
}

/// The readings an equality with one operand disjoins, each answered by an
/// index of its own: every typed field holding a kind the operand compares
/// with, the structured value, and a JSON literal.
///
/// The index path of the term reads each arm on its own, so all are built
/// here once and none can drift from the condition the page rechecks.
#[derive(Debug, Clone)]
pub struct EqualityArms {
    /// The equality on each typed field, one field each.
    pub fields: Vec<SimpleExpr>,
    /// The operand carried as the target value of a structured value;
    /// `None` where the equality leaves the structured value unread.
    pub structured: Option<Condition>,
    /// The operand equal to a JSON literal or included in the array one holds
    /// ([`literal_carries`]); `None` for an operand no JSON literal equals,
    /// and where the equality leaves the JSON literal unread.
    pub literal: Option<Condition>,
}

/// The index entries that bound the rows of an equality's arms from above,
/// arm by arm, each answered by the index of its arm.
#[derive(Debug, Clone)]
pub struct EqualityKeys {
    /// The equality on each typed field's columns alone
    /// ([`typed_field_keys`]), one field each, which every row
    /// [`EqualityArms::fields`] keeps passes.
    pub fields: Vec<SimpleExpr>,
    /// The structured value's containment tests alone
    /// ([`contains_operand`]), which every row [`EqualityArms::structured`]
    /// keeps passes.
    pub structured: Condition,
    /// The JSON literal's containment tests, which decide
    /// [`EqualityArms::literal`] and so are its keys.
    pub literal: Option<Condition>,
}

impl EqualityArms {
    /// The arms with the readings of `value_object` (the structured value
    /// and the JSON literal) as `reading` says.
    #[must_use]
    pub(crate) fn reading(self, reading: ValueObjectReading) -> EqualityArms {
        EqualityArms {
            structured: reading.kept_object(self.structured),
            literal: reading.kept_literal(self.literal),
            ..self
        }
    }

    /// The term's condition: some reading holds.
    #[must_use]
    pub fn either(self) -> Condition {
        Condition::any()
            .add(self.fields.into_iter().reduce(ExprTrait::or).unwrap_or_else(false_literal))
            .add_option(self.structured)
            .add_option(self.literal)
    }
}

/// The arms of an equality of the instance's own value with `operand`.
#[must_use]
pub(crate) fn equality_arms(operand: &Operand, row: InstanceRow) -> EqualityArms {
    let column: SimpleExpr = row.value(ValueColumn::Field(ValueField::Object));
    EqualityArms {
        fields: typed_field_conditions(operand, Comparator::Equal, row),
        structured: Some(carries_operand(&column, &row.value_type_key(), &row.attribute_family(), operand)),
        literal: literal_carries(operand, row),
    }
}

/// The index entries bounding the arms of an equality of the instance's own
/// value with `operand`.
#[must_use]
pub(crate) fn equality_keys(operand: &Operand, row: InstanceRow) -> EqualityKeys {
    let column: SimpleExpr = row.value(ValueColumn::Field(ValueField::Object));
    EqualityKeys {
        fields: typed_field_keys(operand, Comparator::Equal, row),
        structured: contains_operand(&column, &row.value_type_key(), &row.attribute_family(), operand),
        literal: literal_carries(operand, row),
    }
}

/// Whether the target value sits inside `interval`, both bounds included
/// (clause 4.9 `Range`).
///
/// A range is two ordering comparisons, which JSONB containment cannot express,
/// so the `languageMap` of a `LanguageProperty` is read string by string
/// instead: clause 4.9 makes each of its strings a target value of its own, so
/// a map holding a string in the interval is inside it. The `languageMap` and
/// the JSON literal a Property holds are read as `reading` says.
#[must_use]
pub(crate) fn within_range(interval: &Interval, row: InstanceRow, reading: ValueObjectReading) -> Condition {
    range_arms(interval, row).reading(reading).either()
}

/// The readings [`within_range`] disjoins: the typed column holding the
/// operand kind, for bounds a String compares with one string of a
/// `languageMap`, and for bounds a JSON value compares with a JSON literal.
#[must_use]
pub(crate) fn range_arms(interval: &Interval, row: InstanceRow) -> OwnValueArms {
    let language =
        orders_language_strings(interval.min()).then(|| some_string_in_range(&LanguageMap::of_instance(row), LanguageSelection::AnyLanguage, interval));
    let lower = Comparator::Ordered(OrderRelation::GreaterOrEqual);
    let upper = Comparator::Ordered(OrderRelation::LessOrEqual);
    OwnValueArms {
        typed: Condition::all()
            .add(typed_column_condition(interval.min(), lower, row))
            .add(typed_column_condition(interval.max(), upper, row)),
        keys: typed_field_keys(interval.min(), lower, row)
            .into_iter()
            .zip(typed_field_keys(interval.max(), upper, row))
            .map(|(min, max)| min.and(max))
            .collect(),
        language,
        literal: literal_within(interval, row),
    }
}
