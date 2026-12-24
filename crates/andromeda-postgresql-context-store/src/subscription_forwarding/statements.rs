//! The statements over `forwarded_subscriptions`, and what the claims and the
//! debts say of the copies it holds.
//!
//! The table holds a subscription by its `subscriptions` surrogate key while
//! the broker names it by its URI, so each statement resolves the key itself.
//! A write and a filter look it up by URI in a subquery, and a read that
//! returns a subscription joins `subscriptions` for its URI. No caller spends
//! a round trip on the lookup.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::{claim_statements::replacement_claim_select, terms_backlog_statements::is_still_owed_the_terms},
    subscription_store::surrogate_key::subscription_key_of,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::{
    csr::Csr,
    subscription_forwarding::{ForwardedSubscriptionPlacements, ForwardedSubscriptionRedirects, ForwardedSubscriptions},
    subscriptions::Subscriptions,
};
use andromeda_postgresql_seaquery::literal::int_literal;
use andromeda_subscription_forwarding::{copy_members::CopyMember, error::SubscriptionForwardingError};
use enumset::EnumSet;
use sea_query::{Alias, Condition, Expr, ExprTrait, InsertStatement, JoinType, LockType, OnConflict, Query, SelectStatement, SimpleExpr, UpdateStatement};

/// The alias a read takes the mapping table under.
const MAPPING: &str = "m";

/// The alias a read joins `subscriptions` under for a subscription's URI.
const SUBSCRIPTION: &str = "s";

/// The alias a read joins the debts under.
const DEBT: &str = "o";

/// The alias a read joins the claims under.
const CLAIM: &str = "c";

/// Record `remote` as the copy of `local` at `registration` unless one is
/// recorded there already.
///
/// No row is inserted when a copy of `local` at the registration is recorded
/// already, or when `local` or the registration does not exist. The two rows
/// are locked against an update, so the statement waits for one being committed,
/// and one that starts later finds the copy recorded and owes it the change. A
/// copy written from what is read once this has committed so never misses an
/// update without being owed it.
pub(crate) fn record_absent_copy_statement(
    local: &Identifier,
    registration: &Identifier,
    remote: &Identifier,
) -> Result<InsertStatement, SubscriptionForwardingError> {
    let held = Query::select()
        .column((Subscriptions::Table, Subscriptions::SubscriptionKey))
        .column((Csr::Table, Csr::Id))
        .expr(Expr::val(remote.as_str()))
        .from(Subscriptions::Table)
        .join(JoinType::InnerJoin, Csr::Table, Expr::col((Csr::Table, Csr::Id)).eq(registration.as_str()))
        .and_where(Expr::col((Subscriptions::Table, Subscriptions::Id)).eq(local.as_str()))
        .lock(LockType::Share)
        .to_owned();
    let mut insert = Query::insert();
    insert
        .into_table(ForwardedSubscriptions::Table)
        .columns([
            ForwardedSubscriptions::LocalSubscriptionKey,
            ForwardedSubscriptions::RegistrationId,
            ForwardedSubscriptions::RemoteSubscriptionId,
        ])
        .select_from(held)
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?
        .on_conflict(
            OnConflict::columns([ForwardedSubscriptions::LocalSubscriptionKey, ForwardedSubscriptions::RegistrationId])
                .do_nothing()
                .to_owned(),
        );
    Ok(insert)
}

/// Put the copy of `local` at `registration` claimed as `claimed` under the
/// identifier `assigned`, holding `held` when that is known. The claimed copy is
/// the recorded one or the one claimed to take its place, and no row matches
/// when neither is recorded any more.
pub(crate) fn settle_copy_statement(
    local: &Identifier,
    registration: &Identifier,
    claimed: &Identifier,
    assigned: &Identifier,
    held: Option<EnumSet<CopyMember>>,
) -> UpdateStatement {
    Query::update()
        .table(ForwardedSubscriptions::Table)
        .value(ForwardedSubscriptions::RemoteSubscriptionId, assigned.as_str())
        .value(ForwardedSubscriptions::HeldMembers, stored_members(held))
        .and_where(Expr::col(ForwardedSubscriptions::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptions::RegistrationId).eq(registration.as_str()))
        .cond_where(
            Condition::any()
                .add(Expr::col(ForwardedSubscriptions::RemoteSubscriptionId).eq(claimed.as_str()))
                .add(Expr::exists(replacement_claim_select(local, registration, claimed))),
        )
        .to_owned()
}

/// Record that the source of the copy of `local` at `registration` may hold
/// `members`.
pub(crate) fn hold_members_statement(local: &Identifier, registration: &Identifier, members: EnumSet<CopyMember>) -> UpdateStatement {
    Query::update()
        .table(ForwardedSubscriptions::Table)
        .value(ForwardedSubscriptions::HeldMembers, stored_members(Some(members)))
        .and_where(Expr::col(ForwardedSubscriptions::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptions::RegistrationId).eq(registration.as_str()))
        .to_owned()
}

/// `members` as the column holds them, NULL when they are not known.
fn stored_members(members: Option<EnumSet<CopyMember>>) -> SimpleExpr {
    Expr::val(members.map(|members| members.iter().map(|member| member.to_string()).collect::<Vec<String>>()))
}

/// The remote identifier of the copy of `local` at `registration`, the members
/// its source may hold, the key of the debt it owes, the registration of the
/// claim open for it, the replacement that claim names and since when the source
/// has refused the claimed copy, each NULL when there is none.
pub(crate) fn copy_at_statement(local: &Identifier, registration: &Identifier) -> SelectStatement {
    let copy = Alias::new(MAPPING);
    let claim = Alias::new(CLAIM);
    let mut select = Query::select();
    select
        .column((copy.clone(), ForwardedSubscriptions::RemoteSubscriptionId))
        .column((copy.clone(), ForwardedSubscriptions::HeldMembers))
        .from_as(ForwardedSubscriptions::Table, copy.clone());
    select_debt(&mut select);
    select
        .expr_as(
            Expr::col((claim.clone(), ForwardedSubscriptionPlacements::RegistrationId)),
            Alias::new("claimed_at"),
        )
        .column((claim.clone(), ForwardedSubscriptionPlacements::ReplacementSubscriptionId))
        .column((claim.clone(), ForwardedSubscriptionPlacements::RefusedSince))
        .join_as(
            JoinType::LeftJoin,
            ForwardedSubscriptionPlacements::Table,
            claim.clone(),
            Expr::col((claim.clone(), ForwardedSubscriptionPlacements::LocalSubscriptionKey))
                .equals((copy.clone(), ForwardedSubscriptions::LocalSubscriptionKey))
                .and(Expr::col((claim, ForwardedSubscriptionPlacements::RegistrationId)).equals((copy.clone(), ForwardedSubscriptions::RegistrationId))),
        )
        .and_where(Expr::col((copy.clone(), ForwardedSubscriptions::LocalSubscriptionKey)).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col((copy, ForwardedSubscriptions::RegistrationId)).eq(registration.as_str()))
        .to_owned()
}

/// Read, beside the copies a read takes under `m`, the key of the debt each
/// owes, NULL for one that owes none: whether a copy is owed an update is asked
/// here alone.
fn select_debt(copies: &mut SelectStatement) {
    let copy = Alias::new(MAPPING);
    let debt = Alias::new(DEBT);
    copies.column((debt.clone(), ForwardedSubscriptionRedirects::DebtKey)).join_as(
        JoinType::LeftJoin,
        ForwardedSubscriptionRedirects::Table,
        debt.clone(),
        Expr::col((debt.clone(), ForwardedSubscriptionRedirects::LocalSubscriptionKey))
            .equals((copy.clone(), ForwardedSubscriptions::LocalSubscriptionKey))
            .and(Expr::col((debt, ForwardedSubscriptionRedirects::RegistrationId)).equals((copy, ForwardedSubscriptions::RegistrationId))),
    );
}

/// The local subscription URI and sending registration of the copy whose remote
/// identifier is `remote_subscription`, and whether its own placement is claimed:
/// a claim that names a replacement is for another copy.
pub(crate) fn notifying_copy_statement(remote_subscription: &Identifier) -> SelectStatement {
    let claimed = Query::select()
        .expr(int_literal(1))
        .from(ForwardedSubscriptionPlacements::Table)
        .and_where(claim_of(&Alias::new(MAPPING)))
        .and_where(Expr::col(ForwardedSubscriptionPlacements::ReplacementSubscriptionId).is_null())
        .to_owned();
    notifying(
        Expr::col((Alias::new(MAPPING), ForwardedSubscriptions::RemoteSubscriptionId)).eq(remote_subscription.as_str()),
        Expr::exists(claimed),
    )
}

/// As [`notifying_copy_statement`] for a copy claimed as `replacement` in place
/// of the recorded one, whose source notifies under it before the claim is
/// settled.
pub(crate) fn notifying_replacement_statement(replacement: &Identifier) -> SelectStatement {
    let claimed = Query::select()
        .expr(int_literal(1))
        .from(ForwardedSubscriptionPlacements::Table)
        .and_where(Expr::col(ForwardedSubscriptionPlacements::ReplacementSubscriptionId).eq(replacement.as_str()))
        .and_where(claim_of(&Alias::new(MAPPING)))
        .to_owned();
    notifying(Expr::exists(claimed), Expr::val(true))
}

/// Whether a claim is the one of the copy an enclosing read takes under `copy`.
fn claim_of(copy: &Alias) -> SimpleExpr {
    Expr::col((ForwardedSubscriptionPlacements::Table, ForwardedSubscriptionPlacements::LocalSubscriptionKey))
        .equals((copy.clone(), ForwardedSubscriptions::LocalSubscriptionKey)) // clone: each reference to the copy owns its alias
        .and(
            Expr::col((ForwardedSubscriptionPlacements::Table, ForwardedSubscriptionPlacements::RegistrationId))
                .equals((copy.clone(), ForwardedSubscriptions::RegistrationId)), // clone: each reference to the copy owns its alias
        )
}

/// The copy `named` picks, as a notification of it is routed, and whether it is
/// `claimed`.
fn notifying(named: SimpleExpr, claimed: SimpleExpr) -> SelectStatement {
    let copy = Alias::new(MAPPING);
    let local = Alias::new(SUBSCRIPTION);
    Query::select()
        .column((local.clone(), Subscriptions::Id))
        .column((copy.clone(), ForwardedSubscriptions::RegistrationId))
        .expr_as(claimed, Alias::new("is_claimed"))
        .from_as(ForwardedSubscriptions::Table, copy.clone())
        .join_as(
            JoinType::InnerJoin,
            Subscriptions::Table,
            local.clone(),
            Expr::col((local, Subscriptions::SubscriptionKey)).equals((copy, ForwardedSubscriptions::LocalSubscriptionKey)),
        )
        .and_where(named)
        .to_owned()
}

/// The key of the debt the copy whose remote identifier is
/// `remote_subscription` owes, NULL when it owes none, and whether it is still to
/// be owed the adopted terms.
pub(crate) fn standing_statement(remote_subscription: &Identifier) -> SelectStatement {
    let copy = Alias::new(MAPPING);
    let mut select = Query::select();
    select
        .from_as(ForwardedSubscriptions::Table, copy.clone())
        .and_where(Expr::col((copy.clone(), ForwardedSubscriptions::RemoteSubscriptionId)).eq(remote_subscription.as_str())); // clone: each reference to the copy owns its alias
    select_debt(&mut select);
    select.expr_as(is_still_owed_the_terms(&copy), Alias::new("is_still_owed_the_terms")).to_owned()
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::statements::{
        copy_at_statement,
        hold_members_statement,
        notifying_copy_statement,
        notifying_replacement_statement,
        record_absent_copy_statement,
        settle_copy_statement,
        standing_statement,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_subscription_forwarding::copy_members::CopyMember;

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("a URI")
    }

    fn local() -> Identifier {
        uri("urn:ngsi-ld:Subscription:local")
    }

    fn registration() -> Identifier {
        uri("urn:ngsi-ld:ContextSourceRegistration:b")
    }

    /// Both rows are locked, so an update of either being committed is waited
    /// for, and one that starts later finds the copy and owes it the change.
    #[test]
    fn an_absent_copy_is_recorded_under_locks_on_its_subscription_and_registration() {
        assert_statement_snapshot!(
            "forwarding-statements-an-absent-copy-is-recorded-under-locks-on-its-subscription-and-registration",
            record_absent_copy_statement(&local(), &registration(), &uri("urn:ngsi-ld:Subscription:minted")).expect("the record builds")
        );
    }

    /// The claimed identifier is part of the match, so a source's answer to a
    /// copy that was withdrawn or replaced meanwhile settles nothing.
    #[test]
    fn a_settled_copy_goes_under_the_identifier_its_source_assigned() {
        assert_statement_snapshot!(
            "forwarding-statements-a-settled-copy-goes-under-the-identifier-its-source-assigned",
            settle_copy_statement(
                &local(),
                &registration(),
                &uri("urn:ngsi-ld:Subscription:claimed"),
                &uri("urn:ngsi-ld:Subscription:assigned"),
                Some(CopyMember::Q | CopyMember::ExpiresAt)
            )
        );
    }

    #[test]
    fn the_members_a_source_may_hold_are_stored_by_name() {
        assert_statement_snapshot!(
            "forwarding-statements-the-members-a-source-may-hold-are-stored-by-name",
            hold_members_statement(&local(), &registration(), CopyMember::GeoQ | CopyMember::Throttling)
        );
    }

    #[test]
    fn a_copy_is_read_with_its_debt_and_its_claim() {
        assert_statement_snapshot!(
            "forwarding-statements-a-copy-is-read-with-its-debt-and-its-claim",
            copy_at_statement(&local(), &registration())
        );
    }

    /// A notification of the recorded copy is routed by the identifier it is
    /// keyed by, and one of a copy claimed to take its place by its claim.
    #[test]
    fn an_inbound_notification_is_routed_by_the_remote_identifier_of_its_copy() {
        assert_statement_snapshot!(
            "forwarding-statements-an-inbound-notification-is-routed-by-the-remote-identifier-of-its-copy",
            notifying_copy_statement(&uri("urn:ngsi-ld:Subscription:remote"))
        );
        assert_statement_snapshot!(
            "forwarding-statements-an-inbound-notification-of-a-replacement-is-routed-by-its-claim",
            notifying_replacement_statement(&uri("urn:ngsi-ld:Subscription:replacement"))
        );
    }

    #[test]
    fn the_standing_of_a_copy_is_the_debt_it_owes_or_is_still_to_be_owed() {
        assert_statement_snapshot!(
            "forwarding-statements-the-standing-of-a-copy-is-the-debt-it-owes-or-is-still-to-be-owed",
            standing_statement(&uri("urn:ngsi-ld:Subscription:remote"))
        );
    }
}
