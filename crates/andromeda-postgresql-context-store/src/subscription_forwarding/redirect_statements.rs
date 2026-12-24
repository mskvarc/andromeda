//! The statements over the companions and copies owed an update.
//!
//! A companion is owed one, or its creation, while
//! `subscription_companion_redirects` holds a row for its subscription, a copy
//! while `forwarded_subscription_redirects` holds one. Each row
//! holds the key of the change it stands for, which a later change replaces, and
//! the instant the update is next due on the database clock, which every pass
//! and every obligation read compares against. The rows of one change are
//! written in the order of their keys, so two changes never wait on each other's
//! rows.
//!
//! A row references the subscription or copy it is owed to, whose row a deletion
//! or a withdrawal can remove at any time. The rows of a change are read under
//! the lock their reference takes, so one removed meanwhile is owed nothing,
//! where the reference to it would fail the change.

use crate::{
    subscription_forwarding::{
        attempt_spacing::{due_again, one_more},
        terms_backlog_statements::{CopyKey, key_of, key_value},
    },
    subscription_store::surrogate_key::subscription_key_of,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::{
    subscription_forwarding::{ForwardedSubscriptionRedirects, ForwardedSubscriptions, SubscriptionCompanionRedirects, SubscriptionCompanions},
    subscriptions::Subscriptions,
};
use andromeda_postgresql_seaquery::{clock::span_after_transaction_start, literal::int_literal};
use andromeda_subscription_forwarding::{redirect_ledger::DebtKey, update_retry::UPDATE_RETRY};
use sea_query::{
    Alias,
    DeleteStatement,
    Expr,
    ExprTrait,
    InsertStatement,
    IntoIden,
    JoinType,
    Keyword,
    LockType,
    OnConflict,
    Order,
    Query,
    SelectStatement,
    SimpleExpr,
    UpdateStatement,
    error::Error as SeaQueryError,
};

/// The alias a read takes the owing rows under.
pub(crate) const OWING: &str = "o";

/// The alias a read joins `subscriptions` under for a subscription's URI.
const SUBSCRIPTION: &str = "s";

/// The change that puts companions behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompanionChange<'c> {
    /// The local subscription of this surrogate key was created or updated.
    Written(i64),
    /// The local subscriptions of these surrogate keys expired.
    Expired(&'c [i64]),
    /// Another receiver was adopted, which every companion notifies: a page of
    /// them.
    Receiver(CompanionPage),
}

/// A page of the companions in the order of their local subscriptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CompanionPage {
    /// The key of the local subscription the page begins after.
    pub(crate) after: i64,
    /// The highest key of a local subscription it may hold.
    pub(crate) last: i64,
    /// How many companions it holds at most.
    pub(crate) limit: u32,
}

/// The change that puts copies behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyChange<'c> {
    /// The local subscription of this surrogate key was updated.
    Subscription(i64),
    /// The registration the copies are held at was updated.
    Registration(&'c Identifier),
    /// Other terms were adopted, which concern these copies.
    Terms(CopyPage<'c>),
}

/// The copies after one and up to another in the order of their primary key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CopyPage<'c> {
    /// The copy the page begins after.
    pub(crate) after: CopyKey<'c>,
    /// The last copy of the page.
    pub(crate) last: CopyKey<'c>,
    /// Which of them the terms concern.
    pub(crate) concerned: ConcernedCopies,
}

/// Which copies a change of the terms concerns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConcernedCopies {
    /// Every one, as another receiver does.
    All,
    /// The ones whose subscription leaves `splitEntities` to the default.
    FollowingTheDefault,
}

/// The instant an update a step is about to send is due at the latest: the
/// step's own attempt comes first, and the background pass takes the update up
/// when the step was cut off.
pub(crate) fn after_the_step() -> SimpleExpr {
    span_after_transaction_start(UPDATE_RETRY.first())
}

/// The companion linked to the local subscription a read names, a select of one
/// constant for an existence test.
fn linked_companion() -> SelectStatement {
    Query::select()
        .expr(int_literal(1))
        .from(SubscriptionCompanions::Table)
        .and_where(
            Expr::col((SubscriptionCompanions::Table, SubscriptionCompanions::LocalSubscriptionKey))
                .equals((Subscriptions::Table, Subscriptions::SubscriptionKey)),
        )
        .to_owned()
}

/// Owe an update to the companion of every local subscription `change` puts
/// behind, due at `due`, in place of the one it is owed.
///
/// A subscription that is written takes part in distributed operations unless it
/// is `localOnly` (clause 5.8.1.4), so it is owed its companion whether or not
/// one is linked. One that is `localOnly` is owed only the withdrawal of the
/// companion it has.
pub(crate) fn owe_companions_statement(change: CompanionChange<'_>, due: SimpleExpr) -> Result<InsertStatement, SeaQueryError> {
    let key = (Subscriptions::Table, Subscriptions::SubscriptionKey);
    let mut companions = Query::select();
    companions
        .column(key)
        .expr(due)
        .from(Subscriptions::Table)
        .order_by(key, Order::Asc)
        .lock(LockType::KeyShare);
    match change {
        CompanionChange::Written(subscription) => companions.and_where(Expr::col(key).eq(subscription)).and_where(
            Expr::col((Subscriptions::Table, Subscriptions::LocalOnly))
                .is_not(true)
                .or(Expr::exists(linked_companion())),
        ),
        CompanionChange::Expired(subscriptions) => companions
            .and_where(Expr::col(key).is_in(subscriptions.iter().copied()))
            .and_where(Expr::exists(linked_companion())),
        CompanionChange::Receiver(page) => companions
            .and_where(Expr::col(key).gt(page.after))
            .and_where(Expr::col(key).lte(page.last))
            .and_where(Expr::exists(linked_companion()))
            .limit(u64::from(page.limit)),
    };
    let mut insert = Query::insert();
    insert
        .into_table(SubscriptionCompanionRedirects::Table)
        .columns([
            SubscriptionCompanionRedirects::LocalSubscriptionKey,
            SubscriptionCompanionRedirects::RedirectDueAt,
        ])
        .select_from(companions)?
        .on_conflict(
            OnConflict::column(SubscriptionCompanionRedirects::LocalSubscriptionKey)
                .update_columns([
                    SubscriptionCompanionRedirects::DebtKey,
                    SubscriptionCompanionRedirects::RedirectDueAt,
                    SubscriptionCompanionRedirects::Postponements,
                ])
                .to_owned(),
        );
    Ok(insert)
}

/// Owe an update to every copy `change` puts behind, due at `due`, in place of
/// the one it is owed. A copy whose placement is still claimed is owed it as
/// well, since its source may hold what was sent before the change.
pub(crate) fn owe_copies_statement(change: CopyChange<'_>, due: SimpleExpr) -> Result<InsertStatement, SeaQueryError> {
    let mut copies = Query::select();
    copies
        .column((ForwardedSubscriptions::Table, ForwardedSubscriptions::LocalSubscriptionKey))
        .expr(due)
        .column((ForwardedSubscriptions::Table, ForwardedSubscriptions::RegistrationId))
        .from(ForwardedSubscriptions::Table)
        .order_by((ForwardedSubscriptions::Table, ForwardedSubscriptions::LocalSubscriptionKey), Order::Asc)
        .order_by((ForwardedSubscriptions::Table, ForwardedSubscriptions::RegistrationId), Order::Asc)
        .lock(LockType::KeyShare);
    match change {
        CopyChange::Subscription(key) => {
            copies.and_where(Expr::col((ForwardedSubscriptions::Table, ForwardedSubscriptions::LocalSubscriptionKey)).eq(key));
        }
        CopyChange::Registration(registration) => {
            copies.and_where(Expr::col((ForwardedSubscriptions::Table, ForwardedSubscriptions::RegistrationId)).eq(registration.as_str()));
        }
        CopyChange::Terms(page) => {
            copies
                .and_where(key_of(ForwardedSubscriptions::Table).gt(key_value(page.after)))
                .and_where(key_of(ForwardedSubscriptions::Table).lte(key_value(page.last)));
            match page.concerned {
                ConcernedCopies::All => {}
                ConcernedCopies::FollowingTheDefault => {
                    copies.and_where(Expr::exists(subscription_stating_no_split(ForwardedSubscriptions::Table)));
                }
            }
        }
    }
    let mut insert = Query::insert();
    insert
        .into_table(ForwardedSubscriptionRedirects::Table)
        .columns([
            ForwardedSubscriptionRedirects::LocalSubscriptionKey,
            ForwardedSubscriptionRedirects::RedirectDueAt,
            ForwardedSubscriptionRedirects::RegistrationId,
        ])
        .select_from(copies)?
        .on_conflict(
            OnConflict::columns([
                ForwardedSubscriptionRedirects::LocalSubscriptionKey,
                ForwardedSubscriptionRedirects::RegistrationId,
            ])
            .update_columns([
                ForwardedSubscriptionRedirects::DebtKey,
                ForwardedSubscriptionRedirects::RedirectDueAt,
                ForwardedSubscriptionRedirects::Postponements,
            ])
            .to_owned(),
        );
    Ok(insert)
}

/// The local subscription of the copy a statement takes under `copy`, when it
/// states no `splitEntities`.
pub(crate) fn subscription_stating_no_split(copy: impl IntoIden) -> SelectStatement {
    Query::select()
        .expr(int_literal(1))
        .from(Subscriptions::Table)
        .and_where(Expr::col((Subscriptions::Table, Subscriptions::SubscriptionKey)).equals((copy.into_iden(), ForwardedSubscriptions::LocalSubscriptionKey)))
        .and_where(Expr::col((Subscriptions::Table, Subscriptions::SplitEntities)).is_null())
        .to_owned()
}

/// The URI of up to `limit` local subscriptions whose companion's update is
/// due, the longest overdue first, served by
/// `idx_subscription_companion_redirects_redirect_due_at`.
pub(crate) fn overdue_companions_statement(limit: u32) -> SelectStatement {
    let owing = Alias::new(OWING);
    let subscription = Alias::new(SUBSCRIPTION);
    Query::select()
        .column((subscription.clone(), Subscriptions::Id))
        .from_as(SubscriptionCompanionRedirects::Table, owing.clone())
        .join_as(
            JoinType::InnerJoin,
            Subscriptions::Table,
            subscription.clone(),
            Expr::col((subscription, Subscriptions::SubscriptionKey)).equals((owing.clone(), SubscriptionCompanionRedirects::LocalSubscriptionKey)),
        )
        .and_where(Expr::col((owing.clone(), SubscriptionCompanionRedirects::RedirectDueAt)).lte(Expr::current_timestamp()))
        .order_by((owing, SubscriptionCompanionRedirects::RedirectDueAt), Order::Asc)
        .limit(u64::from(limit))
        .to_owned()
}

/// Clear the debt `debt` of the companion of `local`. A debt a later change
/// wrote carries another key and stands.
pub(crate) fn companion_updated_statement(local: &Identifier, debt: DebtKey) -> DeleteStatement {
    Query::delete()
        .from_table(SubscriptionCompanionRedirects::Table)
        .and_where(Expr::col(SubscriptionCompanionRedirects::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(SubscriptionCompanionRedirects::DebtKey).eq(i64::from(debt)))
        .to_owned()
}

/// Clear the debt `debt` of the copy of `local` at `registration`. A debt a
/// later change wrote carries another key and stands.
pub(crate) fn copy_updated_statement(local: &Identifier, registration: &Identifier, debt: DebtKey) -> DeleteStatement {
    Query::delete()
        .from_table(ForwardedSubscriptionRedirects::Table)
        .and_where(Expr::col(ForwardedSubscriptionRedirects::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptionRedirects::RegistrationId).eq(registration.as_str()))
        .and_where(Expr::col(ForwardedSubscriptionRedirects::DebtKey).eq(i64::from(debt)))
        .to_owned()
}

/// Put off the update the companion of `local` is owed.
pub(crate) fn postpone_companion_statement(local: &Identifier) -> UpdateStatement {
    Query::update()
        .table(SubscriptionCompanionRedirects::Table)
        .value(
            SubscriptionCompanionRedirects::RedirectDueAt,
            due_again(SubscriptionCompanionRedirects::Postponements),
        )
        .value(
            SubscriptionCompanionRedirects::Postponements,
            one_more(SubscriptionCompanionRedirects::Postponements),
        )
        .and_where(Expr::col(SubscriptionCompanionRedirects::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .to_owned()
}

/// Put off the update the copy of `local` at `registration` is owed.
pub(crate) fn postpone_copy_statement(local: &Identifier, registration: &Identifier) -> UpdateStatement {
    Query::update()
        .table(ForwardedSubscriptionRedirects::Table)
        .value(
            ForwardedSubscriptionRedirects::RedirectDueAt,
            due_again(ForwardedSubscriptionRedirects::Postponements),
        )
        .value(
            ForwardedSubscriptionRedirects::Postponements,
            one_more(ForwardedSubscriptionRedirects::Postponements),
        )
        .and_where(Expr::col(ForwardedSubscriptionRedirects::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptionRedirects::RegistrationId).eq(registration.as_str()))
        .to_owned()
}

/// Leave the update `debt` owes the copy of `local` at `registration` without an
/// instant it is due at. A debt a later change wrote carries another key and
/// keeps its own.
pub(crate) fn suspend_copy_statement(local: &Identifier, registration: &Identifier, debt: DebtKey) -> UpdateStatement {
    Query::update()
        .table(ForwardedSubscriptionRedirects::Table)
        .value(ForwardedSubscriptionRedirects::RedirectDueAt, SimpleExpr::Keyword(Keyword::Null))
        .and_where(Expr::col(ForwardedSubscriptionRedirects::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptionRedirects::RegistrationId).eq(registration.as_str()))
        .and_where(Expr::col(ForwardedSubscriptionRedirects::DebtKey).eq(i64::from(debt)))
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::{
        redirect_statements::{
            CompanionChange,
            CompanionPage,
            ConcernedCopies,
            CopyChange,
            CopyPage,
            after_the_step,
            companion_updated_statement,
            copy_updated_statement,
            overdue_companions_statement,
            owe_companions_statement,
            owe_copies_statement,
            postpone_companion_statement,
            postpone_copy_statement,
            suspend_copy_statement,
        },
        terms_backlog_statements::CopyKey,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, clock::now};
    use andromeda_subscription_forwarding::redirect_ledger::DebtKey;

    fn local() -> Identifier {
        "urn:ngsi-ld:Subscription:local".parse().expect("a URI")
    }

    fn registration() -> Identifier {
        "urn:ngsi-ld:ContextSourceRegistration:b".parse().expect("a URI")
    }

    /// The copies between two of them that `concerned` picks.
    fn page_concerning(concerned: ConcernedCopies) -> CopyPage<'static> {
        CopyPage {
            after: CopyKey {
                subscription: 7,
                registration: "urn:ngsi-ld:ContextSourceRegistration:b",
            },
            last: CopyKey {
                subscription: 9,
                registration: "urn:ngsi-ld:ContextSourceRegistration:a",
            },
            concerned,
        }
    }

    /// Every companion notifies the receiver, so another one is owed to each, a
    /// page at a time in the order of their subscriptions.
    #[test]
    fn another_receiver_owes_an_update_from_now_to_the_companions_after_the_last_page() {
        assert_statement_snapshot!(
            "redirect-statements-another-receiver-owes-an-update-from-now-to-the-companions-after-the-last-page",
            owe_companions_statement(
                CompanionChange::Receiver(CompanionPage {
                    after: 700,
                    last: 1_000,
                    limit: 100
                }),
                now()
            )
            .expect("the statement builds")
        );
    }

    /// A debt a later change finds takes the key of that change, so what settles
    /// the earlier one leaves it standing. A subscription without a companion is
    /// owed one unless it is `localOnly`.
    #[test]
    fn a_written_subscription_is_owed_its_companion_in_place_of_what_it_was_owed() {
        assert_statement_snapshot!(
            "redirect-statements-a-written-subscription-is-owed-its-companion-in-place-of-what-it-was-owed",
            owe_companions_statement(CompanionChange::Written(7), after_the_step()).expect("the statement builds")
        );
    }

    #[test]
    fn an_expired_subscription_is_owed_the_withdrawal_of_the_companion_it_has() {
        assert_statement_snapshot!(
            "redirect-statements-an-expired-subscription-is-owed-the-withdrawal-of-the-companion-it-has",
            owe_companions_statement(CompanionChange::Expired(&[7, 8]), after_the_step()).expect("the statement builds")
        );
    }

    #[test]
    fn an_update_of_a_subscription_is_owed_to_every_copy_of_it() {
        assert_statement_snapshot!(
            "redirect-statements-an-update-of-a-subscription-is-owed-to-every-copy-of-it",
            owe_copies_statement(CopyChange::Subscription(7), after_the_step()).expect("the statement builds")
        );
    }

    #[test]
    fn an_update_of_a_registration_is_owed_to_every_copy_held_at_its_source() {
        assert_statement_snapshot!(
            "redirect-statements-an-update-of-a-registration-is-owed-to-every-copy-held-at-its-source",
            owe_copies_statement(CopyChange::Registration(&registration()), after_the_step()).expect("the statement builds")
        );
    }

    /// A copy whose claim is open is owed it as well: its source may hold what
    /// was sent under the terms before.
    #[test]
    fn other_terms_owe_an_update_from_now_to_the_copies_of_a_page() {
        assert_statement_snapshot!(
            "redirect-statements-other-terms-owe-an-update-from-now-to-the-copies-of-a-page",
            owe_copies_statement(CopyChange::Terms(page_concerning(ConcernedCopies::All)), now()).expect("the statement builds")
        );
    }

    /// A subscription that states `splitEntities` has its copies carry its
    /// filters or not whatever the deployment defaults the member to.
    #[test]
    fn another_split_default_is_owed_to_the_copies_of_a_page_whose_subscription_states_none() {
        assert_statement_snapshot!(
            "redirect-statements-another-split-default-is-owed-to-the-copies-of-a-page-whose-subscription-states-none",
            owe_copies_statement(CopyChange::Terms(page_concerning(ConcernedCopies::FollowingTheDefault)), now()).expect("the statement builds")
        );
    }

    #[test]
    fn the_overdue_companions_are_read_with_their_subscription_uri_longest_overdue_first() {
        assert_statement_snapshot!(
            "redirect-statements-the-overdue-companions-are-read-with-their-subscription-uri-longest-overdue-first",
            overdue_companions_statement(100)
        );
    }

    /// The key is part of the match, so the acceptance of an update clears the
    /// debt it was written for and none a later change wrote.
    #[test]
    fn an_update_taken_clears_the_debt_it_was_written_for_alone() {
        assert_statement_snapshot!(
            "redirect-statements-a-companion-updated-loses-the-debt-its-update-was-written-for",
            companion_updated_statement(&local(), DebtKey::from(42))
        );
        assert_statement_snapshot!(
            "redirect-statements-a-copy-updated-loses-the-debt-its-update-was-written-for",
            copy_updated_statement(&local(), &registration(), DebtKey::from(42))
        );
    }

    /// The delay is read from the attempts the row counts, a minute after the
    /// first and an hour at most.
    #[test]
    fn a_postponed_update_falls_due_later_with_every_attempt() {
        assert_statement_snapshot!(
            "redirect-statements-a-postponed-companion-falls-due-later-with-every-attempt",
            postpone_companion_statement(&local())
        );
        assert_statement_snapshot!(
            "redirect-statements-a-postponed-copy-falls-due-later-with-every-attempt",
            postpone_copy_statement(&local(), &registration())
        );
    }

    #[test]
    fn a_suspended_update_has_no_instant_it_is_due_at() {
        assert_statement_snapshot!(
            "redirect-statements-a-suspended-update-has-no-instant-it-is-due-at",
            suspend_copy_statement(&local(), &registration(), DebtKey::from(42))
        );
    }
}
