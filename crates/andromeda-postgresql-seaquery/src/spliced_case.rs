//! A value-free `CASE` rendered once and spliced, as its text, into every
//! statement that reads it.
//!
//! sea-query renders each `WHERE`, `ON` and `WHEN` by cloning the condition it
//! holds, so a subtree under several of them is cloned once per level each
//! time its statement renders, and a statement holding one subtree at several
//! places builds, clones and drops it at each. The `CASE` a declared JSON value
//! is read through is the largest such subtree a keyed page holds, read at
//! several places, each under several such levels.
//!
//! A `CASE` renders as one operand, wrapped in its own parentheses, and one
//! that binds no value renders to the same text wherever it stands, since no
//! marker in it is numbered by the values around it. Rendered once, it is
//! spliced as a keyword node, which sea-query writes verbatim and, as it does
//! a `CASE`, never parenthesises as an operand, so a statement reading the
//! splice renders byte for byte as it renders the `CASE` itself. A `CASE` that
//! binds a value, or places a slot numbered where it stands
//! ([`crate::statement_slot`]), stays the `CASE`, its markers numbered by the
//! statement it stands in.

use crate::statement_slot::{Slot, SlotNumbering};
use derive_more::Display;
use sea_query::{CaseStatement, DynIden, Keyword, PostgresQueryBuilder, QueryBuilder, SimpleExpr, SqlWriter, Value};
use std::fmt::{self, Write};

/// `case`, rendered once and spliced as its text when it binds no value; the
/// `CASE` itself when it does.
///
/// Meant for a `CASE` over columns and literals, such as the reading of a
/// declared value. One that binds a value is rendered for nothing and handed
/// back whole.
#[must_use]
pub fn spliced_case(case: CaseStatement) -> SimpleExpr {
    let case: SimpleExpr = case.into();
    let mut text = ValueFreeText::Writing(String::new());
    PostgresQueryBuilder.prepare_expr(&case, &mut text);
    match text {
        ValueFreeText::Writing(text) => SimpleExpr::Keyword(Keyword::Custom(DynIden::from(text))),
        ValueFreeText::Binding => case,
    }
}

/// The text of an expression rendered on its own, as long as it binds no
/// value.
#[derive(Display)]
enum ValueFreeText {
    /// The text written so far, no value bound yet.
    #[display("{_0}")]
    Writing(String),
    /// The expression bound a value, so its text depends on the statement it
    /// stands in and nothing more is kept.
    #[display("")]
    Binding,
}

impl Write for ValueFreeText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if Slot::of_marker(text).is_some_and(|slot| slot.numbering() == SlotNumbering::InPlace) {
            *self = ValueFreeText::Binding;
        }
        match self {
            ValueFreeText::Writing(written) => written.write_str(text),
            ValueFreeText::Binding => Ok(()),
        }
    }

    fn write_char(&mut self, character: char) -> fmt::Result {
        match self {
            ValueFreeText::Writing(written) => written.write_char(character),
            ValueFreeText::Binding => Ok(()),
        }
    }
}

impl SqlWriter for ValueFreeText {
    fn push_param<T: QueryBuilder>(&mut self, _value: Value, _builder: &T) {
        *self = ValueFreeText::Binding;
    }

    fn as_writer(&mut self) -> &mut dyn Write {
        self
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        assert_statement_snapshot,
        boolean_test::boolean_test,
        cast::{cast, cast_compound},
        collation::{PostgresCollation, collate},
        literal::{text_literal, true_literal},
        pg_operator::PgBinaryOperator,
        pg_type::PostgresType,
        spliced_case::spliced_case,
        statement::rendering::Rendered,
        statement_slot::{Slot, SlotNumbering},
    };
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, CaseStatement, Expr, ExprTrait, Func, JoinType, Order, Query, SelectStatement, SimpleExpr};

    /// `CASE WHEN "kind" IN (1, 7) THEN "value_type_key" END`, over columns and
    /// literals alone.
    fn value_free() -> CaseStatement {
        CaseStatement::new().case(
            Expr::col(Alias::new("kind")).is_in([Expr::cust("1"), Expr::cust("7")]),
            Expr::col(Alias::new("value_type_key")),
        )
    }

    /// `CASE WHEN "name" = $1 THEN "value" END`, binding the name.
    fn binding() -> CaseStatement {
        CaseStatement::new().case(Expr::col(Alias::new("name")).eq("speed"), Expr::col(Alias::new("value")))
    }

    /// `reading` selected; cast, both as an operand the builder sees and as a
    /// compound one; collated; a function argument; either operand of `||`;
    /// the `WHEN`, the result and the `ELSE` of a nested `CASE`; compared on
    /// either side in a `JOIN ... ON` and a `WHERE`; the operand of `IN` and a
    /// member of its list; an `ORDER BY` key; and, under the `WHERE` of an
    /// `EXISTS` subquery, a conjunct beside another, a negated comparison, the
    /// operand of `IS TRUE` and a comparison inside a [`boolean_test`].
    fn read_everywhere(reading: impl Fn() -> SimpleExpr) -> SelectStatement {
        let nested = CaseStatement::new().case(reading().is_not_null(), reading()).finally(reading());
        let inner = Query::select()
            .expr(Expr::cust("1"))
            .from(Alias::new("rows"))
            .and_where(reading().eq(Expr::col(Alias::new("key"))).and(reading().is_not_null()))
            .and_where(reading().eq("urn:a").not())
            .and_where(reading().is(true_literal()))
            .and_where(boolean_test(Expr::col(Alias::new("key")).eq(reading())))
            .take();
        Query::select()
            .expr(reading())
            .expr(cast(reading(), PostgresType::Text))
            .expr(cast_compound(reading(), PostgresType::Text))
            .expr(collate(reading(), &PostgresCollation::byte_order()))
            .expr(Func::coalesce([reading(), Expr::col(Alias::new("fallback"))]))
            .expr(reading().concat_text(text_literal("Z")))
            .expr(text_literal("T").concat_text(reading()))
            .expr(nested)
            .from(Alias::new("rows"))
            .join(
                JoinType::InnerJoin,
                Alias::new("names"),
                Expr::col((Alias::new("names"), Alias::new("key"))).eq(reading()),
            )
            .and_where(Expr::col(Alias::new("key")).eq(reading()))
            .and_where(reading().is_in([text_literal("a"), text_literal("b")]))
            .and_where(Expr::col(Alias::new("key")).is_in([reading(), Expr::col(Alias::new("fallback"))]))
            .and_where(Expr::exists(inner))
            .order_by_expr(reading(), Order::Asc)
            .take()
    }

    #[test]
    fn a_value_free_case_spliced_renders_as_the_case_itself_wherever_it_stands() {
        let spliced = spliced_case(value_free());
        assert!(matches!(spliced, SimpleExpr::Keyword(_)), "{spliced:?}");
        assert_eq!(
            read_everywhere(|| spliced.clone()).rendered().into_sql_and_values(),
            read_everywhere(|| value_free().into()).rendered().into_sql_and_values()
        );
    }

    #[test]
    fn a_case_binding_a_value_stays_the_case() {
        let kept = spliced_case(binding());
        assert_eq!(kept, binding().into());
        assert_eq!(
            read_everywhere(|| kept.clone()).rendered().into_sql_and_values(),
            read_everywhere(|| binding().into()).rendered().into_sql_and_values()
        );
    }

    #[test]
    fn a_case_placing_a_slot_stays_the_case() {
        let slotted = || {
            CaseStatement::new().case(
                Expr::col(Alias::new("name")).eq(Slot::new(0, SlotNumbering::InPlace).expr()),
                Expr::col(Alias::new("value")),
            )
        };
        assert_eq!(spliced_case(slotted()), slotted().into());
    }

    #[test]
    fn a_spliced_case_is_written_into_the_statement_as_its_text() {
        let spliced = spliced_case(value_free());
        assert_statement_snapshot!(
            "spliced-case-a-spliced-case-is-written-into-the-statement-as-its-text",
            read_everywhere(|| spliced.clone())
        );
    }
}
