//! The `USING` list of a `DELETE`, which sea-query cannot spell.
//!
//! A `DELETE` that joins the rows it removes to a staged relation names that
//! relation in `USING`, as an `UPDATE` names one in `FROM`. sea-query's
//! [`sea_query::DeleteStatement`] has no such list, so a statement deleting
//! that way renders its target under an alias no other part of the statement
//! spells, `DELETE FROM <table> AS <alias>`, and [`DeleteUsing`] adds
//! `USING <relation>, …` after that alias when the statement is rendered. The
//! relations are named by identifier alone (a common table expression of the
//! statement, or a table), so no bound value moves and the statement's marker
//! numbering is untouched.

use crate::{
    identifier::quoted_iden,
    rendered_text::RenderedText,
    statement::{Statement, rendering::Rendered},
};
use sea_query::{DynIden, IntoIden};

/// The `USING` list of the `DELETE` whose target the statement renders under
/// one alias.
#[derive(Clone)]
struct UsingList {
    /// The alias the `DELETE` target is rendered under, spelled `AS "alias"`
    /// nowhere else in the statement.
    target_alias: DynIden,
    /// The relations joined to the target, in order.
    relations: Vec<DynIden>,
}

impl UsingList {
    /// `sql` with `USING <relations>` after the target alias.
    fn apply(&self, sql: &str) -> String {
        let emitted = format!("AS {}", quoted_iden(&self.target_alias));
        let relations = self.relations.iter().map(quoted_iden).collect::<Vec<_>>().join(", ");
        sql.replacen(&emitted, &format!("{emitted} USING {relations}"), 1)
    }
}

/// A statement whose `DELETE`s join the relations sea-query cannot list in
/// `USING`.
pub struct DeleteUsing<S> {
    /// The statement, each such `DELETE` target under its own alias.
    statement: S,
    /// The `USING` lists spelled when it is rendered.
    lists: Vec<UsingList>,
}

impl<S> DeleteUsing<S> {
    /// `statement`, with no `USING` list yet.
    pub const fn new(statement: S) -> DeleteUsing<S> {
        DeleteUsing { statement, lists: Vec::new() }
    }

    /// The `DELETE` whose target is rendered `AS <target_alias>` joins
    /// `relations`, named in order.
    #[must_use]
    pub fn using(mut self, target_alias: impl IntoIden, relations: impl IntoIterator<Item = DynIden>) -> DeleteUsing<S> {
        self.lists.push(UsingList {
            target_alias: target_alias.into_iden(),
            relations: relations.into_iter().collect(),
        });
        self
    }
}

impl<S: Rendered> Rendered for DeleteUsing<S> {
    fn rendered(&self) -> RenderedText {
        self.statement
            .rendered()
            .rewritten(|sql| self.lists.iter().fold(sql, |sql, list| list.apply(&sql)))
    }
}

impl<S: Statement> Statement for DeleteUsing<S> {}

#[cfg(test)]
mod tests {
    use crate::{delete_using::DeleteUsing, statement::rendering::Rendered};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, CommonTableExpression, Expr, ExprTrait, IntoIden, Query, TableName, TableRef, WithClause, WithQuery};

    /// `DELETE FROM "snap_5"."t" AS "doomed_t" WHERE "doomed_t"."k" = "gone"."k"`
    /// inside a statement whose `gone` stages the keys, joined in `USING`.
    fn deletion() -> DeleteUsing<WithQuery> {
        let staged = Query::select()
            .column(Alias::new("k"))
            .from(Alias::new("rows"))
            .and_where(Expr::col(Alias::new("v")).gt(7))
            .take();
        let delete = Query::delete()
            .from_table(TableRef::Table(
                TableName::from((Alias::new("snap_5"), Alias::new("t"))),
                Some(Alias::new("doomed_t").into_iden()),
            ))
            .and_where(Expr::col((Alias::new("doomed_t"), Alias::new("k"))).equals((Alias::new("gone"), Alias::new("k"))))
            .and_where(Expr::col((Alias::new("doomed_t"), Alias::new("v"))).lt(9))
            .take();
        let mut with = WithClause::new();
        with.cte(CommonTableExpression::new().table_name(Alias::new("gone")).query(staged).to_owned())
            .cte(CommonTableExpression::new().table_name(Alias::new("removed")).query(delete).to_owned());
        let statement = with.query(Query::select().expr(Expr::val(1)).take());
        DeleteUsing::new(statement).using(Alias::new("doomed_t"), [Alias::new("gone").into_iden()])
    }

    #[test]
    fn the_delete_joins_its_using_relations_after_the_target_alias() {
        let (sql, values) = deletion().rendered().into_sql_and_values();
        assert_eq!(
            sql,
            concat!(
                r#"WITH "gone" AS (SELECT "k" FROM "rows" WHERE "v" > $1) , "#,
                r#""removed" AS (DELETE FROM "snap_5"."t" AS "doomed_t" USING "gone" WHERE "doomed_t"."k" = "gone"."k" AND "doomed_t"."v" < $2) "#,
                r#"SELECT $3"#
            )
        );
        assert_eq!(values.len(), 3, "{sql}");
    }

    /// Several relations are listed in the order given, and a statement with
    /// no list renders as sea-query renders it.
    #[test]
    fn several_relations_are_listed_in_order_and_no_list_changes_nothing() {
        let delete = || {
            Query::delete()
                .from_table(TableRef::Table(TableName::from(Alias::new("t")), Some(Alias::new("doomed").into_iden())))
                .and_where(Expr::col((Alias::new("doomed"), Alias::new("k"))).equals((Alias::new("a"), Alias::new("k"))))
                .take()
        };
        let (listed, _) = DeleteUsing::new(delete())
            .using(Alias::new("doomed"), [Alias::new("a").into_iden(), Alias::new("b").into_iden()])
            .rendered()
            .into_sql_and_values();
        assert_eq!(listed, r#"DELETE FROM "t" AS "doomed" USING "a", "b" WHERE "doomed"."k" = "a"."k""#);
        let (plain, _) = DeleteUsing::new(delete()).rendered().into_sql_and_values();
        assert_eq!(plain, r#"DELETE FROM "t" AS "doomed" WHERE "doomed"."k" = "a"."k""#);
    }
}
