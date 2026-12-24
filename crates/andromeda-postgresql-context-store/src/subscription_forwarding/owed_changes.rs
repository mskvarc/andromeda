//! What a change owes the companions and copies placed at the context sources,
//! written in the transaction of the change (clauses 5.8.1.4, 5.8.2.4 and
//! 5.8.5.4).
//!
//! The change and its debts commit together, so whatever becomes of the step
//! that follows, the database says which copies are behind and which are still
//! to be deleted. Only the live branch takes part in distributed operations, so
//! a change of a Snapshot owes nothing.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::{
        claim_statements::{claim_moved_copies_statement, reopen_claims_statement},
        companion_link::record_encountered_statement,
        comparison_statements::{note_registration_statement, reconsider_statement},
        copy_identifiers::{CopySelection, RegistrationSelection, hold_copies_statement, mint_copies_statement},
        redirect_statements::{CompanionChange, CopyChange, after_the_step, owe_companions_statement, owe_copies_statement},
        withdrawal_statements::{owe_withdrawals_statement, reopen_withdrawals_statement},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_headers::via::Via;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
use andromeda_postgresql_seaquery::statement::Statement;
use sea_query::{InsertStatement, SelectStatement, UpdateStatement, error::Error as SeaQueryError};
use sqlx::PgConnection;

/// A change that puts companions or copies behind, or leaves copies at their
/// sources that are to go. A subscription is named by its surrogate key.
#[derive(Debug, Clone, Copy)]
pub(crate) enum OwingChange<'c> {
    /// A local subscription was created by a request that came with this `Via`
    /// chain. It is owed its companion.
    SubscriptionCreated(i64, Option<&'c Via>),
    /// A local subscription was updated, which its companion mirrors and each of
    /// its copies reduces, by a request that came with this `Via` chain.
    SubscriptionUpdated(i64, Option<&'c Via>),
    /// Local subscriptions expired. The debt of a companion has the step that
    /// settles it withdraw everything, since the subscription stays out of
    /// distributed operations.
    SubscriptionsExpired(&'c [i64]),
    /// A local subscription is about to be deleted, and the records of its
    /// copies with it.
    SubscriptionDeleted(i64),
    /// A registration was updated in something its copies are written from, and
    /// each copy held at its source is reduced to what it matches.
    RegistrationUpdated(&'c Identifier),
    /// A registration was created whose source may be given copies. No companion
    /// was compared with it yet.
    RegistrationCreated,
    /// A registration was updated to name another context source. Each copy it
    /// recorded is owed its deletion at the one before and is recorded anew, due
    /// its placement at the one it names now.
    RegistrationMoved(&'c Identifier),
    /// The registrations whose identifiers the select reads are about to be
    /// deleted, and the records of the copies at their sources with them.
    RegistrationsDeleted(&'c SelectStatement),
}

/// One statement of what a change owes.
#[derive(Debug)]
enum DebtStatement {
    /// Holds the rows a debt is about to be read from.
    Hold(SelectStatement),
    /// Writes a debt.
    Owe(InsertStatement),
    /// Makes debts written before due again.
    Reopen(UpdateStatement),
    /// Records copies under other identifiers.
    Mint(UpdateStatement),
    /// Has the companions compared with the registrations written.
    Compare(UpdateStatement),
}

/// The record that the local subscription of the surrogate key `subscription`
/// came with the chain `incoming_via`, none when there is no chain.
fn origin(subscription: i64, incoming_via: Option<&Via>) -> Result<Vec<DebtStatement>, SeaQueryError> {
    incoming_via
        .map(|via| record_encountered_statement(subscription, via).map(DebtStatement::Owe))
        .into_iter()
        .collect()
}

impl OwingChange<'_> {
    /// The statements that write what the change owes, in the order they run.
    fn debts(self) -> Result<Vec<DebtStatement>, SeaQueryError> {
        let withdrawn = |copies| {
            Ok(vec![
                DebtStatement::Hold(hold_copies_statement(copies)),
                DebtStatement::Owe(owe_withdrawals_statement(copies)?),
            ])
        };
        match self {
            OwingChange::SubscriptionCreated(subscription, incoming_via) => {
                let mut debts = origin(subscription, incoming_via)?;
                debts.push(DebtStatement::Owe(owe_companions_statement(
                    CompanionChange::Written(subscription),
                    after_the_step(),
                )?));
                Ok(debts)
            }
            OwingChange::SubscriptionUpdated(subscription, incoming_via) => {
                let mut debts = origin(subscription, incoming_via)?;
                debts.push(DebtStatement::Owe(owe_companions_statement(
                    CompanionChange::Written(subscription),
                    after_the_step(),
                )?));
                debts.push(DebtStatement::Owe(owe_copies_statement(
                    CopyChange::Subscription(subscription),
                    after_the_step(),
                )?));
                Ok(debts)
            }
            OwingChange::SubscriptionsExpired([]) => Ok(Vec::new()),
            OwingChange::SubscriptionsExpired(subscriptions) => Ok(vec![DebtStatement::Owe(owe_companions_statement(
                CompanionChange::Expired(subscriptions),
                after_the_step(),
            )?)]),
            OwingChange::SubscriptionDeleted(subscription) => withdrawn(CopySelection::OfKey(subscription)),
            OwingChange::RegistrationUpdated(registration) => Ok(vec![
                DebtStatement::Owe(owe_copies_statement(CopyChange::Registration(registration), after_the_step())?),
                DebtStatement::Reopen(reopen_claims_statement(registration)),
                DebtStatement::Reopen(reopen_withdrawals_statement(RegistrationSelection::One(registration))),
                DebtStatement::Owe(reconsider_statement(registration)?),
                DebtStatement::Compare(note_registration_statement()),
            ]),
            OwingChange::RegistrationCreated => Ok(vec![DebtStatement::Compare(note_registration_statement())]),
            OwingChange::RegistrationMoved(registration) => {
                let at = RegistrationSelection::One(registration);
                let mut debts = vec![DebtStatement::Reopen(reopen_withdrawals_statement(at))];
                debts.extend(withdrawn(CopySelection::AtEach(at))?);
                debts.push(DebtStatement::Mint(mint_copies_statement(registration)));
                debts.push(DebtStatement::Owe(claim_moved_copies_statement(registration)?));
                debts.push(DebtStatement::Owe(reconsider_statement(registration)?));
                debts.push(DebtStatement::Compare(note_registration_statement()));
                Ok(debts)
            }
            OwingChange::RegistrationsDeleted(registrations) => {
                let at = RegistrationSelection::Each(registrations);
                let mut debts = vec![DebtStatement::Reopen(reopen_withdrawals_statement(at))];
                debts.extend(withdrawn(CopySelection::AtEach(at))?);
                Ok(debts)
            }
        }
    }
}

/// Write what `change`, made to `target`, owes in the transaction open on
/// `connection`.
///
/// # Errors
///
/// Returns the persistence failure of a statement that fails, which leaves the
/// transaction of the change to be rolled back.
pub(crate) async fn owe<E: From<PersistenceFailure>>(connection: &mut PgConnection, target: &ContextTarget, change: OwingChange<'_>) -> Result<(), E> {
    match target {
        ContextTarget::Snapshot(_) => return Ok(()),
        ContextTarget::Live => {}
    }
    for debt in change.debts().map_err(|error| persistence_error::<E>(error))? {
        let query = match &debt {
            DebtStatement::Hold(hold) => hold.to_query(),
            DebtStatement::Owe(owe) => owe.to_query(),
            DebtStatement::Reopen(write) | DebtStatement::Mint(write) | DebtStatement::Compare(write) => write.to_query(),
        };
        query.execute(&mut *connection).await.map_err(|error| persistence_error::<E>(error))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::owed_changes::{DebtStatement, OwingChange};
    use andromeda_http_headers::via::Via;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_schema::csr::Csr;
    use sea_query::{PostgresQueryBuilder, Query};

    /// What `change` runs: each table written or held, in order.
    fn run_by(change: OwingChange<'_>) -> Vec<String> {
        change
            .debts()
            .expect("the statements build")
            .iter()
            .map(|debt| {
                let (does, sql) = match debt {
                    DebtStatement::Hold(hold) => ("hold", hold.to_string(PostgresQueryBuilder)),
                    DebtStatement::Owe(owe) => ("owe", owe.to_string(PostgresQueryBuilder)),
                    DebtStatement::Reopen(reopen) => ("reopen", reopen.to_string(PostgresQueryBuilder)),
                    DebtStatement::Mint(mint) => ("mint", mint.to_string(PostgresQueryBuilder)),
                    DebtStatement::Compare(compare) => ("compare", compare.to_string(PostgresQueryBuilder)),
                };
                let table = [
                    "subscription_encountered_sources",
                    "subscription_companion_redirects",
                    "forwarded_subscription_redirects",
                    "forwarded_subscription_placements",
                    "withdrawn_subscription_copies",
                    "forwarded_subscriptions",
                    "registration_comparison",
                    "reconsidered_registrations",
                ]
                .into_iter()
                .filter_map(|table| Some((sql.find(&format!("\"{table}\""))?, table)))
                .min()
                .map(|(_, table)| table);
                format!("{does} {}", table.unwrap_or_default())
            })
            .collect()
    }

    /// Clause 5.8.1.4 gives a created subscription its companion and has the
    /// copies follow their registration, clause 5.8.2.4 has both follow an
    /// update, and a subscription or registration that is deleted, or a
    /// registration that names another source, leaves no copy it knew of without
    /// its deletion. A broker that placed a copy here names itself in each write
    /// of it (Table 6.3.18-2).
    #[test]
    fn each_change_owes_what_it_leaves_behind() {
        let registration: Identifier = "urn:ngsi-ld:ContextSourceRegistration:b".parse().expect("a URI");
        let through = Via::from_elements(&["1.1 broker-a"]).expect("a readable hop");
        let registrations = Query::select().column(Csr::Id).from(Csr::Table).to_owned();
        let deleted = ["hold forwarded_subscriptions", "owe withdrawn_subscription_copies"];
        for (change, statements) in [
            (OwingChange::SubscriptionCreated(7, None), vec!["owe subscription_companion_redirects"]),
            (
                OwingChange::SubscriptionCreated(7, through.as_ref()),
                vec!["owe subscription_encountered_sources", "owe subscription_companion_redirects"],
            ),
            (
                OwingChange::SubscriptionUpdated(7, None),
                vec!["owe subscription_companion_redirects", "owe forwarded_subscription_redirects"],
            ),
            (
                OwingChange::SubscriptionUpdated(7, through.as_ref()),
                vec![
                    "owe subscription_encountered_sources",
                    "owe subscription_companion_redirects",
                    "owe forwarded_subscription_redirects",
                ],
            ),
            (OwingChange::SubscriptionsExpired(&[7, 8]), vec!["owe subscription_companion_redirects"]),
            (OwingChange::SubscriptionsExpired(&[]), Vec::new()),
            (OwingChange::SubscriptionDeleted(7), deleted.to_vec()),
            (
                OwingChange::RegistrationUpdated(&registration),
                vec![
                    "owe forwarded_subscription_redirects",
                    "reopen forwarded_subscription_placements",
                    "reopen withdrawn_subscription_copies",
                    "owe reconsidered_registrations",
                    "compare registration_comparison",
                ],
            ),
            (
                OwingChange::RegistrationMoved(&registration),
                vec![
                    "reopen withdrawn_subscription_copies",
                    "hold forwarded_subscriptions",
                    "owe withdrawn_subscription_copies",
                    "mint forwarded_subscriptions",
                    "owe forwarded_subscription_placements",
                    "owe reconsidered_registrations",
                    "compare registration_comparison",
                ],
            ),
            (OwingChange::RegistrationCreated, vec!["compare registration_comparison"]),
            (
                OwingChange::RegistrationsDeleted(&registrations),
                [&["reopen withdrawn_subscription_copies"], deleted.as_slice()].concat(),
            ),
        ] {
            pretty_assertions::assert_eq!(run_by(change), statements, "{change:?}");
        }
    }
}
