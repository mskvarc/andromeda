//! The statements over the settings the companions and copies of a tenant are
//! placed under, and what a change of them is.

use crate::store_fault::persistence_error;
use andromeda_postgresql_schema::{subscription_forwarding::SubscriptionPlacementTerms, subscriptions::Subscriptions};
use andromeda_postgresql_seaquery::{literal::int_literal, scalar_subquery::scalar_subquery};
use andromeda_subscription_forwarding::{error::SubscriptionForwardingError, placement_terms::PlacementTerms, reduced_copy::FilterCarriage};
use sea_query::{CaseStatement, Expr, ExprTrait, Func, InsertStatement, Keyword, LockType, OnConflict, Query, SelectStatement, SimpleExpr, UpdateStatement};

/// The key before that of any subscription, which a page of what a change of the
/// terms concerns first begins after.
const BEFORE_EVERY_SUBSCRIPTION: i64 = 0;

/// The `splitEntities` default and the receiver of the terms adopted last. The
/// default is `None` when the release that adopted them did not record it.
pub(crate) type AdoptedTerms = (Option<bool>, String);

/// What the adoption of terms changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TermsChange {
    /// Nothing: they are the ones adopted last.
    Unchanged,
    /// The receiver, or no terms were adopted yet.
    Receiver,
    /// The default of `splitEntities` alone, or it was not recorded.
    SplitDefault,
}

impl TermsChange {
    /// What the adoption of `terms` after `last` changes.
    pub(crate) fn between(last: Option<&AdoptedTerms>, terms: &PlacementTerms) -> TermsChange {
        match last {
            Some((split_by_default, receiver)) if receiver == terms.receiver.url().as_str() => {
                if *split_by_default == Some(is_split_by_default(terms)) {
                    TermsChange::Unchanged
                } else {
                    TermsChange::SplitDefault
                }
            }
            Some(_) | None => TermsChange::Receiver,
        }
    }
}

/// The terms adopted last, locked for the adoption's transaction.
pub(crate) fn adopted_terms_statement() -> SelectStatement {
    Query::select()
        .columns([SubscriptionPlacementTerms::IsSplitByDefault, SubscriptionPlacementTerms::Receiver])
        .from(SubscriptionPlacementTerms::Table)
        .lock(LockType::Update)
        .to_owned()
}

/// The highest key a subscription has, which the primary key's index ends with.
fn last_subscription_key() -> SimpleExpr {
    let highest = Query::select()
        .expr(Func::max(Expr::col(Subscriptions::SubscriptionKey)))
        .from(Subscriptions::Table)
        .to_owned();
    Func::coalesce([scalar_subquery(highest), int_literal(BEFORE_EVERY_SUBSCRIPTION)]).into()
}

/// Where the walk that owes terms to what was placed begins: before every
/// subscription, or NULL without one. Nothing was placed then, so the terms are
/// owed to nothing and keep no tenant due.
fn owed_from() -> SimpleExpr {
    let placed = Query::select().expr(int_literal(1)).from(Subscriptions::Table).to_owned();
    CaseStatement::new().case(Expr::exists(placed), int_literal(BEFORE_EVERY_SUBSCRIPTION)).into()
}

/// Record `terms`, which bring another receiver. They are still to be owed to
/// every companion and every copy.
pub(crate) fn adopt_receiver_statement(terms: &PlacementTerms) -> Result<InsertStatement, SubscriptionForwardingError> {
    let columns = [
        SubscriptionPlacementTerms::LastSubscriptionKey,
        SubscriptionPlacementTerms::CompanionsOwedTo,
        SubscriptionPlacementTerms::CopiesOwedTo,
        SubscriptionPlacementTerms::IsSplitByDefault,
        SubscriptionPlacementTerms::IsOwedToEveryCopy,
        SubscriptionPlacementTerms::Receiver,
        SubscriptionPlacementTerms::CopiesOwedToRegistrationId,
    ];
    let mut insert = Query::insert();
    insert
        .into_table(SubscriptionPlacementTerms::Table)
        .columns(columns)
        .values([
            last_subscription_key(),
            owed_from(),
            owed_from(),
            Expr::val(is_split_by_default(terms)),
            Expr::val(true),
            Expr::val(terms.receiver.url().as_str()),
            SimpleExpr::Keyword(Keyword::Null),
        ])
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?
        .on_conflict(OnConflict::column(SubscriptionPlacementTerms::Singleton).update_columns(columns).to_owned());
    Ok(insert)
}

/// Record the `splitEntities` default of `terms`, which bring no other receiver.
/// It is still to be owed to the copies of the subscriptions that leave the
/// member out, and to every copy where the terms before it were still to be owed
/// to every one.
pub(crate) fn adopt_split_default_statement(terms: &PlacementTerms) -> UpdateStatement {
    Query::update()
        .table(SubscriptionPlacementTerms::Table)
        .value(SubscriptionPlacementTerms::LastSubscriptionKey, last_subscription_key())
        .value(SubscriptionPlacementTerms::CopiesOwedTo, owed_from())
        .value(SubscriptionPlacementTerms::CopiesOwedToRegistrationId, SimpleExpr::Keyword(Keyword::Null))
        .value(SubscriptionPlacementTerms::IsSplitByDefault, is_split_by_default(terms))
        .value(
            SubscriptionPlacementTerms::IsOwedToEveryCopy,
            Expr::col(SubscriptionPlacementTerms::IsOwedToEveryCopy).and(Expr::col(SubscriptionPlacementTerms::CopiesOwedTo).is_not_null()),
        )
        .to_owned()
}

/// The adopted terms, once they were owed to every companion and copy they
/// concern, as a select of one constant for an existence test a caller narrows.
pub(crate) fn owed_terms_select() -> SelectStatement {
    Query::select()
        .expr(int_literal(1))
        .from(SubscriptionPlacementTerms::Table)
        .and_where(Expr::col(SubscriptionPlacementTerms::CompanionsOwedTo).is_null())
        .and_where(Expr::col(SubscriptionPlacementTerms::CopiesOwedTo).is_null())
        .to_owned()
}

/// The default of `splitEntities` that prescribes the carriage of `terms`
/// (clause 5.8.1.4), as the column holds it.
pub(crate) const fn is_split_by_default(terms: &PlacementTerms) -> bool {
    match terms.default_carriage {
        FilterCarriage::Strip => true,
        FilterCarriage::Keep => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::terms_statements::{TermsChange, adopt_receiver_statement, adopt_split_default_statement, adopted_terms_statement};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_subscription_forwarding::{placement_terms::PlacementTerms, receiver::ReceiverEndpoint, reduced_copy::FilterCarriage};
    use url::Url;

    /// The receiver of [`terms`].
    const RECEIVER: &str = "http://broker-a:1056/ngsi-ld/andromeda/v1/notifications";

    fn terms() -> PlacementTerms {
        PlacementTerms {
            receiver: ReceiverEndpoint::from_advertised(&Url::parse("http://broker-a:1056").expect("a URL")).expect("a receiver"),
            default_carriage: FilterCarriage::Strip,
        }
    }

    /// The upgrade carries the receiver over and does not know the default, so it
    /// is the default alone that an unchanged broker then adopts.
    #[test]
    fn an_adoption_changes_the_receiver_before_the_default() {
        let elsewhere = "http://broker-a:1056/ngsi-ld/v1/notifications";
        for (last, change) in [
            (None, TermsChange::Receiver),
            (Some((Some(true), elsewhere.to_owned())), TermsChange::Receiver),
            (Some((Some(true), RECEIVER.to_owned())), TermsChange::Unchanged),
            (Some((Some(false), RECEIVER.to_owned())), TermsChange::SplitDefault),
            (Some((None, RECEIVER.to_owned())), TermsChange::SplitDefault),
        ] {
            pretty_assertions::assert_eq!(TermsChange::between(last.as_ref(), &terms()), change, "{last:?}");
        }
    }

    #[test]
    fn the_adopted_terms_are_read_locked_for_the_adoption() {
        assert_statement_snapshot!("terms-statements-the-adopted-terms-are-read-locked-for-the-adoption", adopted_terms_statement());
    }

    #[test]
    fn another_receiver_replaces_the_one_row_and_is_owed_to_everything_placed() {
        assert_statement_snapshot!(
            "terms-statements-another-receiver-replaces-the-one-row-and-is-owed-to-everything-placed",
            adopt_receiver_statement(&terms()).expect("the statement builds")
        );
    }

    /// A companion carries no filter, so another default is nothing to it, and
    /// what it is still owed of a receiver stays.
    #[test]
    fn another_split_default_leaves_the_receiver_and_the_companions_alone() {
        assert_statement_snapshot!(
            "terms-statements-another-split-default-leaves-the-receiver-and-the-companions-alone",
            adopt_split_default_statement(&terms())
        );
    }
}
