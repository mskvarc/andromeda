//! The statements over the settings the companions and copies of a tenant are
//! placed under.

use crate::store_fault::persistence_error;
use andromeda_postgresql_schema::subscription_forwarding::SubscriptionPlacementTerms;
use andromeda_subscription_forwarding::{error::SubscriptionForwardingError, placement_terms::PlacementTerms, reduced_copy::FilterCarriage};
use sea_query::{CaseStatement, Expr, ExprTrait, Func, InsertStatement, Keyword, LockType, OnConflict, Query, SelectStatement, SimpleExpr, UpdateStatement};

/// The `splitEntities` default and the receiver adopted last, locked for the
/// adoption's transaction.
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
        .on_conflict(
            OnConflict::column(SubscriptionPlacementTerms::Singleton)
                .update_columns([SubscriptionPlacementTerms::IsSplitByDefault, SubscriptionPlacementTerms::Receiver])
                .to_owned(),
        );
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
    use crate::subscription_forwarding::terms_statements::{adopted_terms_statement, record_terms_statement};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_subscription_forwarding::{placement_terms::PlacementTerms, receiver::ReceiverEndpoint, reduced_copy::FilterCarriage};
    use url::Url;

    #[test]
    fn the_adopted_terms_are_read_locked_for_the_adoption() {
        assert_statement_snapshot!("terms-statements-the-adopted-terms-are-read-locked-for-the-adoption", adopted_terms_statement());
    }

    #[test]
    fn the_terms_adopted_replace_the_one_row() {
        let terms = PlacementTerms {
            receiver: ReceiverEndpoint::from_advertised(&Url::parse("http://broker-a:1056").expect("a URL")).expect("a receiver"),
            default_carriage: FilterCarriage::Strip,
        };
        assert_statement_snapshot!(
            "terms-statements-the-terms-adopted-replace-the-one-row",
            record_terms_statement(&terms).expect("the statement builds")
        );
    }
}
