//! The statements that owe the adopted terms to what was placed before their
//! adoption, a page at a time.
//!
//! The companions are taken in the order of their local subscription and the
//! copies in that of their primary key, so a page is a range of an index, and the
//! row of the terms holds where the last one ended. What lies beyond is still to
//! be owed them.

use crate::subscription_forwarding::redirect_statements::subscription_stating_no_split;
use andromeda_postgresql_schema::subscription_forwarding::{ForwardedSubscriptions, SubscriptionPlacementTerms};
use andromeda_postgresql_seaquery::literal::int_literal;
use sea_query::{Alias, Expr, ExprTrait, IntoIden, Keyword, LockType, Order, Query, SelectStatement, SimpleExpr, UpdateStatement};

/// A copy by its primary key: the key of its local subscription and its
/// registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CopyKey<'k> {
    /// The key of the local subscription.
    pub(crate) subscription: i64,
    /// The registration, empty for a key before that of every copy of the
    /// subscription.
    pub(crate) registration: &'k str,
}

/// The primary key of a copy a statement takes under `copy`, for a comparison
/// with that of another.
pub(crate) fn key_of(copy: impl IntoIden) -> SimpleExpr {
    let copy = copy.into_iden();
    Expr::tuple([
        Expr::col((copy.clone(), ForwardedSubscriptions::LocalSubscriptionKey)), // clone: each column names the relation it is read from
        Expr::col((copy, ForwardedSubscriptions::RegistrationId)),
    ])
}

/// `key` for a comparison with the primary key of a copy.
pub(crate) fn key_value(key: CopyKey<'_>) -> SimpleExpr {
    Expr::tuple([Expr::val(key.subscription), Expr::val(key.registration)])
}

/// How far the companions were owed the adopted receiver, and the highest key of
/// a subscription they are owed it for, locked for the transaction that owes it
/// to more. No row is read once every one was.
pub(crate) fn companion_backlog_statement() -> SelectStatement {
    Query::select()
        .columns([SubscriptionPlacementTerms::CompanionsOwedTo, SubscriptionPlacementTerms::LastSubscriptionKey])
        .from(SubscriptionPlacementTerms::Table)
        .and_where(Expr::col(SubscriptionPlacementTerms::CompanionsOwedTo).is_not_null())
        .lock(LockType::Update)
        .to_owned()
}

/// Record that the companions were owed the adopted receiver up to the local
/// subscription of the key `last`, or that every one was.
pub(crate) fn companions_owed_statement(last: Option<i64>) -> UpdateStatement {
    Query::update()
        .table(SubscriptionPlacementTerms::Table)
        .value(
            SubscriptionPlacementTerms::CompanionsOwedTo,
            last.map_or(SimpleExpr::Keyword(Keyword::Null), Expr::val),
        )
        .to_owned()
}

/// How far the copies were owed the adopted terms, as [`CopyKey`] names a copy,
/// the highest key of a local subscription they are owed them for and whether
/// they concern every copy, locked as [`companion_backlog_statement`] does.
pub(crate) fn copy_backlog_statement() -> SelectStatement {
    Query::select()
        .columns([
            SubscriptionPlacementTerms::CopiesOwedTo,
            SubscriptionPlacementTerms::CopiesOwedToRegistrationId,
            SubscriptionPlacementTerms::LastSubscriptionKey,
            SubscriptionPlacementTerms::IsOwedToEveryCopy,
        ])
        .from(SubscriptionPlacementTerms::Table)
        .and_where(Expr::col(SubscriptionPlacementTerms::CopiesOwedTo).is_not_null())
        .lock(LockType::Update)
        .to_owned()
}

/// The primary key of the next `limit` copies after `after`, of the local
/// subscriptions up to the key `last`.
pub(crate) fn next_copies_statement(after: CopyKey<'_>, last: i64, limit: u32) -> SelectStatement {
    Query::select()
        .columns([ForwardedSubscriptions::LocalSubscriptionKey, ForwardedSubscriptions::RegistrationId])
        .from(ForwardedSubscriptions::Table)
        .and_where(key_of(ForwardedSubscriptions::Table).gt(key_value(after)))
        .and_where(Expr::col(ForwardedSubscriptions::LocalSubscriptionKey).lte(last))
        .order_by(ForwardedSubscriptions::LocalSubscriptionKey, Order::Asc)
        .order_by(ForwardedSubscriptions::RegistrationId, Order::Asc)
        .limit(u64::from(limit))
        .to_owned()
}

/// Record that the copies were owed the adopted terms up to `last`, or that every
/// one was.
pub(crate) fn copies_owed_statement(last: Option<CopyKey<'_>>) -> UpdateStatement {
    let null = || SimpleExpr::Keyword(Keyword::Null);
    Query::update()
        .table(SubscriptionPlacementTerms::Table)
        .value(
            SubscriptionPlacementTerms::CopiesOwedTo,
            last.map_or_else(null, |last| Expr::val(last.subscription)),
        )
        .value(
            SubscriptionPlacementTerms::CopiesOwedToRegistrationId,
            last.map_or_else(null, |last| Expr::val(last.registration)),
        )
        .to_owned()
}

/// Whether the copy a read takes under `copy` is still to be owed the adopted
/// terms: they concern it, and it lies beyond the last one that was.
pub(crate) fn is_still_owed_the_terms(copy: &Alias) -> SimpleExpr {
    let owed_to = Expr::tuple([
        Expr::col(SubscriptionPlacementTerms::CopiesOwedTo),
        Expr::col(SubscriptionPlacementTerms::CopiesOwedToRegistrationId).if_null(Expr::val("")),
    ]);
    let backlog = Query::select()
        .expr(int_literal(1))
        .from(SubscriptionPlacementTerms::Table)
        .and_where(key_of(copy.clone()).gt(owed_to)) // clone: each reference to the copy owns its alias
        .and_where(
            Expr::col((copy.clone(), ForwardedSubscriptions::LocalSubscriptionKey)) // clone: each reference to the copy owns its alias
                .lte(Expr::col(SubscriptionPlacementTerms::LastSubscriptionKey)),
        )
        .and_where(Expr::col(SubscriptionPlacementTerms::IsOwedToEveryCopy).or(Expr::exists(subscription_stating_no_split(copy.clone())))) // clone: each reference to the copy owns its alias
        .to_owned();
    Expr::exists(backlog)
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::terms_backlog_statements::{
        CopyKey,
        companion_backlog_statement,
        companions_owed_statement,
        copies_owed_statement,
        copy_backlog_statement,
        next_copies_statement,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;

    /// The copy a page ended with.
    const LAST: CopyKey<'static> = CopyKey {
        subscription: 700,
        registration: "urn:ngsi-ld:ContextSourceRegistration:b",
    };

    #[test]
    fn the_companions_are_owed_the_receiver_from_where_the_last_page_ended() {
        assert_statement_snapshot!(
            "terms-backlog-statements-the-companions-still-to-be-owed-the-receiver-are-read-from-the-terms",
            companion_backlog_statement()
        );
        assert_statement_snapshot!(
            "terms-backlog-statements-the-end-of-a-page-of-companions-is-recorded",
            companions_owed_statement(Some(700))
        );
        assert_statement_snapshot!(
            "terms-backlog-statements-every-companion-was-owed-the-receiver",
            companions_owed_statement(None)
        );
    }

    #[test]
    fn the_copies_are_owed_the_terms_from_where_the_last_page_ended() {
        assert_statement_snapshot!(
            "terms-backlog-statements-the-copies-still-to-be-owed-the-terms-are-read-from-them",
            copy_backlog_statement()
        );
        assert_statement_snapshot!(
            "terms-backlog-statements-the-next-page-of-copies-is-a-range-of-their-primary-key",
            next_copies_statement(LAST, 1_000, 400)
        );
        assert_statement_snapshot!(
            "terms-backlog-statements-the-end-of-a-page-of-copies-is-recorded",
            copies_owed_statement(Some(LAST))
        );
        assert_statement_snapshot!("terms-backlog-statements-every-copy-was-owed-the-terms", copies_owed_statement(None));
    }
}
