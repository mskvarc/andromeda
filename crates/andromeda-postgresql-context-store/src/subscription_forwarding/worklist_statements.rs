//! The statements that find what has fallen due at the context sources, source
//! by source.
//!
//! Each of the three tables is read through its index on the registration and
//! the due instant: the next registration with a due row, and the due rows of
//! one registration. A round over the sources so passes every row at most once,
//! whichever source it is owed to.

use crate::subscription_forwarding::redirect_statements::OWING;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::{
    subscription_forwarding::{ForwardedSubscriptionPlacements, ForwardedSubscriptionRedirects, WithdrawnSubscriptionCopies},
    subscriptions::Subscriptions,
};
use andromeda_postgresql_seaquery::scalar_subquery::scalar_subquery;
use sea_query::{Alias, Expr, ExprTrait, Func, Iden, IntoTableRef, JoinType, Order, Query, SelectStatement, SimpleExpr};

/// The alias a read joins `subscriptions` under for a subscription's URI.
const SUBSCRIPTION: &str = "s";

/// The first registration after `after` that `registration` names in a row of
/// `table` due by `due`.
fn next_registration<C: Iden + Copy + 'static>(table: impl IntoTableRef, registration: C, due: C, after: &str) -> SimpleExpr {
    scalar_subquery(
        Query::select()
            .column(registration)
            .from(table)
            .and_where(Expr::col(registration).gt(after))
            .and_where(Expr::col(due).lte(Expr::current_timestamp()))
            .order_by(registration, Order::Asc)
            .limit(1)
            .to_owned(),
    )
}

/// The first registration after `after` whose source is due a claimed copy, an
/// update or a deletion, NULL when none is.
pub(crate) fn next_due_source_statement(after: Option<&Identifier>) -> SelectStatement {
    let after = after.map_or("", Identifier::as_str);
    Query::select()
        .expr(Func::least([
            next_registration(
                ForwardedSubscriptionPlacements::Table,
                ForwardedSubscriptionPlacements::RegistrationId,
                ForwardedSubscriptionPlacements::LeaseUntil,
                after,
            ),
            next_registration(
                ForwardedSubscriptionRedirects::Table,
                ForwardedSubscriptionRedirects::RegistrationId,
                ForwardedSubscriptionRedirects::RedirectDueAt,
                after,
            ),
            next_registration(
                WithdrawnSubscriptionCopies::Table,
                WithdrawnSubscriptionCopies::RegistrationId,
                WithdrawnSubscriptionCopies::WithdrawalDueAt,
                after,
            ),
        ]))
        .to_owned()
}

/// The URI of the local subscriptions `table` names by `local` in up to `limit`
/// rows at `registration`, named by `at`, that are due by `due`, the longest
/// overdue first.
fn due_copies<C: Iden + Copy + 'static>(table: impl IntoTableRef, [local, at, due]: [C; 3], registration: &Identifier, limit: u32) -> SelectStatement {
    let owing = Alias::new(OWING);
    let subscription = Alias::new(SUBSCRIPTION);
    Query::select()
        .column((subscription.clone(), Subscriptions::Id))
        .from_as(table, owing.clone())
        .join_as(
            JoinType::InnerJoin,
            Subscriptions::Table,
            subscription.clone(),
            Expr::col((subscription, Subscriptions::SubscriptionKey)).equals((owing.clone(), local)),
        )
        .and_where(Expr::col((owing.clone(), at)).eq(registration.as_str()))
        .and_where(Expr::col((owing.clone(), due)).lte(Expr::current_timestamp()))
        .order_by((owing, due), Order::Asc)
        .limit(u64::from(limit))
        .to_owned()
}

/// The URI of the local subscriptions of up to `limit` copies claimed at
/// `registration` whose lease has run out.
pub(crate) fn stale_claims_statement(registration: &Identifier, limit: u32) -> SelectStatement {
    due_copies(
        ForwardedSubscriptionPlacements::Table,
        [
            ForwardedSubscriptionPlacements::LocalSubscriptionKey,
            ForwardedSubscriptionPlacements::RegistrationId,
            ForwardedSubscriptionPlacements::LeaseUntil,
        ],
        registration,
        limit,
    )
}

/// The URI of the local subscriptions of up to `limit` copies at `registration`
/// whose update is due.
pub(crate) fn due_updates_statement(registration: &Identifier, limit: u32) -> SelectStatement {
    due_copies(
        ForwardedSubscriptionRedirects::Table,
        [
            ForwardedSubscriptionRedirects::LocalSubscriptionKey,
            ForwardedSubscriptionRedirects::RegistrationId,
            ForwardedSubscriptionRedirects::RedirectDueAt,
        ],
        registration,
        limit,
    )
}

/// The remote identifier of up to `limit` withdrawn copies at `registration`
/// whose deletion is due, the longest overdue first.
pub(crate) fn due_deletions_statement(registration: &Identifier, limit: u32) -> SelectStatement {
    Query::select()
        .column(WithdrawnSubscriptionCopies::RemoteSubscriptionId)
        .from(WithdrawnSubscriptionCopies::Table)
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RegistrationId).eq(registration.as_str()))
        .and_where(Expr::col(WithdrawnSubscriptionCopies::WithdrawalDueAt).lte(Expr::current_timestamp()))
        .order_by(WithdrawnSubscriptionCopies::WithdrawalDueAt, Order::Asc)
        .limit(u64::from(limit))
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::worklist_statements::{
        due_deletions_statement,
        due_updates_statement,
        next_due_source_statement,
        stale_claims_statement,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;

    fn registration() -> Identifier {
        "urn:ngsi-ld:ContextSourceRegistration:b".parse().expect("a URI")
    }

    #[test]
    fn the_next_source_is_the_first_with_a_due_row_in_any_of_the_three_tables() {
        assert_statement_snapshot!(
            "worklist-statements-the-next-source-is-the-first-with-a-due-row-in-any-of-the-three-tables",
            next_due_source_statement(Some(&registration()))
        );
    }

    #[test]
    fn what_is_due_at_a_source_is_read_longest_overdue_first() {
        assert_statement_snapshot!(
            "worklist-statements-the-stale-claims-at-a-source-are-read-with-their-subscription-uri",
            stale_claims_statement(&registration(), 100)
        );
        assert_statement_snapshot!(
            "worklist-statements-the-due-updates-at-a-source-are-read-with-their-subscription-uri",
            due_updates_statement(&registration(), 100)
        );
        assert_statement_snapshot!(
            "worklist-statements-the-due-deletions-at-a-source-are-read-by-the-identifier-of-their-copy",
            due_deletions_statement(&registration(), 100)
        );
    }
}
