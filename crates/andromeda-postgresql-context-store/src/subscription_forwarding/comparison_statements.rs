//! The statements over the walk that compares the companions with the
//! registrations that may have started to match them.
//!
//! The one row of `registration_comparison` says since when a registration was
//! written no companion was compared with, and how far the walk under way has
//! come. The writers of registrations and the walk meet on that row alone, and
//! the walk holds it for no longer than one statement, so neither waits for what
//! the other does besides.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::{
    subscription_forwarding::{ReconsideredRegistrations, RegistrationComparison, SubscriptionCompanions},
    subscriptions::Subscriptions,
};
use andromeda_postgresql_seaquery::{clock::now, interval::make_interval_secs, literal::int_literal, scalar_subquery::scalar_subquery};
use andromeda_subscription_forwarding::{
    companion_comparison::{ComparisonPage, ComparisonStart},
    update_retry::UPDATE_RETRY,
};
use chrono::{DateTime, Utc};
use sea_query::{
    Alias,
    CaseStatement,
    Expr,
    ExprTrait,
    Func,
    InsertStatement,
    JoinType,
    Keyword,
    OnConflict,
    Order,
    Query,
    SelectStatement,
    SimpleExpr,
    UpdateStatement,
    error::Error as SeaQueryError,
};

/// The key before that of any subscription, which a walk begins after.
const BEFORE_EVERY_SUBSCRIPTION: i64 = 0;

/// The alias a read takes the local subscriptions under.
const LOCAL: &str = "l";

/// Record that a registration was written that may call for a copy. The row is
/// written although an earlier write recorded one: a walk that begins meanwhile
/// waits for this transaction, and so finds the registration.
pub(crate) fn note_registration_statement() -> UpdateStatement {
    Query::update()
        .table(RegistrationComparison::Table)
        .value(
            RegistrationComparison::ChangedSince,
            Func::least([Expr::col(RegistrationComparison::ChangedSince), now()]),
        )
        .to_owned()
}

/// When the walk is next due: now while one is under way, and otherwise once the
/// notification of the first registration written since the last one had the time
/// to do its work. NULL when there is nothing to compare.
pub(crate) fn comparison_due_select() -> SelectStatement {
    let due = CaseStatement::new()
        .case(Expr::col(RegistrationComparison::ComparingSince).is_not_null(), now())
        .finally(Expr::col(RegistrationComparison::ChangedSince).add(span()));
    Query::select().expr(due).from(RegistrationComparison::Table).to_owned()
}

/// How long the notification of a registration is given.
fn span() -> SimpleExpr {
    make_interval_secs(Expr::val(UPDATE_RETRY.first().as_secs_f64()))
}

/// Begin the walk over the companions of the subscriptions there are when none is
/// under way and one is due. What is written from now on is for the next.
pub(crate) fn begin_walk_statement() -> UpdateStatement {
    let last = Query::select()
        .expr(Func::max(Expr::col(Subscriptions::SubscriptionKey)))
        .from(Subscriptions::Table)
        .to_owned();
    Query::update()
        .table(RegistrationComparison::Table)
        .value(RegistrationComparison::ComparingSince, Expr::col(RegistrationComparison::ChangedSince))
        .value(RegistrationComparison::ChangedSince, SimpleExpr::Keyword(Keyword::Null))
        .value(RegistrationComparison::ComparedTo, BEFORE_EVERY_SUBSCRIPTION)
        .value(
            RegistrationComparison::LastSubscriptionKey,
            Func::coalesce([scalar_subquery(last), int_literal(BEFORE_EVERY_SUBSCRIPTION)]),
        )
        .and_where(Expr::col(RegistrationComparison::ComparingSince).is_null())
        .and_where(Expr::col(RegistrationComparison::ChangedSince).add(span()).lte(Expr::current_timestamp()))
        .to_owned()
}

/// The walk under way: since when a registration was written it compares, the key
/// it has come to and the one it ends with.
pub(crate) fn walk_statement() -> SelectStatement {
    Query::select()
        .columns([
            RegistrationComparison::ComparingSince,
            RegistrationComparison::ComparedTo,
            RegistrationComparison::LastSubscriptionKey,
        ])
        .from(RegistrationComparison::Table)
        .and_where(Expr::col(RegistrationComparison::ComparingSince).is_not_null())
        .to_owned()
}

/// The key and the URI of the next `limit` local subscriptions with a companion
/// after the key `after`, up to the key `last`.
pub(crate) fn next_companions_statement(after: i64, last: i64, limit: u32) -> SelectStatement {
    let local = Alias::new(LOCAL);
    let key = (SubscriptionCompanions::Table, SubscriptionCompanions::LocalSubscriptionKey);
    Query::select()
        .column(key)
        .column((local.clone(), Subscriptions::Id)) // clone: each reference to the relation owns its alias
        .from(SubscriptionCompanions::Table)
        .join_as(
            JoinType::InnerJoin,
            Subscriptions::Table,
            local.clone(), // clone: each reference to the relation owns its alias
            Expr::col((local, Subscriptions::SubscriptionKey)).equals(key),
        )
        .and_where(Expr::col(key).gt(after))
        .and_where(Expr::col(key).lte(last))
        // The bound on the subscriptions as well, so a merge of the two indexes
        // begins at the page and not at the first subscription.
        .and_where(Expr::col((Alias::new(LOCAL), Subscriptions::SubscriptionKey)).gt(after))
        .order_by(key, Order::Asc)
        .limit(u64::from(limit))
        .to_owned()
}

/// Record that the companions of `page` were compared, or end the walk with a page
/// that held none. A walk that has gone on since, or another one, is left as it
/// is.
pub(crate) fn compared_statement(page: &ComparisonPage) -> UpdateStatement {
    let ComparisonStart { since, after } = page.start;
    let mut compared = Query::update();
    compared.table(RegistrationComparison::Table);
    match page.end {
        Some(end) => {
            compared.value(RegistrationComparison::ComparedTo, end);
        }
        None => {
            compared
                .value(RegistrationComparison::ComparingSince, SimpleExpr::Keyword(Keyword::Null))
                .value(RegistrationComparison::ComparedTo, SimpleExpr::Keyword(Keyword::Null))
                .value(RegistrationComparison::LastSubscriptionKey, SimpleExpr::Keyword(Keyword::Null));
        }
    }
    compared
        .and_where(Expr::col(RegistrationComparison::ComparingSince).eq(since))
        .and_where(Expr::col(RegistrationComparison::ComparedTo).eq(after))
        .to_owned()
}

/// Record that `registration` was updated in a member that decides on its copies.
pub(crate) fn reconsider_statement(registration: &Identifier) -> Result<InsertStatement, SeaQueryError> {
    let mut insert = Query::insert();
    insert
        .into_table(ReconsideredRegistrations::Table)
        .columns([ReconsideredRegistrations::RegistrationId])
        .values([Expr::val(registration.as_str())])?
        .on_conflict(OnConflict::column(ReconsideredRegistrations::RegistrationId).do_nothing().to_owned());
    Ok(insert)
}

/// Whether `registration` was updated in a member that decides on its copies.
pub(crate) fn is_reconsidered_statement(registration: &Identifier) -> SelectStatement {
    let named = Query::select()
        .expr(int_literal(1))
        .from(ReconsideredRegistrations::Table)
        .and_where(Expr::col(ReconsideredRegistrations::RegistrationId).eq(registration.as_str()))
        .to_owned();
    Query::select().expr(Expr::exists(named)).to_owned()
}

/// The row [`walk_statement`] reads.
pub(crate) type WalkRow = (DateTime<Utc>, i64, i64);

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::comparison_statements::{
        begin_walk_statement,
        compared_statement,
        comparison_due_select,
        is_reconsidered_statement,
        next_companions_statement,
        note_registration_statement,
        reconsider_statement,
        walk_statement,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_subscription_forwarding::companion_comparison::{ComparisonPage, ComparisonStart};

    /// The page of a walk that ends with `end`.
    fn page(end: Option<i64>) -> ComparisonPage {
        ComparisonPage {
            start: ComparisonStart {
                since: "2026-12-24T03:00:00Z".parse().expect("an instant"),
                after: 700,
            },
            end,
            companions: Vec::new(),
        }
    }

    /// The earlier of two writes counts, whichever commits first, since the walk
    /// compares what was modified from that instant on.
    #[test]
    fn a_written_registration_is_noted_under_the_earliest_instant() {
        assert_statement_snapshot!(
            "comparison-statements-a-written-registration-is-noted-under-the-earliest-instant",
            note_registration_statement()
        );
    }

    #[test]
    fn the_walk_is_due_once_the_notification_had_its_time() {
        assert_statement_snapshot!(
            "comparison-statements-the-walk-is-due-once-the-notification-had-its-time",
            comparison_due_select()
        );
    }

    #[test]
    fn a_walk_begins_when_one_is_due_and_none_is_under_way() {
        assert_statement_snapshot!(
            "comparison-statements-a-walk-begins-when-one-is-due-and-none-is-under-way",
            begin_walk_statement()
        );
    }

    #[test]
    fn the_next_companions_are_a_range_of_their_primary_key() {
        assert_statement_snapshot!("comparison-statements-the-walk-under-way-is-read-from-its-row", walk_statement());
        assert_statement_snapshot!(
            "comparison-statements-the-next-companions-are-a-range-of-their-primary-key",
            next_companions_statement(700, 1_000, 100)
        );
    }

    #[test]
    fn a_registration_updated_in_what_decides_on_its_copies_is_named_once() {
        let registration = "urn:ngsi-ld:ContextSourceRegistration:b".parse().expect("a URI");
        assert_statement_snapshot!(
            "comparison-statements-a-registration-updated-in-what-decides-on-its-copies-is-named-once",
            reconsider_statement(&registration).expect("the statement builds")
        );
        assert_statement_snapshot!(
            "comparison-statements-whether-a-registration-was-updated-so-is-read-by-its-key",
            is_reconsidered_statement(&registration)
        );
    }

    #[test]
    fn a_compared_page_moves_the_walk_it_was_read_for_alone() {
        assert_statement_snapshot!(
            "comparison-statements-a-compared-page-moves-the-walk-it-was-read-for",
            compared_statement(&page(Some(900)))
        );
        assert_statement_snapshot!(
            "comparison-statements-an-empty-page-ends-the-walk-it-was-read-for",
            compared_statement(&page(None))
        );
    }
}
