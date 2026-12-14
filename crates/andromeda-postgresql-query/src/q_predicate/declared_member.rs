//! Whether some member of a structured value is a Query Term operand under
//! the data type its declaration gives it.
//!
//! JSONB containment compares JSON types, while clause 4.9 compares data
//! types: a JSON string declared as an XSD number is a number, one declared
//! as `xsd:boolean` a Boolean, one declared as a clause 4.6.3 time value that
//! time value, and every other JSON string a String. A member is declared by
//! its own `@type` when the broker recognises it, and otherwise by the
//! `valueType` of a Property or a `ListProperty`, which declares every
//! primitive member of its value (clause 4.5.2), when it has one. A member
//! that is a JSON literal holds opaque JSON no
//! datatype declares (clause 4.5.24.2), so it is read as the JSON it holds. A
//! containment probe that matches a JSON string therefore only narrows the
//! candidates, and each member of a candidate is read the way one JSON value
//! is read ([`lift_comparison`]) to decide it.

use crate::{
    declared_operand::deciding_datatype,
    jsonb::{LiftedComparison, lift_comparison},
    operator::compare,
    q_predicate::json_literal_target::declares_json,
};
use andromeda_ngsi_ld_query::filter::reading::{comparator::Comparator, operand::Operand};
use andromeda_ngsi_ld_vocabulary::keyword;
use andromeda_postgresql_schema::name_dictionary::EntityTypeNames;
use andromeda_postgresql_seaquery::{
    json_type::{JsonType, jsonb_type_is},
    jsonb::jsonb_array_elements,
    literal::{int_literal, text_literal},
    pg_operator::PgBinaryOperator,
    spliced_case::spliced_case,
};
use sea_query::{Alias, CaseStatement, Expr as SeaExpr, ExprTrait, Func, JoinType, Query, SimpleExpr};

/// The alias one member of the structured value is read under.
const MEMBER: &str = "dm";

/// The output column of `jsonb_array_elements`.
const MEMBER_VALUE: &str = "value";

/// The alias the dictionary row naming the instance's `valueType` is read
/// under.
const VALUE_TYPE: &str = "dmt";

/// The alias the datatype declaring one member is read under, computed once
/// for every reading of the member.
const DECLARATION: &str = "dmd";

/// The column of [`DECLARATION`] holding the datatype.
const DATATYPE: &str = "datatype";

/// Whether some member of the structured value in `column` equals `operand`,
/// `value_type` being the `valueType` key that declares the members, NULL
/// when none does.
///
/// A member is its own value when it is a scalar and its `@value` when it is
/// a value node. A value that is not an array holds no member: the array test
/// sits inside a `CASE` because the conjuncts of a `WHERE` run in whatever
/// order the planner picks, and unnesting an object raises an error rather
/// than yielding no rows.
#[must_use]
pub fn some_member_equals(column: &SimpleExpr, value_type: &SimpleExpr, operand: &Operand) -> SimpleExpr {
    let lifted = member_comparison(operand);
    let mut declaration = Query::select();
    declaration.expr_as(member_datatype(), Alias::new(DATATYPE));
    let mut scan = Query::select();
    scan.expr(int_literal(1))
        .from_function(jsonb_array_elements(member_array(column)), Alias::new(MEMBER))
        .join_as(
            JoinType::LeftJoin,
            EntityTypeNames::Table,
            Alias::new(VALUE_TYPE),
            // clone: sea-query owns every operand, and one key is read by several tests
            SeaExpr::col((Alias::new(VALUE_TYPE), EntityTypeNames::EntityTypeNameKey)).eq(value_type.clone()),
        )
        .join_lateral(JoinType::Join, declaration, Alias::new(DECLARATION), SimpleExpr::from(true))
        .and_where(compare(lifted.stored, Comparator::Equal, lifted.operand));
    SeaExpr::exists(scan)
}

/// The structured value in `column` when it is an array, NULL otherwise.
fn member_array(column: &SimpleExpr) -> SimpleExpr {
    // clone: sea-query owns every operand, and one column is read by several tests
    spliced_case(CaseStatement::new().case(jsonb_type_is(column.clone(), JsonType::Array), column.clone()))
}

/// The member the scan reads.
fn member() -> SimpleExpr {
    SimpleExpr::from(SeaExpr::col((Alias::new(MEMBER), Alias::new(MEMBER_VALUE))))
}

/// The datatype that declares the member the scan reads: its own `@type`
/// before the instance's `valueType` ([`deciding_datatype`]), and neither when
/// it is a JSON literal.
fn member_datatype() -> SimpleExpr {
    let declared_by_value_type = SimpleExpr::from(SeaExpr::col((Alias::new(VALUE_TYPE), EntityTypeNames::Name)));
    let declared = deciding_datatype(member().json_get_text(text_literal(keyword::TYPE)), declared_by_value_type);
    spliced_case(CaseStatement::new().case(declares_json(member()).not(), declared))
}

/// The member the scan reads and `operand`, lifted into the domain the
/// operand's kind is ordered in: the member's `@value` when it is a value node
/// and the member itself otherwise, under the datatype [`DECLARATION`] holds.
fn member_comparison(operand: &Operand) -> LiftedComparison {
    let stored = SimpleExpr::from(Func::coalesce([member().json_get(text_literal(keyword::VALUE)), member()]));
    let datatype = SimpleExpr::from(SeaExpr::col((Alias::new(DECLARATION), Alias::new(DATATYPE))));
    lift_comparison(operand, stored, datatype)
}

#[cfg(test)]
mod tests {
    use crate::q_predicate::{
        declared_member::{member_array, member_comparison, member_datatype, some_member_equals},
        instance_row::InstanceRow,
        value_column::ValueColumn,
    };
    use andromeda_ngsi_ld_lexicon::time::{date::NgsiLdDate, date_time::NgsiLdDateTime, time_of_day::NgsiLdTime};
    use andromeda_ngsi_ld_number::JsonNumber;
    use andromeda_ngsi_ld_query::filter::reading::operand::Operand;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::value_placement::ValueField;
    use sea_query::{Alias, Expr as SeaExpr, Query, SelectStatement, SimpleExpr};

    fn render(expr: SimpleExpr) -> SelectStatement {
        Query::select().expr(expr).to_owned()
    }

    fn column() -> SimpleExpr {
        SeaExpr::col(Alias::new("value_object"))
    }

    fn value_type() -> SimpleExpr {
        SeaExpr::col(Alias::new("value_type_key"))
    }

    #[test]
    fn only_an_array_is_unnested() {
        let statement = render(some_member_equals(&column(), &value_type(), &Operand::Boolean(true)));
        assert_statement_snapshot!("declared-member-only-an-array-is-unnested", statement);
    }

    /// Clause 4.5.2 and RDF 1.1 Concepts section 3.3: a member's own `@type`
    /// declares it when the broker recognises it, and the `valueType`
    /// otherwise.
    #[test]
    fn a_member_is_declared_by_its_own_recognised_type_before_the_value_type() {
        let statement = render(some_member_equals(&column(), &value_type(), &Operand::Number(JsonNumber::from(4))));
        assert_statement_snapshot!(
            "declared-member-a-member-is-declared-by-its-own-recognised-type-before-the-value-type",
            statement
        );
    }

    #[test]
    fn a_number_member_reads_a_string_declared_as_an_xsd_number() {
        let statement = render(some_member_equals(&column(), &value_type(), &Operand::Number(JsonNumber::from(4))));
        assert_statement_snapshot!("declared-member-a-number-member-reads-a-string-declared-as-an-xsd-number", statement);
    }

    #[test]
    fn a_string_member_leaves_out_a_string_declared_as_another_data_type() {
        let statement = render(some_member_equals(&column(), &value_type(), &Operand::Text("4".to_owned())));
        assert_statement_snapshot!("declared-member-a-string-member-leaves-out-a-string-declared-as-another-data-type", statement);
    }

    #[test]
    fn the_reading_of_a_member_is_spliced_for_every_operand_kind() {
        let instant = "2024-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("valid date-time").get();
        let date = "2024-01-01".parse::<NgsiLdDate>().expect("valid full-date").get();
        let time = "12:00:00Z".parse::<NgsiLdTime>().expect("valid time").get();
        for operand in [
            Operand::Number(JsonNumber::from(4)),
            Operand::Boolean(true),
            Operand::Text("4".to_owned()),
            Operand::DateTime(instant),
            Operand::Date(date),
            Operand::Time(time),
        ] {
            let stored = member_comparison(&operand).stored;
            assert!(matches!(stored, SimpleExpr::Keyword(_)), "{operand:?}: {stored:?}");
        }
    }

    #[test]
    fn the_datatype_declaring_a_member_is_spliced() {
        let datatype = member_datatype();
        assert!(matches!(datatype, SimpleExpr::Keyword(_)), "{datatype:?}");
    }

    #[test]
    fn the_member_array_of_every_instance_row_is_spliced() {
        for row in InstanceRow::one_of_each() {
            let array = member_array(&row.value(ValueColumn::Field(ValueField::Object)));
            assert!(matches!(array, SimpleExpr::Keyword(_)), "{row:?}: {array:?}");
        }
    }
}
