//! PostgreSQL's rounding to the integers on either side, which sea-query has
//! no constructor for.

use sea_query::{Func, Iden, SimpleExpr};

/// The rounding functions, each named as an iden so the call renders its
/// operand positionally.
#[derive(Iden, Clone, Copy)]
enum Rounding {
    /// `floor(x)`.
    #[iden = "floor"]
    Floor,
    /// `ceil(x)`.
    #[iden = "ceil"]
    Ceil,
}

/// PostgreSQL: `floor(x)`, the greatest integer at or below `x`, of the type
/// `x` is.
#[must_use]
pub fn floor(x: SimpleExpr) -> SimpleExpr {
    Func::cust(Rounding::Floor).arg(x).into()
}

/// PostgreSQL: `ceil(x)`, the least integer at or above `x`, of the type `x`
/// is.
#[must_use]
pub fn ceil(x: SimpleExpr) -> SimpleExpr {
    Func::cust(Rounding::Ceil).arg(x).into()
}

#[cfg(test)]
mod tests {
    use crate::rounding::{ceil, floor};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, PostgresQueryBuilder, Query};

    #[test]
    fn each_rounding_takes_its_operand_positionally() {
        let sql = Query::select()
            .expr(floor(Expr::col(Alias::new("x"))))
            .expr(ceil(Expr::col(Alias::new("x"))))
            .to_owned()
            .to_string(PostgresQueryBuilder);
        assert_eq!(sql, r#"SELECT floor("x"), ceil("x")"#);
    }
}
