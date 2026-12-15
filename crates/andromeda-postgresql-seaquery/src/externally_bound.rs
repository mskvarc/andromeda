//! A statement rendered on every run, together with the values the run is
//! supplied.
//!
//! A statement whose text depends on more than a fixed shape (how many rows a
//! `VALUES` list holds, which optional parts a write carries) is rendered
//! anew each time it runs. It still names by their slots the values it is
//! supplied ([`StatementArguments`]): one sea-query has no form for (an array
//! of a composite type) has no other way into the statement, and one that
//! binds straight from the column it was staged in is never copied into the
//! tree. A statement whose text depends on its shape alone is rendered once
//! per shape instead ([`crate::statement_shapes`]).

#[cfg(any(test, feature = "test-support"))]
use crate::{rendered_text::Binding, statement_snapshot::inlined};
use crate::{statement::rendering::Rendered, statement_arguments::StatementArguments};
use sqlx::{
    AssertSqlSafe,
    FromRow,
    Postgres,
    postgres::{PgArguments, PgRow},
    query::{Query, QueryAs, QueryScalar},
};
use sqlx_core::{query::query_with_result, query_as::query_as_with_result, query_scalar::query_scalar_with_result};

/// A statement together with the values its slots name.
pub struct ExternallyBound<'value, S> {
    /// The statement, each supplied value placed as its slot.
    statement: S,
    /// The values the slots name.
    arguments: StatementArguments<'value>,
}

impl<'value, S: Rendered> ExternallyBound<'value, S> {
    /// `statement`, whose slots name `arguments`.
    pub const fn new(statement: S, arguments: StatementArguments<'value>) -> ExternallyBound<'value, S> {
        ExternallyBound { statement, arguments }
    }

    /// The finished text of the statement, and the sea-query value each of
    /// its markers binds as, `None` for a value sea-query has no form for.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn spelled(&self) -> (String, Vec<Option<sea_query::Value>>) {
        match self.statement.rendered().finished() {
            Ok(rendered) => {
                let values = rendered
                    .bindings
                    .into_iter()
                    .map(|binding| match binding {
                        Binding::Value(value) => Some(value),
                        Binding::Slot(slot) | Binding::LastSlot(slot) => self.arguments.spelled(slot),
                    })
                    .collect();
                (rendered.sql, values)
            }
            Err(unnumbered) => (unnumbered.to_string(), Vec::new()),
        }
    }

    /// The statement's text with every value written inline, as sea-query's
    /// own inline rendering writes it, each supplied value in place of its
    /// slot; a value in an encoding of its own stays the marker it stands as
    /// in the expression tree.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn inline_text(&self) -> String {
        let rendered = self.statement.rendered();
        let values = rendered
            .bindings
            .into_iter()
            .map(|binding| match binding {
                Binding::Value(value) => Some(value),
                Binding::Slot(slot) | Binding::LastSlot(slot) => self.arguments.spelled(slot),
            })
            .collect::<Vec<_>>();
        inlined(&rendered.sql, &values)
    }

    /// The driver query running the statement.
    ///
    /// A value that cannot be encoded fails the query when it runs.
    pub fn into_query(mut self) -> Query<'static, Postgres, PgArguments> {
        let (sql, arguments) = self.statement.rendered().bound(&mut self.arguments);
        query_with_result(AssertSqlSafe(sql), arguments)
    }

    /// The driver query running the statement, each row read as an `O`.
    pub fn into_query_as<O>(mut self) -> QueryAs<'static, Postgres, O, PgArguments>
    where
        O: for<'row> FromRow<'row, PgRow>,
    {
        let (sql, arguments) = self.statement.rendered().bound(&mut self.arguments);
        query_as_with_result(AssertSqlSafe(sql), arguments)
    }

    /// The driver query running the statement, the first column of each row
    /// read as an `O`.
    pub fn into_query_scalar<O>(mut self) -> QueryScalar<'static, Postgres, O, PgArguments>
    where
        (O,): for<'row> FromRow<'row, PgRow>,
    {
        let (sql, arguments) = self.statement.rendered().bound(&mut self.arguments);
        query_scalar_with_result(AssertSqlSafe(sql), arguments)
    }
}

#[cfg(test)]
mod tests {
    use crate::{externally_bound::ExternallyBound, statement_arguments::StatementArguments};
    use sea_query::{Alias, Expr, ExprTrait, PostgresQueryBuilder, Query, SelectStatement, SimpleExpr};
    use sqlx::Execute;

    #[test]
    fn external_markers_are_numbered_after_the_statements_own_values() {
        let mut supplied = StatementArguments::default();
        let records = supplied.external(vec![1_i64, 2]);
        let statement = Query::select()
            .expr(records.expr())
            .from(Alias::new("t"))
            .and_where(Expr::col(Alias::new("id")).eq("a"))
            .to_owned();
        let mut query = ExternallyBound::new(statement, supplied).into_query();
        let bound = query
            .take_arguments()
            .expect("bindable arguments")
            .map(|arguments| sqlx::Arguments::len(&arguments));
        pretty_assertions::assert_eq!(query.sql().as_str(), r#"SELECT $2 FROM "t" WHERE "id" = $1"#);
        pretty_assertions::assert_eq!(bound, Some(2));
    }

    /// The server decodes every value it is sent, so an argument the statement
    /// does not place is not sent, and the ones after it take the numbers
    /// next in line.
    #[test]
    fn an_external_argument_the_statement_does_not_place_is_not_bound() {
        let mut supplied = StatementArguments::default();
        supplied.external(vec![1_i64, 2]);
        let placed = supplied.external(vec![3_i64]);
        let statement = Query::select()
            .expr(placed.expr())
            .from(Alias::new("t"))
            .and_where(Expr::col(Alias::new("id")).eq("a"))
            .to_owned();
        let mut query = ExternallyBound::new(statement, supplied).into_query();
        let bound = query
            .take_arguments()
            .expect("bindable arguments")
            .map(|arguments| sqlx::Arguments::len(&arguments));
        pretty_assertions::assert_eq!(query.sql().as_str(), r#"SELECT $2 FROM "t" WHERE "id" = $1"#);
        pretty_assertions::assert_eq!(bound, Some(2));
    }

    #[test]
    fn a_value_placed_in_the_text_is_numbered_where_it_stands() {
        let mut supplied = StatementArguments::default();
        let records = supplied.external(vec![1_i64, 2]);
        let identifier = supplied.value("a");
        let statement = Query::select()
            .expr(records.expr())
            .from(Alias::new("t"))
            .and_where(Expr::col(Alias::new("id")).eq(identifier.expr()))
            .and_where(Expr::col(Alias::new("k")).eq(7))
            .to_owned();
        let query = ExternallyBound::new(statement, supplied).into_query();
        pretty_assertions::assert_eq!(query.sql().as_str(), r#"SELECT $3 FROM "t" WHERE "id" = $1 AND "k" = $2"#);
    }

    /// `SELECT "id" FROM "t" WHERE "id" = <id> AND "k" = 7`.
    fn lookup(id: SimpleExpr) -> SelectStatement {
        Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("t"))
            .and_where(Expr::col(Alias::new("id")).eq(id))
            .and_where(Expr::col(Alias::new("k")).eq(7))
            .take()
    }

    #[test]
    fn the_inline_text_writes_a_supplied_value_as_sea_query_writes_a_value_of_the_tree() {
        let mut supplied = StatementArguments::default();
        let id = supplied.value("a");
        pretty_assertions::assert_eq!(
            ExternallyBound::new(lookup(id.expr()), supplied).inline_text(),
            lookup(Expr::val("a")).to_string(PostgresQueryBuilder)
        );
    }
}
