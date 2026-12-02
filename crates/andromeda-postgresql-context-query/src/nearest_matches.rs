//! The matches a read of a page's nearest matches keeps from the rows its
//! walk yields (clause 4.23.1): each row probed for the page's whole filter,
//! its Entity looked up by key behind `OFFSET 0`, each match measured with the
//! page's own distance key, until the matches the window needs are found. The
//! statement answers how many it kept and the farthest distance among them.
//!
//! Without a geo-query on `location`, the rows are probed in the order the
//! walk yields them. With one, each row is first judged by the relation on its
//! hoisted `location`, and the first [`MEASURED_FIRST_PER_NEED`] rows per
//! needed match that pass are measured and probed nearest first by that
//! measure, then the rest of the walk in its own order. The walk's order is a
//! planar distance in degrees, and away from the equator a degree of latitude
//! is longer on the ground than a degree of longitude, so the farthest of the
//! first matches it finds can lie past the window's last one. Where the first
//! rows probed nearest first hold the matches the window needs, the farthest
//! of them is the window's last distance among those rows, the horizon the
//! page is narrowed to; matches found further on come in the walk's order and
//! keep its overshoot. The rows that pass are read through one materialized
//! common table expression that both orders read: the sort of the first rows
//! walks at least those rows, or every row the walk yields when fewer pass,
//! before the first probe, and the rest of the walk runs only as far as the
//! probes read it.
//!
//! Any matches the window needs bound its last distance, whichever they are,
//! so neither order changes the page, only how far it is narrowed; a read
//! that keeps fewer matches than the window needs answers no horizon.

use crate::horizon_read::{FARTHEST_COLUMN, MATCHED_COLUMN, Nearest};
use andromeda_postgresql_query::one_time_gate::{materialized, wrapped};
use andromeda_postgresql_schema::current::EntitySearch;
use sea_query::{Alias, Asterisk, Condition, Expr, Func, Iden, JoinType, Order, Query, SelectStatement, SimpleExpr, UnionType, WithClause};

/// The rows passing the relation the read measures and probes nearest first,
/// per match the window needs.
pub(crate) const MEASURED_FIRST_PER_NEED: u64 = 2;

/// Alias the first passing rows, nearest first, are read under inside the
/// union of the two orders.
const MEASURED_FIRST_ALIAS: &str = "measured_first";

/// The distance the page's key measures for a walked row.
#[derive(Iden, Clone, Copy)]
#[iden = "measured"]
struct Measured;

/// The probe of a walked row: one row when its Entity matches the filter.
#[derive(Iden, Clone, Copy)]
#[iden = "kept"]
struct Kept;

/// The measured matches the read kept.
#[derive(Iden, Clone, Copy)]
#[iden = "nearest_matches"]
struct NearestMatches;

/// The walked rows that pass the relation, measured, in the walk's order.
#[derive(Iden, Clone, Copy)]
#[iden = "nearest_passing"]
struct NearestPassing;

/// The first passing rows the read probes nearest first.
#[derive(Iden, Clone, Copy)]
#[iden = "first_passing"]
struct FirstPassing;

/// What the read is assembled from, each spelled on the walked row under
/// [`Nearest`].
pub(crate) struct NearestWalk {
    /// The search rows in the order of the spatial index, bounded.
    pub(crate) walk: SelectStatement,
    /// The distance the page's key measures for a walked row.
    pub(crate) measure: SimpleExpr,
    /// The geo-query's relation judged on the walked row's hoisted
    /// `location`, `None` without a geo-query on it.
    pub(crate) relation: Option<SimpleExpr>,
    /// `SELECT 1` when the walked row's Entity matches the page's filter.
    pub(crate) probe: SelectStatement,
}

/// The read of the first `need` matches of `walk`, answering
/// [`MATCHED_COLUMN`] and [`FARTHEST_COLUMN`] in one row.
pub(crate) fn nearest_matches(walk: NearestWalk, need: u64) -> SelectStatement {
    let NearestWalk {
        walk,
        measure,
        relation,
        probe,
    } = walk;
    let (mut matches, passing) = match relation {
        None => {
            let mut matches = Query::select();
            matches.expr_as(measure, Measured).from_subquery(walk, Nearest);
            (matches, None)
        }
        Some(relation) => {
            let mut passing = Query::select();
            passing
                .column((Nearest, EntitySearch::EntityKey))
                .expr_as(measure, Measured)
                .from_subquery(walk, Nearest)
                .and_where(relation);
            let mut matches = Query::select();
            matches
                .column((Nearest, Measured))
                .from_subquery(measured_first(need.saturating_mul(MEASURED_FIRST_PER_NEED)), Nearest);
            (matches, Some(passing.take()))
        }
    };
    matches.join_lateral(JoinType::InnerJoin, probe, Kept, Condition::all()).limit(need);
    let mut read = Query::select();
    read.expr_as(Func::count(Expr::col((NearestMatches, Measured))), Alias::new(MATCHED_COLUMN))
        .expr_as(Func::max(Expr::col((NearestMatches, Measured))), Alias::new(FARTHEST_COLUMN))
        .from_subquery(matches.take(), NearestMatches);
    if let Some(passing) = passing {
        read.with_cte(WithClause::new().cte(materialized(passing, NearestPassing)).to_owned());
    }
    read.take()
}

/// The passing rows in the order they are probed: the first `first` nearest
/// first by their measure, then the rest in the walk's order.
fn measured_first(first: u64) -> SelectStatement {
    let mut leading = Query::select();
    leading.column(Asterisk).from(NearestPassing).limit(first);
    let mut sorted = Query::select();
    sorted
        .column(Asterisk)
        .from_subquery(leading.take(), FirstPassing)
        .order_by((FirstPassing, Measured), Order::Asc);
    let mut rest = Query::select();
    rest.column(Asterisk).from(NearestPassing).offset(first);
    let mut ordered = wrapped(sorted.take(), MEASURED_FIRST_ALIAS);
    ordered.union(UnionType::All, rest.take());
    ordered
}

#[cfg(test)]
mod tests {
    use crate::{
        horizon_read::Nearest,
        nearest_matches::{MEASURED_FIRST_PER_NEED, NearestWalk, nearest_matches},
    };
    use andromeda_postgresql_schema::current::EntitySearch;
    use sea_query::{Alias, Expr, ExprTrait, PostgresQueryBuilder, Query, SimpleExpr};

    /// A walk of `entity_search` judged by `relation`, with a stand-in measure
    /// and probe.
    fn walk(relation: Option<SimpleExpr>) -> NearestWalk {
        NearestWalk {
            walk: Query::select()
                .column(EntitySearch::EntityKey)
                .from_as(EntitySearch::Table, Nearest)
                .limit(50)
                .take(),
            measure: Expr::col((Nearest, Alias::new("distance"))),
            relation,
            probe: Query::select().expr(Expr::val(1)).take(),
        }
    }

    /// Ten matches needed: the first twenty passing rows sorted by their
    /// measure, then every later one, probed until ten match.
    #[test]
    fn a_walk_judged_by_a_relation_probes_its_first_passing_rows_nearest_first() {
        let inside = Expr::col((Nearest, Alias::new("inside"))).eq(true);
        let rendered = nearest_matches(walk(Some(inside)), 10).to_string(PostgresQueryBuilder);
        let first = 10 * MEASURED_FIRST_PER_NEED;
        for part in [
            format!("FROM \"nearest_passing\" LIMIT {first}) AS \"first_passing\" ORDER BY \"first_passing\".\"measured\" ASC"),
            format!("UNION ALL (SELECT * FROM \"nearest_passing\" OFFSET {first})"),
            "WHERE \"nearest\".\"inside\" = TRUE)".to_owned(),
            "ON TRUE LIMIT 10) AS \"nearest_matches\"".to_owned(),
        ] {
            assert!(rendered.contains(&part), "{part} missing from {rendered}");
        }
    }

    /// With no relation the rows are probed in the walk's order, and no
    /// common table expression is read.
    #[test]
    fn a_walk_without_a_relation_probes_its_rows_in_walk_order() {
        let rendered = nearest_matches(walk(None), 10).to_string(PostgresQueryBuilder);
        assert!(!rendered.contains("WITH"), "{rendered}");
        assert!(
            rendered.contains("FROM (SELECT \"entity_key\" FROM \"entity_search\" AS \"nearest\" LIMIT 50) AS \"nearest\""),
            "{rendered}"
        );
        assert!(rendered.contains("ON TRUE LIMIT 10) AS \"nearest_matches\""), "{rendered}");
    }
}
