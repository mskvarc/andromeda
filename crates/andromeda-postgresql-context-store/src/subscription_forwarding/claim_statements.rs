//! The statements over `forwarded_subscription_placements`, the placements of
//! subscription copies their source has not confirmed.
//!
//! A claim row is keyed like the copy it claims and goes with it. It holds
//! the instant the placement's lease ends, which the database clock sets, so
//! every placement and every pass compares leases against one clock. A claim
//! that names a replacement places another copy beside the recorded one, and
//! settling it puts the other in the record's place.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::{
        attempt_spacing::{due_again, one_more},
        redirect_statements::after_the_step,
    },
    subscription_store::surrogate_key::subscription_key_of,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::subscription_forwarding::{ForwardedSubscriptionPlacements, ForwardedSubscriptionRedirects, ForwardedSubscriptions};
use andromeda_postgresql_seaquery::{
    clock::{now, span_after_transaction_start},
    literal::int_literal,
    scalar_subquery::scalar_subquery,
};
use andromeda_subscription_forwarding::{error::SubscriptionForwardingError, redirect_ledger::DebtKey};
use sea_query::{
    DeleteStatement,
    Expr,
    ExprTrait,
    InsertStatement,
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
use std::time::Duration;

/// Claim the copy of `local` just recorded at `registration` under a lease of
/// `lease`.
///
/// A `local` no subscription carries resolves to NULL, which the key column
/// refuses, so claiming a copy of a missing subscription fails.
pub(crate) fn lease_claim_statement(local: &Identifier, registration: &Identifier, lease: Duration) -> Result<InsertStatement, SubscriptionForwardingError> {
    let mut insert = Query::insert();
    insert
        .into_table(ForwardedSubscriptionPlacements::Table)
        .columns([
            ForwardedSubscriptionPlacements::LocalSubscriptionKey,
            ForwardedSubscriptionPlacements::LeaseUntil,
            ForwardedSubscriptionPlacements::RegistrationId,
        ])
        .values([
            scalar_subquery(subscription_key_of(local)),
            span_after_transaction_start(lease),
            Expr::val(registration.as_str()),
        ])
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
    Ok(insert)
}

/// Claim the placement of `replacement`, written from the state `debt` stands
/// for, in place of the copy of `local` recorded at `registration`, under a lease
/// of `lease`. No row is written when
/// no copy is recorded there or a placement is claimed there already. The copy
/// is read under the lock the claim's reference to it takes, so one removed
/// meanwhile is claimed no replacement for.
pub(crate) fn claim_replacement_statement(
    local: &Identifier,
    registration: &Identifier,
    replacement: &Identifier,
    debt: DebtKey,
    lease: Duration,
) -> Result<InsertStatement, SubscriptionForwardingError> {
    let replaced = Query::select()
        .column(ForwardedSubscriptions::LocalSubscriptionKey)
        .expr(span_after_transaction_start(lease))
        .expr(Expr::val(i64::from(debt)))
        .column(ForwardedSubscriptions::RegistrationId)
        .expr(Expr::val(replacement.as_str()))
        .from(ForwardedSubscriptions::Table)
        .and_where(Expr::col(ForwardedSubscriptions::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptions::RegistrationId).eq(registration.as_str()))
        .lock(LockType::KeyShare)
        .to_owned();
    let mut insert = Query::insert();
    insert
        .into_table(ForwardedSubscriptionPlacements::Table)
        .columns([
            ForwardedSubscriptionPlacements::LocalSubscriptionKey,
            ForwardedSubscriptionPlacements::LeaseUntil,
            ForwardedSubscriptionPlacements::DebtKey,
            ForwardedSubscriptionPlacements::RegistrationId,
            ForwardedSubscriptionPlacements::ReplacementSubscriptionId,
        ])
        .select_from(replaced)
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?
        .on_conflict(
            OnConflict::columns([
                ForwardedSubscriptionPlacements::LocalSubscriptionKey,
                ForwardedSubscriptionPlacements::RegistrationId,
            ])
            .do_nothing()
            .to_owned(),
        );
    Ok(insert)
}

/// Claim every copy at `registration`, just recorded under an identifier no source
/// holds, in place of the claims open there. Each is due at once, since nothing is
/// sending it.
pub(crate) fn claim_moved_copies_statement(registration: &Identifier) -> Result<InsertStatement, SeaQueryError> {
    let copies = Query::select()
        .column(ForwardedSubscriptions::LocalSubscriptionKey)
        .expr(now())
        .column(ForwardedSubscriptions::RegistrationId)
        .from(ForwardedSubscriptions::Table)
        .and_where(Expr::col(ForwardedSubscriptions::RegistrationId).eq(registration.as_str()))
        .order_by(ForwardedSubscriptions::LocalSubscriptionKey, Order::Asc)
        .to_owned();
    let mut insert = Query::insert();
    insert
        .into_table(ForwardedSubscriptionPlacements::Table)
        .columns([
            ForwardedSubscriptionPlacements::LocalSubscriptionKey,
            ForwardedSubscriptionPlacements::LeaseUntil,
            ForwardedSubscriptionPlacements::RegistrationId,
        ])
        .select_from(copies)?
        .on_conflict(
            OnConflict::columns([
                ForwardedSubscriptionPlacements::LocalSubscriptionKey,
                ForwardedSubscriptionPlacements::RegistrationId,
            ])
            .update_columns([
                ForwardedSubscriptionPlacements::LeaseUntil,
                ForwardedSubscriptionPlacements::RefusedSince,
                ForwardedSubscriptionPlacements::DebtKey,
                ForwardedSubscriptionPlacements::Postponements,
                ForwardedSubscriptionPlacements::ReplacementSubscriptionId,
            ])
            .to_owned(),
        );
    Ok(insert)
}

/// The claim of `claimed` as the replacement of the copy of `local` at
/// `registration`, a select of one constant for an existence test or a filter.
pub(crate) fn replacement_claim_select(local: &Identifier, registration: &Identifier, claimed: &Identifier) -> SelectStatement {
    Query::select()
        .expr(int_literal(1))
        .from(ForwardedSubscriptionPlacements::Table)
        .and_where(Expr::col(ForwardedSubscriptionPlacements::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptionPlacements::RegistrationId).eq(registration.as_str()))
        .and_where(Expr::col(ForwardedSubscriptionPlacements::ReplacementSubscriptionId).eq(claimed.as_str()))
        .to_owned()
}

/// Clear the debt the copy of `local` at `registration` was first sent for, when
/// its claim names one. A debt written since carries another key and stands.
pub(crate) fn settle_claimed_debt_statement(local: &Identifier, registration: &Identifier) -> DeleteStatement {
    let sent_for = Query::select()
        .column(ForwardedSubscriptionPlacements::DebtKey)
        .from(ForwardedSubscriptionPlacements::Table)
        .and_where(Expr::col(ForwardedSubscriptionPlacements::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptionPlacements::RegistrationId).eq(registration.as_str()))
        .to_owned();
    Query::delete()
        .from_table(ForwardedSubscriptionRedirects::Table)
        .and_where(Expr::col(ForwardedSubscriptionRedirects::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptionRedirects::RegistrationId).eq(registration.as_str()))
        .and_where(Expr::col(ForwardedSubscriptionRedirects::DebtKey).in_subquery(sent_for))
        .to_owned()
}

/// End the claim of the copy of `local` at `registration`.
pub(crate) fn settle_claim_statement(local: &Identifier, registration: &Identifier) -> DeleteStatement {
    Query::delete()
        .from_table(ForwardedSubscriptionPlacements::Table)
        .and_where(Expr::col(ForwardedSubscriptionPlacements::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptionPlacements::RegistrationId).eq(registration.as_str()))
        .to_owned()
}

/// Put off the placement claimed for `local` at `registration`.
pub(crate) fn postpone_claim_statement(local: &Identifier, registration: &Identifier) -> UpdateStatement {
    Query::update()
        .table(ForwardedSubscriptionPlacements::Table)
        .value(
            ForwardedSubscriptionPlacements::LeaseUntil,
            due_again(ForwardedSubscriptionPlacements::Postponements),
        )
        .value(
            ForwardedSubscriptionPlacements::Postponements,
            one_more(ForwardedSubscriptionPlacements::Postponements),
        )
        .and_where(Expr::col(ForwardedSubscriptionPlacements::LocalSubscriptionKey).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col(ForwardedSubscriptionPlacements::RegistrationId).eq(registration.as_str()))
        .to_owned()
}

/// Put off the placement claimed for `local` at `registration`, whose source
/// refused the copy for a reason that can pass, from now on or as before.
pub(crate) fn postpone_refused_claim_statement(local: &Identifier, registration: &Identifier) -> UpdateStatement {
    postpone_claim_statement(local, registration)
        .value(
            ForwardedSubscriptionPlacements::RefusedSince,
            Expr::col(ForwardedSubscriptionPlacements::RefusedSince).if_null(now()),
        )
        .to_owned()
}

/// Make every placement claimed at `registration` due after the step of its
/// change, as if none had been tried: the source may take now what it refused.
pub(crate) fn reopen_claims_statement(registration: &Identifier) -> UpdateStatement {
    Query::update()
        .table(ForwardedSubscriptionPlacements::Table)
        .value(ForwardedSubscriptionPlacements::LeaseUntil, after_the_step())
        .value(ForwardedSubscriptionPlacements::RefusedSince, SimpleExpr::Keyword(Keyword::Null))
        .value(ForwardedSubscriptionPlacements::Postponements, int_literal(0))
        .and_where(Expr::col(ForwardedSubscriptionPlacements::RegistrationId).eq(registration.as_str()))
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::claim_statements::{
        claim_moved_copies_statement,
        claim_replacement_statement,
        lease_claim_statement,
        postpone_claim_statement,
        postpone_refused_claim_statement,
        reopen_claims_statement,
        settle_claim_statement,
        settle_claimed_debt_statement,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_subscription_forwarding::redirect_ledger::DebtKey;
    use std::time::Duration;

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("a URI")
    }

    fn local() -> Identifier {
        uri("urn:ngsi-ld:Subscription:local")
    }

    fn registration() -> Identifier {
        uri("urn:ngsi-ld:ContextSourceRegistration:b")
    }

    fn replacement() -> Identifier {
        uri("urn:ngsi-ld:Subscription:replacement")
    }

    #[test]
    fn a_claim_holds_a_lease_ending_the_lease_after_now() {
        assert_statement_snapshot!(
            "claim-statements-a-claim-holds-a-lease-ending-the-lease-after-now",
            lease_claim_statement(&local(), &registration(), Duration::from_millis(1500)).expect("the claim builds")
        );
    }

    /// The recorded copy is left as it is, and a placement open there already
    /// keeps its claim.
    #[test]
    fn a_replacement_is_claimed_beside_the_recorded_copy_unless_a_placement_is_open() {
        assert_statement_snapshot!(
            "claim-statements-a-replacement-is-claimed-beside-the-recorded-copy-unless-a-placement-is-open",
            claim_replacement_statement(&local(), &registration(), &replacement(), DebtKey::from(42), Duration::from_secs(60)).expect("the claim builds")
        );
    }

    #[test]
    fn a_settled_copy_loses_its_claim_by_the_key_of_its_local_subscription_and_its_registration() {
        assert_statement_snapshot!(
            "claim-statements-a-settled-copy-loses-its-claim",
            settle_claim_statement(&local(), &registration())
        );
    }

    /// The key the claim names is the one the first send was written for, so a
    /// change written since stays owed.
    #[test]
    fn a_copy_an_earlier_send_left_settles_the_debt_it_was_sent_for() {
        assert_statement_snapshot!(
            "claim-statements-a-copy-an-earlier-send-left-settles-the-debt-it-was-sent-for",
            settle_claimed_debt_statement(&local(), &registration())
        );
    }

    #[test]
    fn the_copies_at_a_moved_registration_are_due_their_placement_at_once() {
        assert_statement_snapshot!(
            "claim-statements-the-copies-at-a-moved-registration-are-due-their-placement-at-once",
            claim_moved_copies_statement(&registration()).expect("the claim builds")
        );
    }

    /// The first refusal is kept, so the placement ends a day after it however
    /// often it was tried.
    #[test]
    fn a_refused_placement_is_put_off_and_keeps_the_instant_of_the_first_refusal() {
        assert_statement_snapshot!(
            "claim-statements-a-refused-placement-is-put-off-and-keeps-the-instant-of-the-first-refusal",
            postpone_refused_claim_statement(&local(), &registration())
        );
    }

    #[test]
    fn a_change_of_the_registration_has_every_placement_there_tried_anew() {
        assert_statement_snapshot!(
            "claim-statements-a-change-of-the-registration-has-every-placement-there-tried-anew",
            reopen_claims_statement(&registration())
        );
    }

    #[test]
    fn a_postponed_placement_is_sent_again_later_with_every_attempt() {
        assert_statement_snapshot!(
            "claim-statements-a-postponed-placement-is-sent-again-later-with-every-attempt",
            postpone_claim_statement(&local(), &registration())
        );
    }
}
