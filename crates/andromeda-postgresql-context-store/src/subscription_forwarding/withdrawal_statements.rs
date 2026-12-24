//! The statements over `withdrawn_subscription_copies`, the copies owed their
//! deletion at a context source.

use crate::{
    subscription_forwarding::{
        attempt_spacing::{due_again, one_more},
        copy_identifiers::{CopySelection, RegistrationSelection, identifiers_statement},
        redirect_statements::after_the_step,
    },
    subscription_store::surrogate_key::subscription_key_of,
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, ngsi_ld_urn::SubscriptionId};
use andromeda_postgresql_schema::{
    csr::Csr,
    subscription_forwarding::{ForwardedSubscriptionPlacements, ForwardedSubscriptions, WithdrawnSubscriptionCopies},
};
use andromeda_postgresql_seaquery::{clock::span_after_transaction_start, conflict_image::Excluded, literal::int_literal};
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use andromeda_subscription_forwarding::withdrawal_ledger::CopyArrival;
use sea_query::{
    Alias,
    DeleteStatement,
    Expr,
    ExprTrait,
    Func,
    InsertStatement,
    JoinType,
    Keyword,
    OnConflict,
    Query,
    SelectStatement,
    SimpleExpr,
    UpdateStatement,
    error::Error as SeaQueryError,
};

/// The alias the copies to withdraw are read under.
const COPIES: &str = "copies";

/// Owe each copy `withdrawn` reads, by its registration, its remote identifier,
/// the instant its deletion is due and the one until which it may still be on its
/// way, that deletion. `already_owed` says what becomes of one owed it already.
fn owe(withdrawn: SelectStatement, already_owed: OnConflict) -> Result<InsertStatement, SeaQueryError> {
    let mut insert = Query::insert();
    insert
        .into_table(WithdrawnSubscriptionCopies::Table)
        .columns([
            WithdrawnSubscriptionCopies::RegistrationId,
            WithdrawnSubscriptionCopies::RemoteSubscriptionId,
            WithdrawnSubscriptionCopies::WithdrawalDueAt,
            WithdrawnSubscriptionCopies::MayArriveUntil,
        ])
        .select_from(withdrawn)?
        .on_conflict(already_owed);
    Ok(insert)
}

/// Leave a copy that is owed its deletion already as it is.
fn left_as_owed() -> OnConflict {
    OnConflict::column(WithdrawnSubscriptionCopies::RemoteSubscriptionId).do_nothing().to_owned()
}

/// Have a copy that is owed its deletion already taken to be on its way until the
/// later of the two instants. `GREATEST` ignores the NULL of one that is not.
fn awaited_longer() -> OnConflict {
    let until = WithdrawnSubscriptionCopies::MayArriveUntil;
    OnConflict::column(WithdrawnSubscriptionCopies::RemoteSubscriptionId)
        .value(
            until,
            Func::greatest([Expr::col((WithdrawnSubscriptionCopies::Table, until)), Expr::col((Excluded, until))]),
        )
        .to_owned()
}

/// Owe every copy `copies` names its deletion, returning the registration and
/// the remote identifier of each. One whose claim is open may still be on its way.
pub(crate) fn owe_withdrawals_statement(copies: CopySelection<'_>) -> Result<InsertStatement, SeaQueryError> {
    let named = Alias::new(COPIES);
    let withdrawn = Query::select()
        .column((named.clone(), ForwardedSubscriptions::RegistrationId))
        .column((named.clone(), ForwardedSubscriptions::RemoteSubscriptionId))
        .expr(after_the_step())
        .column((named.clone(), WithdrawnSubscriptionCopies::MayArriveUntil))
        .from_subquery(identifiers_statement(copies), named)
        .to_owned();
    let mut insert = owe(withdrawn, left_as_owed())?;
    insert.returning(Query::returning().columns([WithdrawnSubscriptionCopies::RegistrationId, WithdrawnSubscriptionCopies::RemoteSubscriptionId]));
    Ok(insert)
}

/// Owe `copy`, which nothing records, its deletion. `arrival` says whether it may
/// still be on its way. Whoever withdrew it while it was sent owes the deletion
/// already, by a claim that can have ended before the send did.
pub(crate) fn owe_withdrawal_statement(copy: &ForwardedCopy, arrival: CopyArrival) -> Result<InsertStatement, SeaQueryError> {
    let withdrawn = Query::select()
        .expr(Expr::val(copy.registration.as_str()))
        .expr(Expr::val(copy.remote_subscription.as_str()))
        .expr(after_the_step())
        .expr(match arrival {
            CopyArrival::Settled => no_instant(),
            CopyArrival::OpenFor(lease) => span_after_transaction_start(lease),
        })
        .to_owned();
    owe(withdrawn, awaited_longer())
}

/// The NULL of a column that holds an instant, for a row a select writes.
fn no_instant() -> SimpleExpr {
    SimpleExpr::Keyword(Keyword::Null).cast_as(Alias::new("timestamptz"))
}

/// The placement open for the copy of `local` recorded at `registration`, read
/// from the record of the copy joined with its claim.
fn open_placement(local: &Identifier, registration: &Identifier) -> SelectStatement {
    Query::select()
        .from(ForwardedSubscriptions::Table)
        .join(
            JoinType::InnerJoin,
            ForwardedSubscriptionPlacements::Table,
            Expr::col((ForwardedSubscriptionPlacements::Table, ForwardedSubscriptionPlacements::LocalSubscriptionKey))
                .equals((ForwardedSubscriptions::Table, ForwardedSubscriptions::LocalSubscriptionKey))
                .and(
                    Expr::col((ForwardedSubscriptionPlacements::Table, ForwardedSubscriptionPlacements::RegistrationId))
                        .equals((ForwardedSubscriptions::Table, ForwardedSubscriptions::RegistrationId)),
                ),
        )
        .and_where(Expr::col((ForwardedSubscriptions::Table, ForwardedSubscriptions::LocalSubscriptionKey)).in_subquery(subscription_key_of(local)))
        .and_where(Expr::col((ForwardedSubscriptions::Table, ForwardedSubscriptions::RegistrationId)).eq(registration.as_str()))
        .to_owned()
}

/// Owe the copy of `local` recorded at `registration` its deletion, when
/// `claimed` is claimed to take its place.
pub(crate) fn owe_replaced_statement(local: &Identifier, registration: &Identifier, claimed: &Identifier) -> Result<InsertStatement, SeaQueryError> {
    let withdrawn = open_placement(local, registration)
        .column((ForwardedSubscriptions::Table, ForwardedSubscriptions::RegistrationId))
        .column((ForwardedSubscriptions::Table, ForwardedSubscriptions::RemoteSubscriptionId))
        .expr(after_the_step())
        .expr(no_instant())
        .and_where(
            Expr::col((
                ForwardedSubscriptionPlacements::Table,
                ForwardedSubscriptionPlacements::ReplacementSubscriptionId,
            ))
            .eq(claimed.as_str()),
        )
        .to_owned();
    owe(withdrawn, left_as_owed())
}

/// Owe the copy claimed as `claimed` for `local` at `registration` its deletion,
/// returning its registration and its remote identifier. No row is written when
/// no claim of it is open: neither of the recorded copy under that identifier
/// nor of a replacement of it.
pub(crate) fn owe_claimed_statement(local: &Identifier, registration: &Identifier, claimed: &Identifier) -> Result<InsertStatement, SeaQueryError> {
    let replacement = (
        ForwardedSubscriptionPlacements::Table,
        ForwardedSubscriptionPlacements::ReplacementSubscriptionId,
    );
    let recorded = (ForwardedSubscriptions::Table, ForwardedSubscriptions::RemoteSubscriptionId);
    let withdrawn = open_placement(local, registration)
        .column((ForwardedSubscriptions::Table, ForwardedSubscriptions::RegistrationId))
        .expr(Expr::val(claimed.as_str()))
        .expr(after_the_step())
        .expr(no_instant())
        .and_where(
            Expr::col(replacement)
                .eq(claimed.as_str())
                .or(Expr::col(replacement).is_null().and(Expr::col(recorded).eq(claimed.as_str()))),
        )
        .to_owned();
    let mut insert = owe(withdrawn, left_as_owed())?;
    insert.returning(Query::returning().columns([WithdrawnSubscriptionCopies::RegistrationId, WithdrawnSubscriptionCopies::RemoteSubscriptionId]));
    Ok(insert)
}

/// Forget the withdrawn copy `remote`.
pub(crate) fn forget_withdrawal_statement(remote: &Identifier) -> DeleteStatement {
    Query::delete()
        .from_table(WithdrawnSubscriptionCopies::Table)
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RemoteSubscriptionId).eq(remote.as_str()))
        .to_owned()
}

/// Put off the deletion `remote` is owed, until the copy can no longer be on its
/// way to its source at least.
pub(crate) fn postpone_withdrawal_statement(remote: &Identifier) -> UpdateStatement {
    Query::update()
        .table(WithdrawnSubscriptionCopies::Table)
        .value(
            WithdrawnSubscriptionCopies::WithdrawalDueAt,
            Func::greatest([
                due_again(WithdrawnSubscriptionCopies::Postponements),
                Expr::col(WithdrawnSubscriptionCopies::MayArriveUntil),
            ]),
        )
        .value(WithdrawnSubscriptionCopies::Postponements, one_more(WithdrawnSubscriptionCopies::Postponements))
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RemoteSubscriptionId).eq(remote.as_str()))
        .to_owned()
}

/// Put off the deletion `remote` is owed until the copy can no longer be on its way
/// to its source. No row matches once it is not. The source failed nothing, so no
/// attempt is counted.
pub(crate) fn await_arrival_statement(remote: &Identifier) -> UpdateStatement {
    Query::update()
        .table(WithdrawnSubscriptionCopies::Table)
        .value(
            WithdrawnSubscriptionCopies::WithdrawalDueAt,
            Expr::col(WithdrawnSubscriptionCopies::MayArriveUntil),
        )
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RemoteSubscriptionId).eq(remote.as_str()))
        .and_where(Expr::col(WithdrawnSubscriptionCopies::MayArriveUntil).gt(Expr::current_timestamp()))
        .to_owned()
}

/// Put off the deletion `remote` is owed, which nobody was asked for, by as long as
/// one just owed waits, and count no attempt.
pub(crate) fn defer_withdrawal_statement(remote: &Identifier) -> UpdateStatement {
    Query::update()
        .table(WithdrawnSubscriptionCopies::Table)
        .value(WithdrawnSubscriptionCopies::WithdrawalDueAt, after_the_step())
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RemoteSubscriptionId).eq(remote.as_str()))
        .to_owned()
}

/// Forget every deletion owed at `registrations` for a copy whose identifier its
/// source assigned, returning the registration and that identifier. Nothing but
/// that source knows the copy by it.
pub(crate) fn forget_assigned_withdrawals_statement(registrations: RegistrationSelection<'_>) -> DeleteStatement {
    Query::delete()
        .from_table(WithdrawnSubscriptionCopies::Table)
        .and_where(registrations.holds(Expr::col(WithdrawnSubscriptionCopies::RegistrationId)))
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RemoteSubscriptionId).not_like(format!("{}%", SubscriptionId::forwarded_prefix())))
        .returning(Query::returning().columns([WithdrawnSubscriptionCopies::RegistrationId, WithdrawnSubscriptionCopies::RemoteSubscriptionId]))
        .to_owned()
}

/// Forget the deletion `remote` is owed when the row of its registration is gone.
/// One that has expired still has its row, and the sweep that removes it asks the
/// source for the last time.
pub(crate) fn forget_orphan_statement(remote: &Identifier) -> DeleteStatement {
    let registration = Query::select()
        .expr(int_literal(1))
        .from(Csr::Table)
        .and_where(Expr::col((Csr::Table, Csr::Id)).equals((WithdrawnSubscriptionCopies::Table, WithdrawnSubscriptionCopies::RegistrationId)))
        .to_owned();
    forget_withdrawal_statement(remote).and_where(Expr::exists(registration).not()).to_owned()
}

/// Leave the deletion `remote` is owed without an instant it is due at.
pub(crate) fn suspend_withdrawal_statement(remote: &Identifier) -> UpdateStatement {
    Query::update()
        .table(WithdrawnSubscriptionCopies::Table)
        .value(WithdrawnSubscriptionCopies::WithdrawalDueAt, SimpleExpr::Keyword(Keyword::Null))
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RemoteSubscriptionId).eq(remote.as_str()))
        .to_owned()
}

/// Make every deletion owed at `registrations` due after the step of their change,
/// as if none had been tried: the source may take now what it refused, and one
/// whose registration is deleted is asked for the last time.
pub(crate) fn reopen_withdrawals_statement(registrations: RegistrationSelection<'_>) -> UpdateStatement {
    Query::update()
        .table(WithdrawnSubscriptionCopies::Table)
        .value(WithdrawnSubscriptionCopies::WithdrawalDueAt, after_the_step())
        .value(WithdrawnSubscriptionCopies::Postponements, int_literal(0))
        .and_where(registrations.holds(Expr::col(WithdrawnSubscriptionCopies::RegistrationId)))
        .to_owned()
}

/// The registration and the remote identifier of every copy owed its deletion at
/// `registrations`.
pub(crate) fn withdrawn_at_statement(registrations: RegistrationSelection<'_>) -> SelectStatement {
    Query::select()
        .columns([WithdrawnSubscriptionCopies::RegistrationId, WithdrawnSubscriptionCopies::RemoteSubscriptionId])
        .from(WithdrawnSubscriptionCopies::Table)
        .and_where(registrations.holds(Expr::col(WithdrawnSubscriptionCopies::RegistrationId)))
        .to_owned()
}

/// Whether `copy` is owed its deletion at its registration.
pub(crate) fn owed_withdrawal_statement(copy: &ForwardedCopy) -> SelectStatement {
    let owed = Query::select()
        .expr(int_literal(1))
        .from(WithdrawnSubscriptionCopies::Table)
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RemoteSubscriptionId).eq(copy.remote_subscription.as_str()))
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RegistrationId).eq(copy.registration.as_str()))
        .to_owned();
    Query::select().expr(Expr::exists(owed)).to_owned()
}

/// Whether the source of `registration` failed to delete a copy it was asked
/// to, or takes no deletion.
pub(crate) fn outstanding_deletion_statement(registration: &Identifier) -> SelectStatement {
    let failed = Query::select()
        .expr(int_literal(1))
        .from(WithdrawnSubscriptionCopies::Table)
        .and_where(Expr::col(WithdrawnSubscriptionCopies::RegistrationId).eq(registration.as_str()))
        .and_where(
            Expr::col(WithdrawnSubscriptionCopies::Postponements)
                .gt(int_literal(0))
                .or(Expr::col(WithdrawnSubscriptionCopies::WithdrawalDueAt).is_null()),
        )
        .to_owned();
    Query::select().expr(Expr::exists(failed)).to_owned()
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::{
        copy_identifiers::{CopySelection, RegistrationSelection},
        withdrawal_statements::{
            await_arrival_statement,
            defer_withdrawal_statement,
            forget_assigned_withdrawals_statement,
            forget_orphan_statement,
            forget_withdrawal_statement,
            outstanding_deletion_statement,
            owe_claimed_statement,
            owe_replaced_statement,
            owe_withdrawal_statement,
            owe_withdrawals_statement,
            owed_withdrawal_statement,
            postpone_withdrawal_statement,
            reopen_withdrawals_statement,
            suspend_withdrawal_statement,
            withdrawn_at_statement,
        },
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_schema::csr::Csr;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_subscription::forwarding_hook::ForwardedCopy;
    use andromeda_subscription_forwarding::withdrawal_ledger::CopyArrival;
    use sea_query::{Expr, ExprTrait, Query};
    use std::time::Duration;

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("a URI")
    }

    fn remote() -> Identifier {
        uri("urn:ngsi-ld:Subscription:remote")
    }

    fn registration() -> Identifier {
        uri("urn:ngsi-ld:ContextSourceRegistration:b")
    }

    /// The deletion of a subscription owes each of its copies its own, and the
    /// one claimed to take a copy's place as well, since its source may hold it.
    #[test]
    fn a_deleted_subscription_owes_the_deletion_of_every_copy_it_has() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-deleted-subscription-owes-the-deletion-of-every-copy-it-has",
            owe_withdrawals_statement(CopySelection::OfKey(7)).expect("the statement builds")
        );
    }

    #[test]
    fn a_replaced_copy_is_owed_its_deletion_when_its_replacement_settles() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-replaced-copy-is-owed-its-deletion-when-its-replacement-settles",
            owe_replaced_statement(
                &uri("urn:ngsi-ld:Subscription:local"),
                &registration(),
                &uri("urn:ngsi-ld:Subscription:replacement")
            )
            .expect("the statement builds")
        );
    }

    #[test]
    fn a_copy_nothing_records_is_owed_its_deletion_once() {
        let copy = ForwardedCopy {
            registration: registration(),
            remote_subscription: remote(),
        };
        assert_statement_snapshot!(
            "withdrawal-statements-a-copy-nothing-records-is-owed-its-deletion-once",
            owe_withdrawal_statement(&copy, CopyArrival::Settled).expect("the statement builds")
        );
        assert_statement_snapshot!(
            "withdrawal-statements-a-copy-nothing-records-that-may-be-on-its-way-is-owed-its-deletion",
            owe_withdrawal_statement(&copy, CopyArrival::OpenFor(Duration::from_secs(60))).expect("the statement builds")
        );
    }

    /// A registration past its `expiresAt` is read as gone (clause 5.9.2.4) and
    /// keeps its row until the sweep.
    #[test]
    fn a_deletion_is_forgotten_once_the_row_of_its_registration_is_gone() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-deletion-is-forgotten-once-the-row-of-its-registration-is-gone",
            forget_orphan_statement(&remote())
        );
    }

    /// A 404 the source gives before it stored the copy says nothing of what it
    /// holds later.
    #[test]
    fn a_deletion_is_put_off_while_the_copy_may_still_arrive() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-deletion-is-put-off-while-the-copy-may-still-arrive",
            await_arrival_statement(&remote())
        );
    }

    /// The source was asked nothing, so nothing counts against it.
    #[test]
    fn a_deletion_nobody_was_asked_for_is_put_off_without_an_attempt() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-deletion-nobody-was-asked-for-is-put-off-without-an-attempt",
            defer_withdrawal_statement(&remote())
        );
    }

    /// Clause 5.2.12 lets the creator choose the identifier, and a source that
    /// assigns its own can hold a subscription another source knows by the same one.
    #[test]
    fn a_moved_registration_owes_no_deletion_under_an_identifier_its_source_assigned() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-moved-registration-owes-no-deletion-under-an-identifier-its-source-assigned",
            forget_assigned_withdrawals_statement(RegistrationSelection::One(&registration()))
        );
    }

    /// A registration can be created again under the same identifier and name
    /// another source by the time the pass runs.
    #[test]
    fn a_removed_registration_owes_no_deletion_under_an_identifier_its_source_assigned() {
        let removed = Query::select()
            .column(Csr::Id)
            .from(Csr::Table)
            .and_where(Expr::col(Csr::ExpiresAt).is_not_null())
            .to_owned();
        assert_statement_snapshot!(
            "withdrawal-statements-a-removed-registration-owes-no-deletion-under-an-identifier-its-source-assigned",
            forget_assigned_withdrawals_statement(RegistrationSelection::Each(&removed))
        );
    }

    #[test]
    fn a_deletion_is_read_by_its_copy_and_its_registration() {
        let copy = ForwardedCopy {
            registration: registration(),
            remote_subscription: remote(),
        };
        assert_statement_snapshot!(
            "withdrawal-statements-a-deletion-is-read-by-its-copy-and-its-registration",
            owed_withdrawal_statement(&copy)
        );
    }

    #[test]
    fn a_deletion_is_forgotten_or_put_off_by_the_identifier_of_its_copy() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-confirmed-deletion-is-forgotten",
            forget_withdrawal_statement(&remote())
        );
        assert_statement_snapshot!(
            "withdrawal-statements-a-failed-deletion-is-put-off-longer-with-every-attempt",
            postpone_withdrawal_statement(&remote())
        );
    }

    /// A claim a notification of the copy settled meanwhile is not open, so the
    /// copy the source holds by then stays recorded.
    #[test]
    fn a_refused_copy_is_owed_its_deletion_while_its_claim_is_open() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-refused-copy-is-owed-its-deletion-while-its-claim-is-open",
            owe_claimed_statement(
                &uri("urn:ngsi-ld:Subscription:local"),
                &registration(),
                &uri("urn:ngsi-ld:Subscription:claimed")
            )
            .expect("the statement builds")
        );
    }

    #[test]
    fn a_deletion_a_source_takes_none_of_waits_for_a_change_of_its_registration() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-suspended-deletion-has-no-instant-it-is-due-at",
            suspend_withdrawal_statement(&remote())
        );
        assert_statement_snapshot!(
            "withdrawal-statements-a-changed-registration-makes-its-deletions-due-again",
            reopen_withdrawals_statement(RegistrationSelection::One(&registration()))
        );
    }

    /// A removed registration names the source for the last time, so every copy
    /// owed its deletion there is read with it.
    #[test]
    fn every_copy_owed_its_deletion_is_read_when_its_registration_goes() {
        let removed = Query::select()
            .column(Csr::Id)
            .from(Csr::Table)
            .and_where(Expr::col(Csr::ExpiresAt).is_not_null())
            .to_owned();
        assert_statement_snapshot!(
            "withdrawal-statements-every-copy-owed-its-deletion-is-read-when-its-registration-goes",
            withdrawn_at_statement(RegistrationSelection::Each(&removed))
        );
    }

    /// A deletion that was put off once is one the source failed. One owed and
    /// not tried yet says nothing of the source.
    #[test]
    fn a_source_that_failed_a_deletion_has_it_outstanding() {
        assert_statement_snapshot!(
            "withdrawal-statements-a-source-that-failed-a-deletion-has-it-outstanding",
            outstanding_deletion_statement(&registration())
        );
    }
}
