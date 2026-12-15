//! Handing a statement with bound values to the driver.
//!
//! Every statement the broker runs reaches PostgreSQL through [`Statement`] or
//! [`crate::command::Command`]: a sea-query statement, or one this crate
//! spells for what sea-query has no form for. A statement run with values
//! supplied apart from its expression tree reaches it through
//! [`crate::statement_shapes::ShapedStatement`], rendered once per shape, or
//! [`crate::externally_bound::ExternallyBound`], rendered on every run. The
//! traits are sealed and the rendering is private to this crate, so statement
//! text is produced and consumed here and never travels as a string through
//! another crate: a caller holds a statement value and takes the driver query
//! from it.
//!
//! A statement runs on the extended protocol: its text is prepared once per
//! connection and its values travel as arguments. The exceptions are a row
//! count and a boolean, which [`crate::statement_text`] writes into the text so
//! PostgreSQL can reuse a generic plan for the statement.
//!
//! A `SELECT` binds each value once, every place it repeats the value naming
//! the one marker, so PostgreSQL receives and converts it once when the
//! statement is bound. A write binds each value at each of its places, so its
//! text never depends on which of the values it writes coincide.
//!
//! sea-query is built thread-safe, so a statement value is `Send` and may be
//! held across the `await` that runs it.

use crate::{
    rendered_text::RenderedText,
    statement_arguments::StatementArguments,
    statement_text::{MarkerSharing, StatementText},
};
use derive_more::From;
use sea_query::{DeleteStatement, InsertStatement, PostgresQueryBuilder, SelectStatement, UpdateStatement, WithQuery};
use sqlx::{
    AssertSqlSafe,
    FromRow,
    Postgres,
    postgres::{PgArguments, PgRow},
    query::{Query, QueryAs, QueryScalar},
};
use sqlx_core::{query::query_with_result, query_as::query_as_with_result, query_scalar::query_scalar_with_result};

/// The rendering every statement of this crate shares, out of reach of other
/// crates so no statement text leaves this one.
pub(crate) mod rendering {
    use crate::rendered_text::RenderedText;

    /// A statement's text, its markers numbered `$1..`, and what those
    /// markers bind, in marker order.
    pub trait Rendered {
        /// The text of the statement and the binding of each of its markers.
        fn rendered(&self) -> RenderedText;
    }
}

/// A statement whose values travel as bound arguments.
pub trait Statement: rendering::Rendered + Send + Sync {
    /// The driver query running the statement.
    ///
    /// A value that cannot be encoded fails the query when it runs.
    fn to_query(&self) -> Query<'static, Postgres, PgArguments> {
        let (sql, arguments) = self.rendered().bound(&mut StatementArguments::default());
        query_with_result(AssertSqlSafe(sql), arguments)
    }

    /// The driver query running the statement, each row read as an `O`.
    fn to_query_as<O>(&self) -> QueryAs<'static, Postgres, O, PgArguments>
    where
        O: for<'row> FromRow<'row, PgRow>,
    {
        let (sql, arguments) = self.rendered().bound(&mut StatementArguments::default());
        query_as_with_result(AssertSqlSafe(sql), arguments)
    }

    /// The driver query running the statement, the first column of each row
    /// read as an `O`.
    fn to_query_scalar<O>(&self) -> QueryScalar<'static, Postgres, O, PgArguments>
    where
        (O,): for<'row> FromRow<'row, PgRow>,
    {
        let (sql, arguments) = self.rendered().bound(&mut StatementArguments::default());
        query_scalar_with_result(AssertSqlSafe(sql), arguments)
    }
}

/// Render and mark as a [`Statement`] each sea-query statement type the broker
/// runs, its markers shared as the [`MarkerSharing`] beside it says.
macro_rules! sea_query_statement {
    ($($statement:ty => $sharing:ident),+ $(,)?) => {
        $(
            impl rendering::Rendered for $statement {
                fn rendered(&self) -> RenderedText {
                    let mut text = StatementText::new(MarkerSharing::$sharing);
                    self.build_collect_into(PostgresQueryBuilder, &mut text);
                    text.into_rendered()
                }
            }

            impl Statement for $statement {}
        )+
    };
}

sea_query_statement!(
    SelectStatement => Shared,
    InsertStatement => PerPlace,
    UpdateStatement => PerPlace,
    DeleteStatement => PerPlace,
    WithQuery => PerPlace,
);

/// A statement of whichever kind sea-query builds, for a caller that picks the
/// kind when it runs, rendered as the statement it holds is.
#[derive(Debug, From)]
pub enum AnyStatement {
    /// A read.
    Select(SelectStatement),
    /// An insert.
    Insert(InsertStatement),
    /// An update.
    Update(UpdateStatement),
    /// A delete.
    Delete(DeleteStatement),
    /// A `WITH` query.
    With(WithQuery),
}

impl rendering::Rendered for AnyStatement {
    fn rendered(&self) -> RenderedText {
        match self {
            AnyStatement::Select(statement) => statement.rendered(),
            AnyStatement::Insert(statement) => statement.rendered(),
            AnyStatement::Update(statement) => statement.rendered(),
            AnyStatement::Delete(statement) => statement.rendered(),
            AnyStatement::With(statement) => statement.rendered(),
        }
    }
}

impl Statement for AnyStatement {}

#[cfg(test)]
mod tests {
    use crate::{assert_statement_snapshot, statement::rendering::Rendered};
    use sea_query::{Alias, Expr, ExprTrait, Query, Value};

    #[test]
    fn a_select_renders_its_values_as_numbered_markers() {
        let (sql, values) = Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("entities"))
            .and_where(Expr::col(Alias::new("id")).eq("urn:a"))
            .to_owned()
            .rendered()
            .into_sql_and_values();
        pretty_assertions::assert_eq!(sql, r#"SELECT "id" FROM "entities" WHERE "id" = $1"#);
        pretty_assertions::assert_eq!(values, vec![Value::String(Some("urn:a".to_owned()))]);
    }

    #[test]
    fn a_select_writes_its_row_count_into_the_text() {
        let (sql, values) = Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("entities"))
            .and_where(Expr::col(Alias::new("id")).eq("urn:a"))
            .limit(1)
            .to_owned()
            .rendered()
            .into_sql_and_values();
        pretty_assertions::assert_eq!(sql, r#"SELECT "id" FROM "entities" WHERE "id" = $1 LIMIT 1"#);
        pretty_assertions::assert_eq!(values.len(), 1);
    }

    #[test]
    fn a_select_names_one_marker_for_a_value_it_repeats() {
        let select = Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("entities"))
            .and_where(Expr::col(Alias::new("id")).eq("urn:a").or(Expr::col(Alias::new("alias")).eq("urn:a")))
            .to_owned();
        assert_statement_snapshot!("statement-a-select-names-one-marker-for-a-value-it-repeats", select);
    }

    #[test]
    fn a_write_binds_a_value_it_repeats_at_each_place() {
        let update = Query::update()
            .table(Alias::new("entities"))
            .value(Alias::new("alias"), "urn:a")
            .and_where(Expr::col(Alias::new("id")).eq("urn:a"))
            .to_owned();
        assert_statement_snapshot!("statement-a-write-binds-a-value-it-repeats-at-each-place", update);
    }
}
