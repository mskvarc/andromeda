//! Whether a `current_attributes` row holds an instance read from its row
//! alone, or the default `location` instance `entity_search` holds hoisted
//! (clause 4.5.16.1).
//!
//! The two instance geometry indexes leave the hoisted rows out, and
//! PostgreSQL reads a partial index only for a statement whose own conditions
//! imply its predicate. A generic plan cannot prove from a bound attribute key
//! that a row is not hoisted, so every reader of those indexes states the
//! condition itself.

use sea_query::{ExprTrait, SimpleExpr};

/// Whether the row whose `is_hoisted` mark is `column` holds an instance read
/// from its row alone, spelled as the index predicate is.
#[must_use]
pub fn is_unhoisted(column: impl Into<SimpleExpr>) -> SimpleExpr {
    column.into().not()
}

#[cfg(test)]
mod tests {
    use crate::hoisted_instance::is_unhoisted;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, Query};

    #[test]
    fn an_unhoisted_row_is_the_negated_mark() {
        assert_statement_snapshot!(
            "hoisted-instance-an-unhoisted-row-is-the-negated-mark",
            Query::select()
                .expr(is_unhoisted(Expr::col((Alias::new("ca"), Alias::new("is_hoisted")))))
                .to_owned()
        );
    }
}
