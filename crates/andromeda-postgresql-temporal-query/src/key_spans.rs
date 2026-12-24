//! The spans of time a group key holds one value over, for a key that is in
//! effect at an instant (temporal aggregation grouping extension).
//!
//! What such a key holds changes at certain instants of the history of an
//! Entity, and each change opens a span the next one closes. The changes are
//! read once for the statement of the Entity and held in arrays, and an
//! aggregated instance finds the span its instant lies in by a binary search
//! over them, whatever the length of the history. No operator PostgreSQL hashes
//! or merges on places an instant in a span, so a join on them would compare
//! every instance with every span.
//!
//! An instance is grouped by the place of its key among the keys of the Entity
//! in the order of their texts, which orders the groups as the texts do. The text
//! and the form are read for each group. The instants, the places and the forms
//! are of a fixed width, so each is found in its array at once. A text is reached
//! past every one before it there, so the texts are held as a JSON array, which
//! records where its elements start.
//!
//! Nothing is in effect before the first change, so a span of the absent key
//! opens at the start of time and every instant lies in one.

use crate::group_key_form::GroupKeyForm;
use andromeda_ngsi_ld_vocabulary::keyword;
use andromeda_postgresql_seaquery::{
    aggregate::{array_agg_ordered, rank},
    cast::cast,
    jsonb::to_jsonb,
    literal::{int_literal, text_literal},
    open_instant::start_of_time,
    pg_array::{array_subscript, width_bucket},
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
    scalar_subquery::scalar_subquery,
};
use sea_query::{Alias, CommonTableExpression, Expr, ExprTrait, Func, Iden, JoinType, Order, Query, SelectStatement, SimpleExpr, UnionType, WindowStatement};

/// Column `opens_at`: the instant a key takes a value at.
#[derive(Iden, Clone, Copy)]
#[iden = "opens_at"]
pub(crate) struct OpensAt;

/// Column `key_text`: the text of the key from then on, SQL `NULL` where nothing
/// is in effect.
#[derive(Iden, Clone, Copy)]
#[iden = "key_text"]
pub(crate) struct KeyText;

/// Column `key_form`: the [`GroupKeyForm`] of the key from then on, SQL `NULL`
/// where nothing is in effect.
#[derive(Iden, Clone, Copy)]
#[iden = "key_form"]
pub(crate) struct KeyForm;

/// Column `key_place`: the place of a key among the keys of the Entity.
#[derive(Iden, Clone, Copy)]
#[iden = "key_place"]
struct KeyPlace;

/// Alias `change`: a change of the key.
#[derive(Iden, Clone, Copy)]
#[iden = "change"]
struct Change;

/// Alias `span`: a change of the key beside the place of the key it opens.
#[derive(Iden, Clone, Copy)]
#[iden = "span"]
struct Span;

/// The spans of one group key, held under the name of a CTE of one row.
pub(crate) struct KeySpans {
    /// The name of the CTE.
    name: Alias,
}

/// The group an aggregated instance falls in by one key.
pub(crate) struct GroupOfSpan {
    /// What to group and order by.
    pub(crate) place: SimpleExpr,
    /// The text the group is answered under.
    pub(crate) text: SimpleExpr,
    /// The form the text is answered in.
    pub(crate) form: SimpleExpr,
}

impl KeySpans {
    /// The spans held under `name`.
    pub(crate) fn named(name: &str) -> KeySpans {
        KeySpans { name: Alias::new(name) }
    }

    /// The CTE that reads the spans `changes` opens: a row for each instant the
    /// key changes at, which projects [`OpensAt`], [`KeyText`] and [`KeyForm`].
    pub(crate) fn opened_by(&self, changes: SelectStatement) -> CommonTableExpression {
        let mut spans = Query::select();
        spans
            .column(OpensAt)
            .column(KeyText)
            .column(KeyForm)
            .expr_window_as(
                rank(),
                WindowStatement::new().order_by(KeyText, Order::Asc).order_by(KeyForm, Order::Asc).take(),
                KeyPlace,
            )
            .from_subquery(from_the_start_of_time(changes), Change);
        let column = |column: SimpleExpr, order: SimpleExpr| array_agg_ordered(column, order);
        let (opens_at, place) = (|| Expr::col((Span, OpensAt)), || Expr::col((Span, KeyPlace)));
        let mut read_once = Query::select();
        read_once
            .expr_as(column(opens_at(), opens_at()), OpensAt)
            .expr_as(column(cast(place(), PostgresType::Integer), opens_at()), KeyPlace)
            .expr_as(to_jsonb(column(Expr::col((Span, KeyText)), place())), KeyText)
            .expr_as(column(Expr::col((Span, KeyForm)), place()), KeyForm)
            .from_subquery(spans.take(), Span);
        CommonTableExpression::new()
            .query(read_once.take())
            .table_name(self.name.clone()) // clone: the statement names the CTE wherever it reads it
            .materialized(true)
            .to_owned()
    }

    /// Join the span each row of `select` lies in by `instant` under `alias`, and
    /// answer the group it gives the row.
    pub(crate) fn join(&self, select: &mut SelectStatement, alias: &Alias, instant: SimpleExpr) -> GroupOfSpan {
        let span = width_bucket(instant, self.held(OpensAt));
        let mut lateral = Query::select();
        lateral.expr_as(array_subscript(self.held(KeyPlace), span), KeyPlace);
        select.join_lateral(JoinType::Join, lateral.take(), alias.clone(), SimpleExpr::from(true));
        let place = || Expr::col((alias.clone(), KeyPlace));
        GroupOfSpan {
            place: place(),
            text: self.held(KeyText).json_get_text(place().sub(int_literal(1))),
            form: array_subscript(self.held(KeyForm), place()),
        }
    }

    /// The array the CTE holds under `column`.
    fn held(&self, column: impl Iden + 'static) -> SimpleExpr {
        let mut held = Query::select();
        held.column(column).from(self.name.clone());
        scalar_subquery(held.take())
    }
}

/// `changes`, each naming its key by a text and a form, after the span of the
/// absent key.
fn from_the_start_of_time(changes: SelectStatement) -> SelectStatement {
    let mut named = Query::select();
    named
        .column((Change, OpensAt))
        .expr(Func::coalesce([Expr::col((Change, KeyText)), text_literal(keyword::NONE)]))
        .expr(Func::coalesce([Expr::col((Change, KeyForm)), GroupKeyForm::Text.literal()]))
        .from_subquery(changes, Change);
    let mut spans = Query::select();
    spans
        .expr_as(start_of_time(), OpensAt)
        .expr_as(text_literal(keyword::NONE), KeyText)
        .expr_as(GroupKeyForm::Text.literal(), KeyForm)
        .union(UnionType::All, named.take());
    spans
}

#[cfg(test)]
mod tests {
    use crate::{alias::Ah, key_spans::KeySpans};
    use andromeda_postgresql_schema::temporal::AttributeHistory;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Asterisk, Expr, Query, WithClause};

    /// The instance finds its span by a search over the instants the key changes
    /// at, and the text and the form are read by the place its rows are grouped on.
    #[test]
    fn an_instance_is_grouped_by_the_place_of_the_key_of_its_span() {
        let spans = KeySpans::named("zone_in_effect");
        let changes = Query::select().column(Asterisk).from(Alias::new("changes")).to_owned();
        let mut select = Query::select();
        select.from_as(Alias::new("rows"), Ah);
        let group = spans.join(&mut select, &Alias::new("gk0"), Expr::col((Ah, AttributeHistory::ObservedAt)));
        select
            .expr(group.text)
            .expr(group.form)
            .add_group_by([group.place])
            .with_cte(WithClause::new().cte(spans.opened_by(changes)).to_owned());
        assert_statement_snapshot!("key-spans-an-instance-is-grouped-by-the-place-of-the-key-of-its-span", select);
    }
}
