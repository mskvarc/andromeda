//! A filter as the value a walk stores beside each row it visits, rather
//! than a condition the walk drops rows by, and the conjuncts of the filter
//! that read no column, which the walk tests once.
//!
//! Every `EXISTS` the filter's boolean connectives (`AND`, `OR`, `NOT`) join
//! is projected as a scalar subquery of its first row tested for NULL, `NOT
//! EXISTS` as that row missing. A projected `EXISTS` is planned with a hashed
//! alternative, which the planner picks for the many rows it expects and
//! which hashes the whole subquery before the first row: about 3 ms over
//! 5 000 rows of a walk testing one correlated `EXISTS`. A scalar subquery
//! has no hashed form, so each row runs it and stops at its first row, as
//! the semi-join of a filtered walk does. An `EXISTS` inside a subquery is a
//! semi-join or an anti-join of that subquery and stays as it stands.
//!
//! A conjunct that reads no column holds for every row or for none. In the
//! walk's `WHERE` PostgreSQL tests it once, before the walk visits anything,
//! so a filter no row can pass leaves the walk empty without visiting a row.

use crate::{
    literal::{false_literal, int_literal, true_literal},
    scalar_subquery::scalar_subquery,
};
use sea_query::{BinOper, Condition, ExprTrait, Keyword, SimpleExpr, SubQueryOper, SubQueryStatement, UnOper};

/// A filter split by what each of its conjuncts reads.
#[derive(Debug)]
pub struct BooleanProjection {
    /// The conjuncts that read the row, as the one value it projects, true
    /// where the row passes them; `TRUE` when every conjunct reads no
    /// column.
    pub projected: SimpleExpr,
    /// The conjuncts that read no column: literals and bound values alone.
    pub constant: Vec<SimpleExpr>,
}

impl BooleanProjection {
    /// The projection of `filter`.
    #[must_use]
    pub fn of(filter: Condition) -> BooleanProjection {
        if filter.is_empty() {
            return BooleanProjection {
                projected: true_literal(),
                constant: Vec::new(),
            };
        }
        let mut conjuncts = Vec::new();
        conjoined(SimpleExpr::from(filter), &mut conjuncts);
        let (constant, varying): (Vec<SimpleExpr>, Vec<SimpleExpr>) = conjuncts.into_iter().partition(reads_no_column);
        let projected = varying.into_iter().map(project).reduce(ExprTrait::and).unwrap_or_else(true_literal);
        BooleanProjection { projected, constant }
    }
}

/// The conjuncts of `term` at its top level, nested conjunctions flattened,
/// appended to `conjuncts`.
fn conjoined(term: SimpleExpr, conjuncts: &mut Vec<SimpleExpr>) {
    match term {
        SimpleExpr::Binary(left, BinOper::And, right) => {
            conjoined(*left, conjuncts);
            conjoined(*right, conjuncts);
        }
        SimpleExpr::Column(_)
        | SimpleExpr::Tuple(_)
        | SimpleExpr::Unary(..)
        | SimpleExpr::FunctionCall(_)
        | SimpleExpr::Binary(..)
        | SimpleExpr::SubQuery(..)
        | SimpleExpr::Value(_)
        | SimpleExpr::Values(_)
        | SimpleExpr::Custom(_)
        | SimpleExpr::CustomWithExpr(..)
        | SimpleExpr::Keyword(_)
        | SimpleExpr::AsEnum(..)
        | SimpleExpr::Case(_)
        | SimpleExpr::Constant(_)
        | SimpleExpr::TypeName(_) => conjuncts.push(term),
        // sea-query's expression enum is non-exhaustive; a variant added
        // upstream is no conjunction, so it is a conjunct of its own.
        unforeseen => conjuncts.push(unforeseen),
    }
}

/// Whether `term` reads no column and runs no subquery, function or text
/// whose reads are unknown: bound values, constants and the inline `TRUE`
/// and `FALSE`, under operators alone.
fn reads_no_column(term: &SimpleExpr) -> bool {
    match term {
        SimpleExpr::Value(_) | SimpleExpr::Values(_) | SimpleExpr::Constant(_) | SimpleExpr::TypeName(_) | SimpleExpr::Keyword(Keyword::Null) => true,
        SimpleExpr::Binary(left, _, right) => reads_no_column(left) && reads_no_column(right),
        SimpleExpr::Unary(_, operand) | SimpleExpr::AsEnum(_, operand) => reads_no_column(operand),
        SimpleExpr::Tuple(items) => items.iter().all(reads_no_column),
        SimpleExpr::Custom(_) => *term == false_literal() || *term == true_literal(),
        SimpleExpr::Column(_)
        | SimpleExpr::FunctionCall(_)
        | SimpleExpr::SubQuery(..)
        | SimpleExpr::CustomWithExpr(..)
        | SimpleExpr::Keyword(_)
        | SimpleExpr::Case(_) => false,
        // sea-query's expression enum is non-exhaustive; what a variant added
        // upstream reads is unknown, so it is tested on each row.
        _unforeseen => false,
    }
}

/// `term` with every `EXISTS` its boolean connectives join projected as its
/// first row tested for NULL; a subquery's own `EXISTS` stays as it stands.
/// It has the truth value `term` has for every row.
fn project(term: SimpleExpr) -> SimpleExpr {
    match term {
        SimpleExpr::Binary(left, BinOper::And, right) => project(*left).and(project(*right)),
        SimpleExpr::Binary(left, BinOper::Or, right) => project(*left).or(project(*right)),
        SimpleExpr::SubQuery(Some(SubQueryOper::Exists), statement) => first_row(*statement, FirstRow::Found),
        SimpleExpr::Unary(UnOper::Not, operand) => negated(*operand),
        SimpleExpr::Column(_)
        | SimpleExpr::Tuple(_)
        | SimpleExpr::Unary(..)
        | SimpleExpr::FunctionCall(_)
        | SimpleExpr::Binary(..)
        | SimpleExpr::SubQuery(..)
        | SimpleExpr::Value(_)
        | SimpleExpr::Values(_)
        | SimpleExpr::Custom(_)
        | SimpleExpr::CustomWithExpr(..)
        | SimpleExpr::Keyword(_)
        | SimpleExpr::AsEnum(..)
        | SimpleExpr::Case(_)
        | SimpleExpr::Constant(_)
        | SimpleExpr::TypeName(_) => term,
        // sea-query's expression enum is non-exhaustive; a variant added
        // upstream is neither a connective nor an `EXISTS`, so it stays.
        unforeseen => unforeseen,
    }
}

/// `NOT <operand>` with `operand` projected: a negated `EXISTS` as its first
/// row missing, anything else under the negation.
fn negated(operand: SimpleExpr) -> SimpleExpr {
    match operand {
        SimpleExpr::SubQuery(Some(SubQueryOper::Exists), statement) => first_row(*statement, FirstRow::Missing),
        SimpleExpr::Column(_)
        | SimpleExpr::Tuple(_)
        | SimpleExpr::Unary(..)
        | SimpleExpr::FunctionCall(_)
        | SimpleExpr::Binary(..)
        | SimpleExpr::SubQuery(..)
        | SimpleExpr::Value(_)
        | SimpleExpr::Values(_)
        | SimpleExpr::Custom(_)
        | SimpleExpr::CustomWithExpr(..)
        | SimpleExpr::Keyword(_)
        | SimpleExpr::AsEnum(..)
        | SimpleExpr::Case(_)
        | SimpleExpr::Constant(_)
        | SimpleExpr::TypeName(_) => project(operand).not(),
        // sea-query's expression enum is non-exhaustive; a variant added
        // upstream is projected as any other operand is.
        unforeseen => project(unforeseen).not(),
    }
}

/// What a projected `EXISTS` asks of its subquery's first row.
#[derive(Debug, Clone, Copy)]
enum FirstRow {
    /// The row is there: `EXISTS`.
    Found,
    /// No row is there: `NOT EXISTS`.
    Missing,
}

/// `(SELECT 1 FROM ... LIMIT 1) IS NOT NULL` for a found row, `IS NULL` for
/// a missing one: whether `statement` yields a row, read from its first row
/// alone. A statement that is no `SELECT` stays an `EXISTS`.
fn first_row(statement: SubQueryStatement, asked: FirstRow) -> SimpleExpr {
    match statement {
        SubQueryStatement::SelectStatement(mut select) => {
            select.clear_selects().expr(int_literal(1)).limit(1);
            let row = scalar_subquery(select);
            match asked {
                FirstRow::Found => row.is_not_null(),
                FirstRow::Missing => row.is_null(),
            }
        }
        other @ (SubQueryStatement::InsertStatement(_)
        | SubQueryStatement::UpdateStatement(_)
        | SubQueryStatement::DeleteStatement(_)
        | SubQueryStatement::WithStatement(_)) => {
            let exists = SimpleExpr::SubQuery(Some(SubQueryOper::Exists), Box::new(other));
            match asked {
                FirstRow::Found => exists,
                FirstRow::Missing => exists.not(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        boolean_projection::BooleanProjection,
        literal::{false_literal, int_literal},
    };
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Condition, Expr, ExprTrait, PostgresQueryBuilder, Query, SelectStatement, SimpleExpr};

    /// `SELECT <marker> FROM <table> WHERE "owner" = "e"."id"`.
    fn probe(table: &str, marker: i32) -> SelectStatement {
        Query::select()
            .expr(Expr::val(marker))
            .from(Alias::new(table))
            .and_where(Expr::col(Alias::new("owner")).equals((Alias::new("e"), Alias::new("id"))))
            .take()
    }

    /// `expr` rendered as the one column of a `SELECT`.
    fn rendered(expr: SimpleExpr) -> String {
        Query::select().expr(expr).to_string(PostgresQueryBuilder)
    }

    /// The value a row projects for `filter`, rendered.
    fn projected(filter: Condition) -> String {
        let projection = BooleanProjection::of(filter);
        assert!(projection.constant.is_empty(), "{:?}", projection.constant);
        rendered(projection.projected)
    }

    #[test]
    fn a_top_level_exists_is_projected_as_its_first_row_tested_for_null() {
        let sql = projected(Condition::all().add(Expr::exists(probe("tags", 7))));
        assert_eq!(sql, r#"SELECT (SELECT 1 FROM "tags" WHERE "owner" = "e"."id" LIMIT 1) IS NOT NULL"#);
    }

    /// Every conjunct is projected, those of a nested conjunction included,
    /// and a term that is no `EXISTS` keeps its place between them.
    #[test]
    fn every_conjoined_exists_is_projected_and_every_other_term_kept() {
        let nested = Condition::all()
            .add(Expr::col(Alias::new("id")).like("urn:%"))
            .add(Expr::exists(probe("notes", 1)));
        let filter = Condition::all().add(Expr::exists(probe("tags", 7))).add(nested);
        assert_eq!(
            projected(filter),
            concat!(
                r#"SELECT (SELECT 1 FROM "tags" WHERE "owner" = "e"."id" LIMIT 1) IS NOT NULL"#,
                r#" AND "id" LIKE 'urn:%' AND (SELECT 1 FROM "notes" WHERE "owner" = "e"."id" LIMIT 1) IS NOT NULL"#
            )
        );
    }

    #[test]
    fn both_exists_of_a_disjunction_are_projected() {
        let either = Condition::any().add(Expr::exists(probe("boxes", 1))).add(Expr::exists(probe("queued", 1)));
        assert_eq!(
            projected(Condition::all().add(either)),
            concat!(
                r#"SELECT (SELECT 1 FROM "boxes" WHERE "owner" = "e"."id" LIMIT 1) IS NOT NULL"#,
                r#" OR (SELECT 1 FROM "queued" WHERE "owner" = "e"."id" LIMIT 1) IS NOT NULL"#
            )
        );
    }

    #[test]
    fn an_exists_beside_a_column_comparison_is_projected() {
        let either = Condition::any()
            .add(Expr::exists(probe("tags", 7)))
            .add(Expr::col(Alias::new("id")).eq(int_literal(3)));
        assert_eq!(
            projected(Condition::all().add(either)),
            r#"SELECT (SELECT 1 FROM "tags" WHERE "owner" = "e"."id" LIMIT 1) IS NOT NULL OR "id" = (3)"#
        );
    }

    #[test]
    fn a_not_exists_is_projected_as_its_first_row_missing() {
        let sql = projected(Condition::all().add(Expr::not_exists(probe("notes", 1))));
        assert_eq!(sql, r#"SELECT (SELECT 1 FROM "notes" WHERE "owner" = "e"."id" LIMIT 1) IS NULL"#);
    }

    /// A negated conjunction is projected under its negation.
    #[test]
    fn the_exists_under_a_negated_conjunction_is_projected_under_the_negation() {
        let neither = Condition::all()
            .add(Expr::exists(probe("notes", 1)))
            .add(Expr::col(Alias::new("id")).eq(int_literal(3)))
            .not();
        assert_eq!(
            projected(Condition::all().add(neither)),
            r#"SELECT NOT ((SELECT 1 FROM "notes" WHERE "owner" = "e"."id" LIMIT 1) IS NOT NULL AND "id" = (3))"#
        );
    }

    /// An `EXISTS` inside a subquery is a semi-join of that subquery, so
    /// only the outer `EXISTS` is projected.
    #[test]
    fn an_exists_inside_a_subquery_stays_as_it_stands() {
        let mut outer = probe("tags", 7);
        outer.and_where(Expr::not_exists(probe("later_tags", 7)));
        let sql = projected(Condition::all().add(Expr::exists(outer)));
        assert_eq!(
            sql,
            concat!(
                r#"SELECT (SELECT 1 FROM "tags" WHERE "owner" = "e"."id" AND (NOT EXISTS(SELECT 7 FROM "later_tags""#,
                r#" WHERE "owner" = "e"."id")) LIMIT 1) IS NOT NULL"#
            )
        );
    }

    /// `FALSE` and a test of bound values alone read no column, so they leave
    /// the projected value for the walk to test once.
    #[test]
    fn a_conjunct_reading_no_column_is_split_off() {
        let filter = Condition::all()
            .add(Expr::exists(probe("tags", 7)))
            .add(false_literal())
            .add(Expr::val(4).lt(Expr::val(9)));
        let projection = BooleanProjection::of(filter);
        assert_eq!(
            rendered(projection.projected),
            r#"SELECT (SELECT 1 FROM "tags" WHERE "owner" = "e"."id" LIMIT 1) IS NOT NULL"#
        );
        let constant: Vec<String> = projection.constant.into_iter().map(rendered).collect();
        assert_eq!(constant, ["SELECT FALSE", "SELECT 4 < 9"]);
    }

    /// A filter with no term, or none that reads a column, admits every row.
    #[test]
    fn a_filter_reading_no_column_admits_every_row() {
        assert_eq!(projected(Condition::all()), "SELECT TRUE");
        let projection = BooleanProjection::of(Condition::all().add(false_literal()));
        assert_eq!(rendered(projection.projected), "SELECT TRUE");
        assert_eq!(projection.constant.len(), 1);
    }
}
