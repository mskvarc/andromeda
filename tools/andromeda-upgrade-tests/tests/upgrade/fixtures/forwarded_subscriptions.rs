//! The local subscriptions a tenant distributed, with the companion and the
//! copies recorded for each, and the read of what those are owed.

use crate::fixtures::{
    statements::{insert, insert_returning, instant, json_document, smallint},
    test_error::UpgradeTestError,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_context_store::subscription_forwarding::repo::SubscriptionForwardingRepository;
use andromeda_subscription_forwarding::{
    redirect_ledger::{RedirectLedger, RedirectTarget},
    source_worklist::{DueWork, SourceWorklist},
};
use sea_query::{Expr, SimpleExpr};
use sonic_rs::json;
use sqlx::PgPool;

/// Inserts the subscription `id` of `kind` (1 an entity subscription, 2 a
/// context source registration subscription) notifying `endpoint`, as v1.0.0
/// wrote it, beside `members`, and returns its key.
pub(crate) async fn insert_subscription(pool: &PgPool, id: &str, kind: i16, endpoint: &str, members: Vec<(&str, SimpleExpr)>) -> Result<i64, UpgradeTestError> {
    let mut row = vec![
        ("id", Expr::val(id)),
        ("kind", smallint(kind)),
        ("status", smallint(1)),
        ("created_at", instant("2025-01-27T21:00:00Z")),
        ("modified_at", instant("2025-01-27T21:00:00Z")),
        ("active_since", instant("2025-01-27T21:00:00Z")),
        ("selected_since", instant("2025-01-27T21:00:00Z")),
        ("notification", json_document(&json!({"endpoint": {"uri": endpoint}}))),
    ];
    if kind == 2 {
        row.push(("context_source_revision", Expr::val(0_i64)));
    }
    row.extend(members);
    insert_returning(pool, "subscriptions", "subscription_key", row).await
}

/// Inserts the companion `id` of the subscription `local`, notifying `endpoint`.
pub(crate) async fn insert_companion(pool: &PgPool, local: i64, id: &str, endpoint: &str) -> Result<(), UpgradeTestError> {
    let companion = insert_subscription(pool, id, 2, endpoint, Vec::new()).await?;
    insert(
        pool,
        "subscription_companions",
        vec![
            ("local_subscription_key", Expr::val(local)),
            ("companion_subscription_key", Expr::val(companion)),
        ],
    )
    .await
}

/// Inserts the copy `remote` of the subscription `local` at `registration`'s
/// source.
pub(crate) async fn insert_copy(pool: &PgPool, local: i64, registration: &str, remote: &str) -> Result<(), UpgradeTestError> {
    insert(
        pool,
        "forwarded_subscriptions",
        vec![
            ("local_subscription_key", Expr::val(local)),
            ("registration_id", Expr::val(registration)),
            ("remote_subscription_id", Expr::val(remote)),
        ],
    )
    .await
}

/// The identifier `raw` names.
pub(crate) fn uri(raw: &str) -> Result<Identifier, UpgradeTestError> {
    Ok(raw.parse()?)
}

/// What an update is owed to: a local subscription, and its companion or one of
/// its copies.
pub(crate) type Owed = (Identifier, RedirectTarget);

/// Every companion and copy whose update has fallen due.
pub(crate) async fn overdue(ledger: &SubscriptionForwardingRepository) -> Result<Vec<Owed>, UpgradeTestError> {
    let mut owed: Vec<Owed> = ledger
        .overdue_companions(100)
        .await?
        .into_iter()
        .map(|local| (local, RedirectTarget::Companion))
        .collect();
    let mut after = None;
    while let Some(source) = ledger.next_source(after.as_ref()).await? {
        owed.extend(ledger.due_at(&source, 100).await?.into_iter().filter_map(|work| match work {
            DueWork::Copy(local) => Some((local, RedirectTarget::CopyAt(source.clone()))),
            DueWork::Deletion(_) => None,
        }));
        after = Some(source);
    }
    Ok(owed)
}
