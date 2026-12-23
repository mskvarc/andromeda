//! The companion of a local subscription as the store links it, with the
//! context sources the subscription came through.
//!
//! Those sources are named by the request that creates the subscription and by
//! every one a broker among them updates it with, and are stored in the first
//! transaction that learns them. A companion is deleted when its
//! subscription expires and another is linked when an update makes the
//! subscription active again, so they are kept beside the subscription and not
//! with the companion. A subscription that came through none, as most do, has no
//! row for them.

use crate::{
    store_fault::{persistence_error, undecodable},
    subscription_forwarding::{redirect_statements::after_the_step, stored_copy::uri},
    subscription_store::surrogate_key::subscription_key_of,
};
use andromeda_ngsi_ld_lexicon::{context_source_pseudonym::ContextSourcePseudonym, identifier::Identifier};
use andromeda_postgresql_schema::{
    subscription_forwarding::{SubscriptionCompanionRedirects, SubscriptionCompanions, SubscriptionEncounteredSources},
    subscriptions::Subscriptions,
};
use andromeda_postgresql_seaquery::scalar_subquery::scalar_subquery;
use andromeda_subscription_forwarding::{error::SubscriptionForwardingError, mapping::CompanionState, redirect_ledger::DebtKey};
use chrono::{DateTime, Utc};
use sea_query::{Alias, Expr, ExprTrait, InsertStatement, JoinType, OnConflict, Query, SelectStatement, error::Error as SeaQueryError};

/// The alias a read takes the local subscription under.
const LOCAL: &str = "l";

/// The alias a read takes `subscription_companions` under.
const LINK: &str = "m";

/// The alias a read joins `subscriptions` under for the URI at the other end of
/// a link.
const SUBSCRIPTION: &str = "s";

/// The alias a read joins the debts under.
const DEBT: &str = "o";

/// The alias a read joins the encountered sources under.
const ENCOUNTERED: &str = "e";

/// The URI of a companion, since when the sources its subscription came through
/// are not known, those sources and the key of the debt owed, as
/// [`companion_of_statement`] reads them.
pub(crate) type CompanionRow = (Option<String>, Option<DateTime<Utc>>, Option<Vec<String>>, Option<i64>);

/// What one row says of a companion.
pub(crate) fn companion_state((companion, origin_unknown_since, encountered, debt): CompanionRow) -> Result<CompanionState, SubscriptionForwardingError> {
    Ok(CompanionState {
        id: companion.as_deref().map(uri).transpose()?,
        encountered_sources: encountered
            .unwrap_or_default()
            .into_iter()
            .map(|source| ContextSourcePseudonym::new(source).map_err(|error| SubscriptionForwardingError::from(undecodable(&error))))
            .collect::<Result<_, _>>()?,
        origin_unknown_since,
        debt: debt.map(DebtKey::from),
    })
}

/// Record `companion` as the companion of `local`, in place of the one it had.
///
/// A URI no subscription carries resolves to NULL, which the key columns
/// refuse, so a link naming a missing subscription fails.
pub(crate) fn link_companion_statement(local: &Identifier, companion: &Identifier) -> Result<InsertStatement, SubscriptionForwardingError> {
    let mut insert = Query::insert();
    insert
        .into_table(SubscriptionCompanions::Table)
        .columns([SubscriptionCompanions::LocalSubscriptionKey, SubscriptionCompanions::CompanionSubscriptionKey])
        .values([scalar_subquery(subscription_key_of(local)), scalar_subquery(subscription_key_of(companion))])
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?
        .on_conflict(
            OnConflict::column(SubscriptionCompanions::LocalSubscriptionKey)
                .update_column(SubscriptionCompanions::CompanionSubscriptionKey)
                .to_owned(),
        );
    Ok(insert)
}

/// Owe the companion just linked to `local` the placement of the copies it calls
/// for, unless `local` is owed something already, returning the key of the debt
/// written.
pub(crate) fn owe_linked_statement(local: &Identifier) -> Result<InsertStatement, SubscriptionForwardingError> {
    let mut insert = Query::insert();
    insert
        .into_table(SubscriptionCompanionRedirects::Table)
        .columns([
            SubscriptionCompanionRedirects::LocalSubscriptionKey,
            SubscriptionCompanionRedirects::RedirectDueAt,
        ])
        .values([scalar_subquery(subscription_key_of(local)), after_the_step()])
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?
        .on_conflict(OnConflict::column(SubscriptionCompanionRedirects::LocalSubscriptionKey).do_nothing().to_owned())
        .returning_col(SubscriptionCompanionRedirects::DebtKey);
    Ok(insert)
}

/// Record that the local subscription of the surrogate key `subscription` came
/// through `sources`, unless that is recorded already.
pub(crate) fn record_encountered_statement(subscription: i64, sources: &[ContextSourcePseudonym]) -> Result<InsertStatement, SeaQueryError> {
    let sources: Vec<String> = sources.iter().map(ToString::to_string).collect();
    let mut insert = Query::insert();
    insert
        .into_table(SubscriptionEncounteredSources::Table)
        .columns([
            SubscriptionEncounteredSources::LocalSubscriptionKey,
            SubscriptionEncounteredSources::EncounteredSources,
        ])
        .values([Expr::val(subscription), Expr::val(sources)])?
        .on_conflict(OnConflict::column(SubscriptionEncounteredSources::LocalSubscriptionKey).do_nothing().to_owned());
    Ok(insert)
}

/// What is recorded of the companion of `local`: its URI, since when the sources
/// `local` came through are not known, those sources and the key of the debt
/// owed, each NULL when there is none. No row is read when `local` does not
/// exist.
pub(crate) fn companion_of_statement(local: &Identifier) -> SelectStatement {
    let subscription = Alias::new(LOCAL);
    let link = Alias::new(LINK);
    let companion = Alias::new(SUBSCRIPTION);
    let encountered = Alias::new(ENCOUNTERED);
    let debt = Alias::new(DEBT);
    let local_key = (subscription.clone(), Subscriptions::SubscriptionKey);
    Query::select()
        .column((companion.clone(), Subscriptions::Id))
        .column((link.clone(), SubscriptionCompanions::OriginUnknownSince))
        .column((encountered.clone(), SubscriptionEncounteredSources::EncounteredSources))
        .column((debt.clone(), SubscriptionCompanionRedirects::DebtKey))
        .from_as(Subscriptions::Table, subscription.clone())
        .join_as(
            JoinType::LeftJoin,
            SubscriptionCompanions::Table,
            link.clone(),
            Expr::col((link.clone(), SubscriptionCompanions::LocalSubscriptionKey)).equals(local_key.clone()),
        )
        .join_as(
            JoinType::LeftJoin,
            Subscriptions::Table,
            companion.clone(),
            Expr::col((companion, Subscriptions::SubscriptionKey)).equals((link, SubscriptionCompanions::CompanionSubscriptionKey)),
        )
        .join_as(
            JoinType::LeftJoin,
            SubscriptionEncounteredSources::Table,
            encountered.clone(),
            Expr::col((encountered, SubscriptionEncounteredSources::LocalSubscriptionKey)).equals(local_key.clone()),
        )
        .join_as(
            JoinType::LeftJoin,
            SubscriptionCompanionRedirects::Table,
            debt.clone(),
            Expr::col((debt, SubscriptionCompanionRedirects::LocalSubscriptionKey)).equals(local_key),
        )
        .and_where(Expr::col((subscription, Subscriptions::Id)).eq(local.as_str()))
        .to_owned()
}

/// The URI of the local subscription whose companion is `companion`.
pub(crate) fn local_of_companion_statement(companion: &Identifier) -> SelectStatement {
    let link = Alias::new(LINK);
    let local = Alias::new(SUBSCRIPTION);
    Query::select()
        .column((local.clone(), Subscriptions::Id))
        .from_as(SubscriptionCompanions::Table, link.clone())
        .join_as(
            JoinType::InnerJoin,
            Subscriptions::Table,
            local.clone(),
            Expr::col((local, Subscriptions::SubscriptionKey)).equals((link.clone(), SubscriptionCompanions::LocalSubscriptionKey)),
        )
        .and_where(Expr::col((link, SubscriptionCompanions::CompanionSubscriptionKey)).in_subquery(subscription_key_of(companion)))
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::companion_link::{
        companion_of_statement,
        companion_state,
        link_companion_statement,
        local_of_companion_statement,
        owe_linked_statement,
        record_encountered_statement,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;

    const COMPANION: &str = "urn:ngsi-ld:Subscription:companion";

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("a URI")
    }

    fn local() -> Identifier {
        uri("urn:ngsi-ld:Subscription:local")
    }

    #[test]
    fn a_companion_link_replaces_the_one_the_subscription_had() {
        assert_statement_snapshot!(
            "companion-link-a-companion-link-replaces-the-one-the-subscription-had",
            link_companion_statement(&local(), &uri(COMPANION)).expect("the link builds")
        );
    }

    #[test]
    fn a_linked_companion_owes_the_copies_it_calls_for_unless_something_is_owed_already() {
        assert_statement_snapshot!(
            "companion-link-a-linked-companion-owes-the-copies-it-calls-for-unless-something-is-owed-already",
            owe_linked_statement(&local()).expect("the debt builds")
        );
    }

    #[test]
    fn the_encountered_sources_are_recorded_beside_the_subscription() {
        assert_statement_snapshot!(
            "companion-link-the-encountered-sources-are-recorded-beside-the-subscription",
            record_encountered_statement(7, &["broker-a".parse().expect("a pseudonym")]).expect("the record builds")
        );
    }

    #[test]
    fn the_companion_of_a_local_subscription_is_read_with_the_debt_it_owes() {
        assert_statement_snapshot!(
            "companion-link-the-companion-of-a-local-subscription-is-read-with-the-debt-it-owes",
            companion_of_statement(&local())
        );
    }

    #[test]
    fn the_local_subscription_of_a_companion_is_read_back_as_its_uri() {
        assert_statement_snapshot!(
            "companion-link-the-local-subscription-of-a-companion-is-read-back-as-its-uri",
            local_of_companion_statement(&uri(COMPANION))
        );
    }

    #[test]
    fn a_subscription_without_encountered_sources_came_through_none() {
        for (stored, read) in [(None, 0), (Some(vec!["broker-a".to_owned()]), 1)] {
            let state = companion_state((Some(COMPANION.to_owned()), None, stored, None)).expect("a readable row");
            pretty_assertions::assert_eq!(state.encountered_sources.len(), read);
        }
    }
}
