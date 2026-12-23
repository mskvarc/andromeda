//! When a row of the distributed subscription side is due again after an attempt
//! that did not settle it.
//!
//! Each of its tables counts the attempts put off in `postponements`, and the
//! statement that puts one off reads the count from the row it writes. So the
//! delay a row is given is spelled here alone.

use andromeda_postgresql_seaquery::{clock::doubling_span_after_transaction_start, literal::int_literal};
use andromeda_subscription_forwarding::update_retry::UPDATE_RETRY;
use sea_query::{Expr, ExprTrait, Func, Iden, SimpleExpr};

/// The most attempts a row counts. The delay has reached its ceiling long
/// before, so counting on would tell nothing.
const MOST_POSTPONEMENTS: i64 = 16;

/// The instant a row is due again, `postponements` being the column that counts
/// the attempts put off so far.
pub(crate) fn due_again<C: Iden + Copy + 'static>(postponements: C) -> SimpleExpr {
    doubling_span_after_transaction_start(UPDATE_RETRY.first(), UPDATE_RETRY.ceiling_bound(), Expr::col(postponements))
}

/// The count of the column `postponements` with one attempt more.
pub(crate) fn one_more<C: Iden + Copy + 'static>(postponements: C) -> SimpleExpr {
    Func::least([Expr::col(postponements).add(int_literal(1)), int_literal(MOST_POSTPONEMENTS)]).into()
}
