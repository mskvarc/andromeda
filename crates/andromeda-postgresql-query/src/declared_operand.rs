//! Lifting a declared number or Boolean read out of JSONB into the domain
//! clause 4.9 compares it in.
//!
//! A JSON string declared as an XSD number is a number and one declared as
//! `xsd:boolean` a Boolean, so a number operand reads a JSON number or such a
//! string, a Boolean operand a JSON boolean or such a string, and a String
//! operand only a JSON string its datatype gives no other data type.
//! `datatype` is the expanded datatype IRI the value is declared as, `NULL`
//! when it declares none.
//!
//! A declared value is committed in its served spelling, which the
//! `numeric` and `boolean` input functions read. The casts are still guarded by
//! `pg_input_is_valid`, so a member that does not read declines to match that
//! one row rather than failing the statement. `NaN` is unordered against every
//! operand, while PostgreSQL orders it above every `numeric`, so the number
//! reading leaves it out: it then fails `==` and every ordering, and the total
//! negation `!=` compiles to holds for it.
//!
//! Each reading is a `CASE` that binds no value of its own. It is rendered
//! once where it is built ([`spliced_case`]) when its inputs bind no value
//! either, and stays a `CASE` when one does. A page reads one in every probe of
//! a structured value and every read of a term's candidates, each over columns
//! and inline literals that bind none.

use crate::temporal_operand::declares_time_value;
use andromeda_ngsi_ld_lexicon::datatype::{
    declared_value::{BOOLEAN_DATATYPE, NUMERIC_DATATYPES},
    recognised::recognised_datatypes,
};
use andromeda_postgresql_seaquery::{
    cast::cast_compound,
    datetime::pg_input_is_valid,
    json_type::{JsonType, jsonb_type_is, jsonb_whole_text},
    literal::text_literal,
    operator::negate_total,
    pg_type::PostgresType,
    spliced_case::spliced_case,
};
use sea_query::{CaseStatement, ExprTrait, Func, SimpleExpr};

/// The datatype that decides the data type of a value whose own datatype is
/// `own` beside the `valueType` `value_type`: `own` when the broker recognises
/// it, else `value_type`, else `own` (ETSI GS CIM 009 v1.9.1 clause 4.5.2,
/// RDF 1.1 Concepts section 3.3). Either may be `NULL`.
#[must_use]
pub fn deciding_datatype(own: SimpleExpr, value_type: SimpleExpr) -> SimpleExpr {
    let recognised = recognised_datatypes().map(|iri| text_literal(iri.as_str()));
    // clone: the test and each arm read the one datatype
    let own_when_recognised = spliced_case(CaseStatement::new().case(own.clone().is_in(recognised), own.clone()));
    Func::coalesce([own_when_recognised, value_type, own]).into()
}

/// Whether `datatype` names an XSD numeric datatype; `NULL` when `datatype` is
/// `NULL`.
#[must_use]
pub fn declares_number(datatype: SimpleExpr) -> SimpleExpr {
    datatype.is_in(NUMERIC_DATATYPES.map(|iri| text_literal(iri.as_str())))
}

/// Whether `datatype` names `xsd:boolean`; `NULL` when `datatype` is `NULL`.
#[must_use]
pub fn declares_boolean(datatype: SimpleExpr) -> SimpleExpr {
    datatype.eq(text_literal(BOOLEAN_DATATYPE.as_str()))
}

/// Whether `datatype` gives a JSON string a data type other than String: a
/// time value, a number or a Boolean. `NULL` when `datatype` is `NULL`.
#[must_use]
pub fn declares_other_data_type(datatype: SimpleExpr) -> SimpleExpr {
    // clone: each test reads the one datatype
    declares_time_value(datatype.clone())
        .or(declares_number(datatype.clone()))
        .or(declares_boolean(datatype))
}

/// `stored` read as a `numeric`: a JSON number, or a JSON string declared as
/// an XSD number other than `NaN`; `NULL` otherwise.
#[must_use]
pub fn number_reading(stored: SimpleExpr, datatype: SimpleExpr) -> SimpleExpr {
    let text = jsonb_whole_text(stored.clone()); // clone: the tests and the cast read one value
    let declared = jsonb_type_is(stored.clone(), JsonType::String)
        .and(declares_number(datatype))
        .and(text.clone().ne(text_literal("NaN")))
        .and(pg_input_is_valid(text.clone(), PostgresType::Numeric));
    spliced_case(
        CaseStatement::new()
            .case(jsonb_type_is(stored, JsonType::Number), cast_compound(text.clone(), PostgresType::Numeric))
            .case(declared, cast_compound(text, PostgresType::Numeric)),
    )
}

/// `stored` read as the `numeric` it orders as: a JSON number, or a JSON string
/// declared as an XSD number, `NaN` included; `NULL` otherwise.
///
/// An ordering ranks every number of clause 4.23.2 as a Number, and
/// PostgreSQL orders `NaN` above every other `numeric`, so the order reads it
/// as the comparisons do not.
#[must_use]
pub fn number_order_reading(stored: SimpleExpr, datatype: SimpleExpr) -> SimpleExpr {
    let text = jsonb_whole_text(stored.clone()); // clone: the tests and the cast read one value
    let declared = jsonb_type_is(stored.clone(), JsonType::String)
        .and(declares_number(datatype))
        .and(pg_input_is_valid(text.clone(), PostgresType::Numeric));
    spliced_case(
        CaseStatement::new()
            .case(jsonb_type_is(stored, JsonType::Number), cast_compound(text.clone(), PostgresType::Numeric))
            .case(declared, cast_compound(text, PostgresType::Numeric)),
    )
}

/// `stored` read as a `boolean`: a JSON boolean, or a JSON string declared as
/// `xsd:boolean`; `NULL` otherwise.
#[must_use]
pub fn boolean_reading(stored: SimpleExpr, datatype: SimpleExpr) -> SimpleExpr {
    let text = jsonb_whole_text(stored.clone()); // clone: the tests and the cast read one value
    let declared = jsonb_type_is(stored.clone(), JsonType::String)
        .and(declares_boolean(datatype))
        .and(pg_input_is_valid(text.clone(), PostgresType::Boolean));
    spliced_case(
        CaseStatement::new()
            .case(jsonb_type_is(stored, JsonType::Boolean), cast_compound(text.clone(), PostgresType::Boolean))
            .case(declared, cast_compound(text, PostgresType::Boolean)),
    )
}

/// `stored` read as text: a JSON string its datatype gives no other data type;
/// `NULL` otherwise.
#[must_use]
pub fn string_reading(stored: SimpleExpr, datatype: SimpleExpr) -> SimpleExpr {
    let string = jsonb_type_is(stored.clone(), JsonType::String).and(negate_total(declares_other_data_type(datatype))); // clone: the guard reads the value the cast then reads
    spliced_case(CaseStatement::new().case(string, cast_compound(jsonb_whole_text(stored), PostgresType::Text)))
}

#[cfg(test)]
mod tests {
    use crate::declared_operand::{boolean_reading, deciding_datatype, number_order_reading, number_reading, string_reading};
    use andromeda_ngsi_ld_vocabulary::keyword;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, literal::text_literal, pg_operator::PgBinaryOperator};
    use sea_query::{Alias, Expr, Func, Query, SelectStatement, SimpleExpr};

    fn stored() -> SimpleExpr {
        Expr::col(Alias::new("stored"))
    }

    fn datatype() -> SimpleExpr {
        Expr::col(Alias::new("datatype"))
    }

    /// A member of a structured value read the way a probe reads one: its
    /// `@value`, or the member itself.
    fn member() -> SimpleExpr {
        Func::coalesce([stored().json_get(text_literal(keyword::VALUE)), stored()]).into()
    }

    /// The datatype a probe reads a member under: the member's own `@type`
    /// when the broker recognises it, else the `valueType`.
    fn member_datatype() -> SimpleExpr {
        deciding_datatype(stored().json_get_text(text_literal(keyword::TYPE)), datatype())
    }

    fn render(expr: SimpleExpr) -> SelectStatement {
        Query::select().expr(expr).to_owned()
    }

    fn every_reading(stored: impl Fn() -> SimpleExpr, datatype: impl Fn() -> SimpleExpr) -> [SimpleExpr; 4] {
        [
            number_reading(stored(), datatype()),
            number_order_reading(stored(), datatype()),
            boolean_reading(stored(), datatype()),
            string_reading(stored(), datatype()),
        ]
    }

    #[test]
    fn every_reading_over_columns_and_inline_literals_is_spliced() {
        for reading in every_reading(stored, datatype).into_iter().chain(every_reading(member, member_datatype)) {
            assert!(matches!(reading, SimpleExpr::Keyword(_)), "{reading:?}");
        }
    }

    #[test]
    fn every_reading_over_a_bound_datatype_stays_a_case() {
        for reading in every_reading(stored, || Expr::val("https://example.org/datatype")) {
            assert!(matches!(reading, SimpleExpr::Case(_)), "{reading:?}");
        }
    }

    #[test]
    fn a_number_reading_takes_a_json_number_or_a_string_declared_as_one() {
        assert_statement_snapshot!(
            "declared-operand-a-number-reading-takes-a-json-number-or-a-string-declared-as-one",
            render(number_reading(stored(), datatype()))
        );
    }

    #[test]
    fn a_boolean_reading_takes_a_json_boolean_or_a_string_declared_as_one() {
        assert_statement_snapshot!(
            "declared-operand-a-boolean-reading-takes-a-json-boolean-or-a-string-declared-as-one",
            render(boolean_reading(stored(), datatype()))
        );
    }

    #[test]
    fn a_string_reading_leaves_out_every_string_declared_as_another_data_type() {
        assert_statement_snapshot!(
            "declared-operand-a-string-reading-leaves-out-every-string-declared-as-another-data-type",
            render(string_reading(stored(), datatype()))
        );
    }
}
