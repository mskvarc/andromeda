//! The JSON literal a Property holds, read as the clause 4.9 target value it
//! stands for.
//!
//! A Property's one structured value is stored in its expanded form, so a JSON
//! literal (`"@type": "@json"`, clause 4.5.2) is the value object
//! `{"@type": "@json", "@value": ...}`, with the JSON the client wrote under
//! `@value`. The clause 4.9 target value data type of such a value is the type
//! of that JSON (number, string, Boolean, array or object), as Table
//! 4.5.19.1-1 reads it for aggregation: the literal 5 equals 5 and orders
//! above 3, the literal `"abc"` matches `^ab`, and the literal `[1, 2]`
//! includes 1, which "is included in the target value, if the latter is an
//! array". The ordering, range and pattern operators match no array.
//!
//! The JSON a literal holds is opaque data, never read as JSON-LD (JSON-LD 1.1
//! expansion algorithm step 13.6; clause 4.5.24.2: "contains data which is not
//! available for JSON-LD interpretation"), so it declares no datatype: an
//! object inside it carrying `@value` and a time `@type` is an object, and no
//! time operand compares with a literal. A `JsonProperty` stores the JSON its
//! client wrote, which may itself be an object with `@type` and `@value`
//! members, so only a Property's value object is read as a literal.
//!
//! An equality is a containment test the GIN index on `value_object` answers:
//! the literal holding the operand, or holding an array one of whose elements
//! is the operand. Containment applies its array-contains-scalar rule only at
//! the top level of a document, so the two shapes are probed apart. Each probe
//! is written as JSON text and bound as `jsonb`
//! ([`jsonb_text`](andromeda_postgresql_seaquery::jsonb::jsonb_text)), which a
//! custom plan folds into a constant; a generic plan casts it for each row the
//! probe tests, as it would build a probe with `jsonb_build_object`. The other
//! operators read the literal out of its value object and compare it as one
//! JSON value ([`json_value_term`](crate::q_predicate::json_value_term)), on
//! the rows the containment of `{"@type": "@json"}` keeps.

use crate::q_predicate::{
    instance_row::InstanceRow,
    json_value_term::{JsonTarget, json_ordering, json_pattern, json_string, json_within},
    value_column::ValueColumn,
};
use andromeda_json_literal::json_text::quoted;
use andromeda_ngsi_ld_query::{
    filter::reading::{interval::Interval, operand::Operand, order_relation::OrderRelation, scalar_test::ScalarTest},
    pattern::Pattern,
};
use andromeda_ngsi_ld_vocabulary::keyword;
use andromeda_postgresql_seaquery::{
    cast::{cast, typed_null},
    jsonb::jsonb_text,
    literal::{int_literal, text_literal},
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
};
use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, value_placement::ValueField};
use sea_query::{CaseStatement, Condition, ExprTrait, SimpleExpr};

/// Whether the stored value `object` is a value object declaring `@json`.
///
/// A node object's `@type` is an IRI or an array of them and a stored array
/// keys none, so only a JSON literal's value object passes.
#[must_use]
pub(crate) fn declares_json(object: SimpleExpr) -> SimpleExpr {
    let marker = format!(r#"{{"{}": "{}"}}"#, keyword::TYPE, keyword::JSON);
    object.array_contains(cast(text_literal(&marker), PostgresType::Jsonb))
}

/// The JSON literal a stored value object declaring `@json` holds, its
/// `@value`; NULL for any other stored value, a Property holding several
/// values included, whose stored array keys no `@type`.
#[must_use]
pub(crate) fn declared_json_literal(object: SimpleExpr) -> SimpleExpr {
    CaseStatement::new()
        .case(declares_json(object.clone()), object.json_get(text_literal(keyword::VALUE)))
        .into()
}

/// The target a value of a JSON literal is, which declares no datatype.
#[must_use]
pub(crate) fn literal_target(value: SimpleExpr) -> JsonTarget {
    JsonTarget {
        presence: value.clone().is_not_null(),
        value,
        datatype: typed_null(PostgresType::Text),
    }
}

/// Whether the instance `row` is a Property, the one family whose value
/// object a JSON literal is.
fn of_a_property(row: InstanceRow) -> SimpleExpr {
    row.attribute_family().eq(int_literal(i64::from(AttributeKind::Property.code())))
}

/// Whether the own value of `row` is a JSON literal, which every reading of a
/// literal by the JSON it holds implies.
#[must_use]
pub(crate) fn holds_json_literal(row: InstanceRow) -> SimpleExpr {
    let object = || row.value(ValueColumn::Field(ValueField::Object));
    of_a_property(row).and(object().is_not_null()).and(declares_json(object()))
}

/// The JSON literal the own value of `row` holds, read where
/// [`holds_json_literal`] holds.
fn own_literal(row: InstanceRow) -> JsonTarget {
    literal_target(row.value(ValueColumn::Field(ValueField::Object)).json_get(text_literal(keyword::VALUE)))
}

/// Whether a JSON value compares with `operand`: every operand but a time
/// value, which compares only with a value declared as one of its form, and
/// nothing in a JSON literal declares a datatype.
const fn compares_with_json(operand: &Operand) -> bool {
    operand.time_form().is_none()
}

/// Whether a comparison of an own value under `test` reads a JSON literal: a
/// pattern always, an equality when one of its operands compares with a JSON
/// value, an ordering and a range when their operand and lower bound do.
#[must_use]
pub(crate) fn reads_literal(test: &ScalarTest) -> bool {
    match test {
        ScalarTest::EqualsAny(operands) => operands.iter().any(compares_with_json),
        ScalarTest::Ordered { operand, .. } => compares_with_json(operand),
        ScalarTest::Within(interval) => compares_with_json(interval.min()),
        ScalarTest::Matches(_) => true,
        ScalarTest::Unsatisfiable => false,
    }
}

/// The JSON text of the value a JSON literal equal to `operand` holds;
/// `None` for a time operand, which no JSON literal equals.
///
/// A number is written as its exact decimal, which JSONB compares by numeric
/// value, so `2` and `2.0` are one number. A URI is the text a String target
/// is compared with.
fn literal_json(operand: &Operand) -> Option<String> {
    match operand {
        Operand::Number(number) => Some(number.to_string()),
        Operand::Boolean(flag) => Some(flag.to_string()),
        Operand::Text(_) | Operand::Uri(_) => operand.text().map(quoted),
        Operand::DateTime(_) | Operand::Date(_) | Operand::Time(_) => None,
    }
}

/// The value object of a JSON literal holding the JSON text `held`, bound as
/// `jsonb`.
fn json_literal_of(held: &str) -> SimpleExpr {
    jsonb_text(format!(r#"{{"{}": "{}", "{}": {held}}}"#, keyword::TYPE, keyword::JSON, keyword::VALUE).as_str())
}

/// Whether the own value of `row` is a JSON literal equal to `operand` or
/// holding an array that includes it (clause 4.9 `equal`); `None` for an
/// operand no JSON literal equals.
///
/// The containment tests decide the term: the literal's JSON is compared by
/// JSONB equality, which is the equality of its JSON type, and no datatype
/// declares it otherwise.
#[must_use]
pub(crate) fn literal_carries(operand: &Operand, row: InstanceRow) -> Option<Condition> {
    let held = literal_json(operand)?;
    let object = || row.value(ValueColumn::Field(ValueField::Object));
    Some(
        Condition::all().add(of_a_property(row)).add(object().is_not_null()).add(
            Condition::any()
                .add(object().array_contains(json_literal_of(&held)))
                .add(object().array_contains(json_literal_of(&format!("[{held}]")))),
        ),
    )
}

/// Whether the own value of `row` is a JSON literal that orders as `relation`
/// says against `operand`; `None` for an operand no JSON value compares with.
#[must_use]
pub(crate) fn literal_ordered(relation: OrderRelation, operand: &Operand, row: InstanceRow) -> Option<Condition> {
    compares_with_json(operand).then(|| {
        Condition::all()
            .add(holds_json_literal(row))
            .add(json_ordering(&own_literal(row), relation, operand))
    })
}

/// Whether the own value of `row` is a JSON literal inside `interval`, both
/// bounds included; `None` for bounds no JSON value compares with.
#[must_use]
pub(crate) fn literal_within(interval: &Interval, row: InstanceRow) -> Option<Condition> {
    compares_with_json(interval.min()).then(|| Condition::all().add(holds_json_literal(row)).add(json_within(&own_literal(row), interval)))
}

/// Whether the own value of `row` is a JSON literal holding a string that
/// matches `pattern`.
#[must_use]
pub(crate) fn literal_matches(pattern: &Pattern, row: InstanceRow) -> SimpleExpr {
    holds_json_literal(row).and(SimpleExpr::from(json_pattern(&own_literal(row), pattern)))
}

/// Whether the own value of `row` is a JSON literal holding a string, a
/// String target of the pattern operators.
#[must_use]
pub(crate) fn holds_literal_string(row: InstanceRow) -> SimpleExpr {
    holds_json_literal(row).and(json_string(&own_literal(row)))
}

#[cfg(test)]
mod tests {
    use crate::q_predicate::{
        instance_row::InstanceRow,
        json_literal_target::{declared_json_literal, holds_literal_string, literal_carries, literal_json, literal_matches, literal_ordered, literal_within},
        lowered_filter::term_of,
        value_column::ValueColumn,
    };
    use andromeda_ngsi_ld_lexicon::time::date_time::NgsiLdDateTime;
    use andromeda_ngsi_ld_number::JsonNumber;
    use andromeda_ngsi_ld_query::filter::reading::{operand::Operand, order_relation::OrderRelation, scalar_test::ScalarTest, term_reading::Test};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::value_placement::ValueField;
    use sea_query::{Condition, Query, SelectStatement, SimpleExpr};

    fn render(condition: Condition) -> SelectStatement {
        Query::select().cond_where(condition).to_owned()
    }

    fn selected(expr: SimpleExpr) -> SelectStatement {
        Query::select().expr(expr).to_owned()
    }

    fn date_time() -> Operand {
        Operand::DateTime("2024-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("a date-time").get())
    }

    /// Clause 4.9 `equal`: the literal holding the operand, or an array
    /// including it, each a containment test of its own because containment
    /// reads a scalar inside an array only at the top level.
    #[test]
    fn an_equality_probes_the_literal_and_an_array_it_holds() {
        for (index, operand) in [Operand::Number(JsonNumber::from(5)), Operand::Text("abc".to_owned()), Operand::Boolean(true)]
            .into_iter()
            .enumerate()
        {
            let condition = literal_carries(&operand, InstanceRow::Current).expect("a JSON value equals the operand");
            assert_statement_snapshot!(
                format!("json-literal-target-an-equality-probes-the-literal-and-an-array-it-holds-{}", index + 1),
                render(condition)
            );
        }
    }

    /// The probe text is JSON for every number and string an operand holds,
    /// an exponent and a character JSON escapes included.
    #[test]
    fn every_probe_is_json_text() {
        let operands = [
            Operand::Number("1e30".parse::<JsonNumber>().expect("a number")),
            Operand::Number("-0.000001".parse::<JsonNumber>().expect("a number")),
            Operand::Text("a\"b\\c\n".to_owned()),
            Operand::Boolean(false),
        ];
        for operand in operands {
            let held = literal_json(&operand).expect("a JSON value equals the operand");
            assert!(serde_json::from_str::<serde_json::Value>(&held).is_ok(), "{held}");
        }
    }

    /// Nothing inside a JSON literal declares a datatype, so no literal is a
    /// time value.
    #[test]
    fn a_time_operand_compares_with_no_literal() {
        let operand = date_time();
        assert!(literal_carries(&operand, InstanceRow::Current).is_none());
        assert!(literal_ordered(OrderRelation::Greater, &operand, InstanceRow::History).is_none());
    }

    /// The literal is read out of its value object and compared as one JSON
    /// value, which declares no datatype.
    #[test]
    fn an_ordering_reads_the_literal_out_of_a_property_value_object() {
        let condition = literal_ordered(OrderRelation::Greater, &Operand::Number(JsonNumber::from(3)), InstanceRow::History).expect("a number compares");
        assert_statement_snapshot!(
            "json-literal-target-an-ordering-reads-the-literal-out-of-a-property-value-object",
            render(condition)
        );
    }

    #[test]
    fn a_range_reads_the_literal_between_both_bounds() {
        let term = term_of("level==1..5");
        let Test::Value(value) = term.test() else {
            panic!("a value test");
        };
        let ScalarTest::Within(interval) = value.test() else {
            panic!("a range");
        };
        let condition = literal_within(interval, InstanceRow::Current).expect("numbers compare");
        assert_statement_snapshot!("json-literal-target-a-range-reads-the-literal-between-both-bounds", render(condition));
    }

    /// Clause 4.9 `patternOp` is defined over String targets, so the pattern
    /// reads a literal holding a string, which the complement ranges over.
    #[test]
    fn a_pattern_and_its_complement_read_a_literal_holding_a_string() {
        let term = term_of("level~=\"^ab\"");
        let Test::Value(value) = term.test() else {
            panic!("a value test");
        };
        let ScalarTest::Matches(pattern) = value.test() else {
            panic!("a pattern");
        };
        assert_statement_snapshot!(
            "json-literal-target-a-pattern-and-its-complement-read-a-literal-holding-a-string-1",
            selected(literal_matches(pattern, InstanceRow::Current))
        );
        assert_statement_snapshot!(
            "json-literal-target-a-pattern-and-its-complement-read-a-literal-holding-a-string-2",
            selected(holds_literal_string(InstanceRow::Current))
        );
    }

    /// Only a value object declaring `@json` holds a literal.
    #[test]
    fn only_a_value_object_declaring_json_holds_a_literal() {
        let statement = selected(declared_json_literal(InstanceRow::Current.value(ValueColumn::Field(ValueField::Object))));
        assert_statement_snapshot!("json-literal-target-only-a-value-object-declaring-json-holds-a-literal", statement);
    }
}
