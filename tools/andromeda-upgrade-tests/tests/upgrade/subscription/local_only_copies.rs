//! The copies at a source registered with `localOnly` after the upgrade. A copy
//! recorded there owes an update, which gives it `localOnly`, and what its source
//! refused, a placement or a deletion, is due as if it had never been tried. The
//! companions are compared with that registration, which claims the copies that
//! are missing where it is known which sources the subscription came through. A
//! registration without `localOnly` owes nothing anew.

use crate::fixtures::{
    forwarded_subscriptions::{insert_companion, insert_copy, insert_subscription, overdue, uri},
    registrations::{insert_local_only_registration, insert_registration},
    rehearsal::at,
    statements::{insert, instant, name},
    test_error::UpgradeTestError,
};
use andromeda_postgresql_context_store::subscription_forwarding::repo::SubscriptionForwardingRepository;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_subscription_forwarding::{
    companion_comparison::CompanionComparison,
    forwarded_claim::OpenClaim,
    mapping::SubscriptionForwardingStore,
    redirect_ledger::RedirectTarget,
    source_worklist::{DueWork, SourceWorklist},
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use chrono::{DateTime, Utc};
use pretty_assertions::assert_eq;
use sea_query::{Expr, Query};
use sonic_rs::json;
use sqlx::PgPool;

/// The local subscription with a copy at each source.
const LOCAL: &str = "urn:ngsi-ld:Subscription:local";

/// Its companion.
const COMPANION: &str = "urn:ngsi-ld:Subscription:companion";

/// The registration that sets `localOnly`.
const LOCAL_ONLY: &str = "urn:ngsi-ld:ContextSourceRegistration:local-only";

/// The registration that sets nothing.
const PLAIN: &str = "urn:ngsi-ld:ContextSourceRegistration:plain";

/// When [`LOCAL_ONLY`] was written.
const WRITTEN: &str = "2025-03-01T00:00:00Z";

/// Where the subscriber of [`LOCAL`] listens.
const SUBSCRIBER: &str = "https://subscriber.example.com/notify";

/// Stores [`LOCAL`] with its companion and a copy at each registration, and
/// answers its key.
async fn distribute(pool: &PgPool) -> Result<i64, UpgradeTestError> {
    let local = insert_subscription(pool, LOCAL, 1, SUBSCRIBER, Vec::new()).await?;
    insert_companion(pool, local, COMPANION, "http://hub.example:1056/notifications").await?;
    insert_local_only_registration(pool, LOCAL_ONLY, WRITTEN).await?;
    insert_registration(pool, PLAIN, &json!({})).await?;
    insert_copy(pool, local, LOCAL_ONLY, "urn:ngsi-ld:Subscription:copy-at-local-only").await?;
    insert_copy(pool, local, PLAIN, "urn:ngsi-ld:Subscription:copy-at-plain").await?;
    Ok(local)
}

/// The instant `raw` names.
fn moment(raw: &str) -> Result<DateTime<Utc>, UpgradeTestError> {
    raw.parse().map_err(|_| UpgradeTestError::Missing { what: "an instant" })
}

/// The copy recorded at the source owes its update, and the walk that claims
/// missing copies begins with the registration. A release before v1.1.2 recorded
/// no source a subscription came through, and such a subscription is given no copy
/// by the walk.
async fn a_local_only_registration_is_taken_as_changed(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    distribute(database.pool()).await?;

    database.migrate_to_current().await?;

    let ledger = SubscriptionForwardingRepository::new(database.pool());
    assert_eq!(overdue(&ledger).await?, [(uri(LOCAL)?, RedirectTarget::CopyAt(uri(LOCAL_ONLY)?))]);
    let page = ledger.next_page(10).await?.ok_or(UpgradeTestError::Missing { what: "the walk" })?;
    assert_eq!((page.start.since, page.companions), (moment(WRITTEN)?, vec![uri(LOCAL)?]));
    let companion = ledger
        .companion_of(&uri(LOCAL)?)
        .await?
        .ok_or(UpgradeTestError::Missing { what: "the companion" })?;
    assert_eq!(companion.origin_unknown_since.is_none(), release == SealedRelease::V1_1_2);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release!(a_local_only_registration_is_taken_as_changed);

/// Stores a debt of the copy of `local` at `registration` that waits for a
/// change of the registration, and a deletion of a withdrawn copy there that
/// does as well.
async fn insert_suspended_work(pool: &PgPool, local: i64, registration: &str, withdrawn: &str) -> Result<(), UpgradeTestError> {
    insert(
        pool,
        "forwarded_subscription_redirects",
        vec![
            ("local_subscription_key", Expr::val(local)),
            ("redirect_due_at", Expr::val(None::<DateTime<Utc>>)),
            ("postponements", Expr::val(5_i16)),
            ("registration_id", Expr::val(registration)),
        ],
    )
    .await?;
    insert(
        pool,
        "withdrawn_subscription_copies",
        vec![
            ("withdrawal_due_at", Expr::val(None::<DateTime<Utc>>)),
            ("postponements", Expr::val(5_i16)),
            ("remote_subscription_id", Expr::val(withdrawn)),
            ("registration_id", Expr::val(registration)),
        ],
    )
    .await
}

/// A v1.1.2 tenant recorded what a source refused, and put it off. A comparison
/// it still owed an earlier registration is not cut short.
#[tokio::test]
async fn what_a_local_only_source_refused_is_due_again() -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(SealedRelease::V1_1_2).await?;
    let local = distribute(database.pool()).await?;
    let refused = "urn:ngsi-ld:Subscription:refused-by-local-only";
    insert_suspended_work(database.pool(), local, LOCAL_ONLY, refused).await?;
    insert_suspended_work(database.pool(), local, PLAIN, "urn:ngsi-ld:Subscription:refused-by-plain").await?;
    let replacement = "urn:ngsi-ld:Subscription:replacement";
    insert(
        database.pool(),
        "forwarded_subscription_placements",
        vec![
            ("local_subscription_key", Expr::val(local)),
            ("lease_until", instant("2999-01-01T00:00:00Z")),
            ("debt_key", Expr::val(1_i64)),
            ("postponements", Expr::val(5_i16)),
            ("registration_id", Expr::val(LOCAL_ONLY)),
            ("replacement_subscription_id", Expr::val(replacement)),
        ],
    )
    .await?;
    let claiming = insert_subscription(database.pool(), "urn:ngsi-ld:Subscription:claiming", 1, SUBSCRIBER, Vec::new()).await?;
    insert_companion(
        database.pool(),
        claiming,
        "urn:ngsi-ld:Subscription:claiming-companion",
        "http://hub.example:1056/notifications",
    )
    .await?;
    insert_copy(database.pool(), claiming, LOCAL_ONLY, "urn:ngsi-ld:Subscription:claimed").await?;
    insert(
        database.pool(),
        "forwarded_subscription_placements",
        vec![
            ("local_subscription_key", Expr::val(claiming)),
            ("lease_until", instant("2999-01-01T00:00:00Z")),
            ("refused_since", instant("2025-03-01T00:00:00Z")),
            ("postponements", Expr::val(5_i16)),
            ("registration_id", Expr::val(LOCAL_ONLY)),
        ],
    )
    .await?;
    let earlier = moment("2025-02-01T00:00:00Z")?;
    Query::update()
        .table(name("registration_comparison"))
        .value(name("changed_since"), earlier)
        .to_owned()
        .to_query()
        .execute(database.pool())
        .await?;

    database.migrate_to_current().await?;

    let ledger = SubscriptionForwardingRepository::new(database.pool());
    let mut due = ledger.due_at(&uri(LOCAL_ONLY)?, 100).await?;
    due.sort_by_key(|work| format!("{work:?}"));
    assert_eq!(
        due,
        [
            DueWork::Copy(uri("urn:ngsi-ld:Subscription:claiming")?),
            DueWork::Copy(uri(LOCAL)?),
            DueWork::Deletion(uri(refused)?),
        ]
    );
    let replaced = ledger
        .copy_at(&uri(LOCAL)?, &uri(LOCAL_ONLY)?)
        .await?
        .ok_or(UpgradeTestError::Missing { what: "the copy" })?;
    assert_eq!(replaced.claim, Some(OpenClaim::Replacement(uri(replacement)?)));
    assert_eq!(ledger.due_at(&uri(PLAIN)?, 100).await?, []);
    let page = ledger.next_page(10).await?.ok_or(UpgradeTestError::Missing { what: "the walk" })?;
    assert_eq!(page.start.since, earlier);
    database.drop_database().await?;
    Ok(())
}
