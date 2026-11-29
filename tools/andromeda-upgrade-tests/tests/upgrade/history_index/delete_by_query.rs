//! The pre-count and the delete an unbounded `deleteAll` of the temporal
//! delete-by-query extension runs on history, as the broker binds them: both
//! name the streams by their keys and add the empty window, which renders as
//! `TRUE`.

use crate::fixtures::statements::name;
use andromeda_postgresql_seaquery::{aggregate::count_all, branch::qualified, pg_array::is_any_of};
use sea_query::{Condition, DeleteStatement, Expr, Query, SelectStatement};

/// `ah.stream_key = ANY($1) AND TRUE` over `streams`: the rows of the streams,
/// and the empty condition an unbounded window adds.
fn unbounded_windowed_rows(streams: &[i64]) -> Condition {
    Condition::all()
        .add(is_any_of(Expr::col((name("ah"), name("stream_key"))), streams.iter().copied()))
        .add(Condition::all())
}

/// `SELECT COUNT(*) AS matched FROM attribute_history AS ah WHERE
/// ah.stream_key = ANY($1) AND TRUE` over `streams`, the pre-count that holds
/// the matches to `max_matches`.
pub(crate) fn unbounded_match_count(streams: &[i64]) -> SelectStatement {
    Query::select()
        .expr_as(count_all(), name("matched"))
        .from_as(name("attribute_history"), name("ah"))
        .cond_where(unbounded_windowed_rows(streams))
        .to_owned()
}

/// `DELETE FROM attribute_history AS ah WHERE ah.stream_key = ANY($1) AND
/// TRUE` over `streams`, the delete of the rows the pre-count counted.
pub(crate) fn unbounded_windowed_delete(streams: &[i64]) -> DeleteStatement {
    Query::delete()
        .from_table(qualified(None, name("attribute_history")).alias(name("ah")))
        .cond_where(unbounded_windowed_rows(streams))
        .to_owned()
}
