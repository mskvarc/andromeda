//! Binning instants onto a grid of fixed strides.
//!
//! `date_bin(stride, source, origin)` places an instant in the stride-long
//! bin of the grid through `origin` that holds it. The stride and the origin
//! of a grid the broker fixes are rendered inline, so a statement and an
//! index or a migration that spell the same grid read the same text, and a
//! plan that compares a column with a bin bound sees a constant stride.

use sea_query::{Expr, Func, Iden, SimpleExpr};

/// The `date_bin(stride, source, origin)` function.
#[derive(Iden, Clone, Copy)]
#[iden = "date_bin"]
struct DateBin;

/// The typed literal of the Unix epoch, the origin of every fixed grid.
const EPOCH: &str = "'epoch'::timestamptz";

/// PostgreSQL: `date_bin(stride, source, origin)`, the start of the bin of the
/// grid of `stride`-long bins through `origin` that holds the instant
/// `source`: the latest grid point at or before it.
#[must_use]
pub fn date_bin(stride: SimpleExpr, source: SimpleExpr, origin: SimpleExpr) -> SimpleExpr {
    Func::cust(DateBin).args([stride, source, origin]).into()
}

/// PostgreSQL: `interval 'n minutes'`, rendered inline. The count is a
/// broker-minted constant, never caller-supplied data.
#[must_use]
pub fn minutes_interval(minutes: u32) -> SimpleExpr {
    Expr::cust(format!("interval '{minutes} minutes'"))
}

/// PostgreSQL: `'epoch'::timestamptz`, the instant 1970-01-01T00:00:00Z.
#[must_use]
pub fn epoch() -> SimpleExpr {
    Expr::cust(EPOCH)
}

#[cfg(test)]
mod tests {
    use crate::time_bin::{date_bin, epoch, minutes_interval};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, PostgresQueryBuilder, Query};

    #[test]
    fn an_instant_is_binned_by_an_inline_stride_from_the_epoch() {
        let (sql, values) = Query::select()
            .expr(date_bin(minutes_interval(15), Expr::col(Alias::new("observed_at")), epoch()))
            .to_owned()
            .build(PostgresQueryBuilder);
        assert_eq!(sql, r#"SELECT date_bin(interval '15 minutes', "observed_at", 'epoch'::timestamptz)"#);
        assert!(values.0.is_empty(), "the grid is rendered inline, not bound: {sql}");
    }
}
