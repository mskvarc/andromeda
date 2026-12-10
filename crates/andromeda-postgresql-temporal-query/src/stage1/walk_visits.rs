//! The one walk a gated page stores: every Evolution of the walk from where
//! the page starts, in the window's order, each beside whether it passes
//! every filter.
//!
//! The walk is a `MATERIALIZED` CTE, and PostgreSQL computes such a CTE only
//! as far as its readers fetch. The short walk's count reads its first visits
//! and stops at the page's need, the continuation's count reads on over the
//! dense walk when its gate reaches it, and the answered branch takes the
//! first matches it needs, so the walk visits no Evolution past the last one
//! a reader takes. Each visit is probed once, however many readers take it.
//! The walk has no bound of its own, so the answered branch reading on past
//! the counts is the full walk, and the statement holds the filters twice:
//! here and in the candidate branch. PostgreSQL sets up every node of a
//! generic plan when it binds the statement, and every further copy of the
//! filters costs that set-up on every page.
//!
//! The walk is fenced by `OFFSET 0`, so PostgreSQL keeps the ordered nested
//! loop that probes each Evolution as it visits it, never a plan that sorts
//! the matches of every Evolution first. Each visit stores its filters as a
//! [`BooleanProjection`] of them, every `EXISTS` read from its first row, since
//! a projected `EXISTS` may be hashed whole before the first visit: about 3 ms
//! over 5 000 Evolutions of a Scope test. A filter that reads no column is the
//! walk's own `WHERE`, which PostgreSQL tests once before the first visit, so
//! a false one switches the walk off whole.

use crate::alias::EntityIdColumn;
use andromeda_ngsi_ld_query::page_window::PageWindow;
use andromeda_postgresql_query::{one_time_gate::materialized, page_window::ordered_from_start};
use andromeda_postgresql_schema::current::{E, Entities};
use andromeda_postgresql_seaquery::{boolean_projection::BooleanProjection, literal::int_literal};
use sea_query::{Asterisk, CommonTableExpression, Condition, Expr, Iden, IntoIden, Query, SelectStatement, SimpleExpr, TableRef};

/// The name the walk is stored under.
#[derive(Iden, Clone, Copy)]
#[iden = "dense_walk"]
struct StoredWalk;

/// The column holding whether a visited Evolution passes every filter.
#[derive(Iden, Clone, Copy)]
#[iden = "matched"]
struct Matched;

/// The name a count reads the walk's first visits under.
#[derive(Iden, Clone, Copy)]
#[iden = "visit"]
struct Visit;

/// `dense_walk AS MATERIALIZED (SELECT "e"."id" AS "entity_id", <filters>
/// AS "matched" FROM (<evolutions from where the window starts> OFFSET 0)
/// AS "e" WHERE <filters reading no column>)`: every Evolution of
/// `evolutions` from where `window` starts, in the order it is read in,
/// beside whether `filters` keep it, as [`BooleanProjection`] splits them.
///
/// A conjunct of `filters` that reads no column keeps every Evolution or
/// none, so a false one leaves the walk empty: every count reads none of its
/// matches and the answered branch none of its rows.
pub(super) fn stored_walk(evolutions: TableRef, filters: Condition, window: &PageWindow) -> CommonTableExpression {
    let mut ordered = Query::select();
    ordered.column(Asterisk).from(evolutions);
    ordered_from_start(&mut ordered, Expr::col((E, Entities::Id)), &window.start);
    ordered.offset(0);
    let BooleanProjection { projected, constant } = BooleanProjection::of(filters);
    let mut walk = Query::select();
    walk.expr_as(Expr::col((E, Entities::Id)), EntityIdColumn)
        .expr_as(projected, Matched)
        .from(TableRef::SubQuery(Box::new(ordered.take()), E.into_iden()));
    for term in constant {
        walk.and_where(term);
    }
    materialized(walk.take(), StoredWalk)
}

/// `SELECT 1 FROM (SELECT "matched" FROM "dense_walk" LIMIT <visits>) AS
/// "visit" WHERE "visit"."matched" LIMIT <need>`: a row for each match among
/// the walk's first `visits` Evolutions, at most `need` of them.
///
/// It reads the walk no further than its `visits`th Evolution, and stops
/// there sooner once it holds `need` matches.
pub(super) fn matches_among(visits: u32, need: u64) -> SelectStatement {
    let first = Query::select().column(Matched).from(StoredWalk).limit(u64::from(visits)).take();
    Query::select()
        .expr(int_literal(1))
        .from(TableRef::SubQuery(Box::new(first), Visit.into_iden()))
        .and_where(Expr::col((Visit, Matched)))
        .limit(need)
        .take()
}

/// `SELECT "entity_id" FROM "dense_walk" WHERE "dense_walk"."matched" AND
/// <gate> LIMIT <need>`: the walk's first `need` matches, in the order it
/// visits them, when `gate` holds.
pub(super) fn first_matches(gate: SimpleExpr, need: u64) -> SelectStatement {
    Query::select()
        .column(EntityIdColumn)
        .from(StoredWalk)
        .and_where(Expr::col((StoredWalk, Matched)))
        .and_where(gate)
        .limit(need)
        .take()
}

#[cfg(test)]
mod tests {
    use crate::stage1::walk_visits::{StoredWalk, first_matches, matches_among, stored_walk};
    use andromeda_ngsi_ld_query::{
        cursor::PageCursor,
        page_window::{PageStart, PageWindow},
    };
    use andromeda_postgresql_schema::current::{E, Entities};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, literal::int_literal};
    use sea_query::{Alias, Asterisk, Condition, Expr, ExprTrait, IntoIden, Query, TableRef, WithClause};

    /// Clause 5.5.9.1: a backward cursor page reads the Evolutions before its
    /// boundary, descending from it, so its walk starts there and runs on
    /// without a bound.
    #[test]
    fn a_backward_page_stores_its_walk_descending_from_its_boundary() {
        let evolutions = TableRef::SubQuery(Box::new(Query::select().column(Asterisk).from(Entities::Table).take()), E.into_iden());
        let probe = Query::select()
            .expr(int_literal(1))
            .from(Alias::new("scope_history"))
            .and_where(Expr::col(Alias::new("entity_key")).equals((E, Entities::EntityKey)))
            .take();
        let window = PageWindow {
            limit: 20,
            start: PageStart::Cursor(Some(PageCursor::Before("urn:ngsi-ld:Sensor:000042".parse().expect("valid URI")))),
        };
        let walk = Query::select()
            .column(Asterisk)
            .from(StoredWalk)
            .with_cte(
                WithClause::new()
                    .cte(stored_walk(evolutions, Condition::all().add(Expr::exists(probe)), &window))
                    .to_owned(),
            )
            .take();
        assert_statement_snapshot!("walk-visits-a-backward-page-stores-its-walk-descending-from-its-boundary", walk);
    }

    /// A count reads the walk's first visits and no more; the answered
    /// matches read it on, behind their gate, as far as the page needs.
    #[test]
    fn a_count_reads_the_first_visits_and_the_answer_the_first_matches() {
        let count = matches_among(200, 21);
        assert_statement_snapshot!("walk-visits-a-count-reads-the-first-visits-and-the-answer-the-first-matches-1", count);
        let answered = first_matches(Expr::col(Alias::new("open")).gt(int_literal(0)), 21);
        assert_statement_snapshot!("walk-visits-a-count-reads-the-first-visits-and-the-answer-the-first-matches-2", answered);
    }
}
