//! The companion and the copies a v1.0.0 tenant placed notify the receiver
//! v1.0.0 served, below its path for the notifications of context sources.
//! After the upgrade the tenant is due at once while it has not adopted the
//! terms this build places copies under and carried them to what was placed
//! before. They are owed to the companion and to every copy, one whose claim is
//! open included, since its source may hold what an earlier send left. A
//! companion or copy updated owes nothing, and adopting the same terms again
//! owes nothing anew.
//!
//! A tenant of v1.1.1 adopted its receiver, which its companions hold already,
//! so they stay as they are and its copies alone owe an update. From then on
//! another default of `splitEntities` is owed to the copies of the subscriptions
//! that leave the member out, and to nothing else. A subscription v1.1.1 gave no
//! companion is owed one.
//!
//! A copy the earlier release placed is replaced, withdrawn and deleted by the
//! records of this build like one this build placed, and one it was still
//! placing stays claimed. Neither release recorded the context sources a
//! subscription came through, so its companion is marked with the instant of the
//! upgrade.

use crate::fixtures::{
    registrations::insert_registration,
    rehearsal::at,
    statements::{insert, insert_returning, instant, json_document, name, read_column, smallint},
    test_error::UpgradeTestError,
};
use andromeda_configuration::schema::database::name_cache::NameCacheConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_http_headers::via::Via;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::subscription::{NotificationParams, SubscriptionStatus};
use andromeda_postgresql_context_store::{
    pending_work::context_obligations::context_obligations,
    subscription::repo::SubscriptionRepository,
    subscription_forwarding::repo::SubscriptionForwardingRepository,
};
use andromeda_postgresql_name_dictionary::{name_cache::NameCache, schema_epoch::SchemaEpoch};
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_subscription::{
    forwarding_hook::ForwardedCopy,
    notifying_since::{NotifyingRestart, SinceRestart},
    store::{SubscriptionFields, subscription_records::SubscriptionRecords},
};
use andromeda_subscription_forwarding::{
    companion_comparison::CompanionComparison,
    copy_members::CopyMember,
    forwarded_claim::{ForwardedClaim, HeldCopy, OpenClaim, PlacementRecord, SettledPlacement},
    mapping::{NotifyingRecord, RecordedCopy, SubscriptionForwardingStore},
    placement_terms::PlacementTerms,
    receiver::ReceiverEndpoint,
    redirect_ledger::{CopyStanding, DebtKey, RedirectLedger, RedirectTarget},
    reduced_copy::FilterCarriage,
    source_worklist::{DueWork, SourceWorklist},
    withdrawal_ledger::{CopyAbsence, CopyArrival, SourceDeletions, WithdrawalLedger},
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use chrono::{DateTime, TimeDelta, Utc};
use enumset::EnumSet;
use pretty_assertions::assert_eq;
use sea_query::{Expr, Query, SimpleExpr};
use sonic_rs::json;
use sqlx::PgPool;
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};
use url::Url;

/// The origin the hub advertises before and after the upgrade.
const ADVERTISED: &str = "http://hub.example:1056";

/// The receiver v1.0.0 placed its companions and copies with.
const V1_0_0_RECEIVER: &str = "http://hub.example:1056/ngsi-ld/v1/notifications";

/// The local subscription.
const LOCAL: &str = "urn:ngsi-ld:Subscription:local";

/// The companion mirroring the local subscription.
const COMPANION: &str = "urn:ngsi-ld:Subscription:companion";

/// The registration of the source holding the copy v1.0.0 placed.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:placed";

/// The copy v1.0.0 placed.
const COPY: &str = "urn:ngsi-ld:Subscription:copy";

/// The registration of the source a copy is being placed at after the upgrade.
const CLAIMED_SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:claimed";

/// The copy being placed after the upgrade, its claim still open.
const CLAIMED_COPY: &str = "urn:ngsi-ld:Subscription:claimed";

/// Inserts the subscription `id` of `kind` (1 an entity subscription, 2 a
/// context source registration subscription) notifying `endpoint`, as v1.0.0
/// wrote it, beside `members`, and returns its key.
async fn insert_subscription(pool: &PgPool, id: &str, kind: i16, endpoint: &str, members: Vec<(&str, SimpleExpr)>) -> Result<i64, UpgradeTestError> {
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

/// Inserts the copy `remote` of the subscription `local` at `registration`'s
/// source.
async fn insert_copy(pool: &PgPool, local: i64, registration: &str, remote: &str) -> Result<(), UpgradeTestError> {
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
fn uri(raw: &str) -> Result<Identifier, UpgradeTestError> {
    Ok(raw.parse()?)
}

/// The terms this build places copies under below [`ADVERTISED`], in a
/// deployment whose default of `splitEntities` prescribes `default_carriage`.
fn terms(default_carriage: FilterCarriage) -> Result<PlacementTerms, UpgradeTestError> {
    Ok(PlacementTerms {
        receiver: ReceiverEndpoint::from_advertised(&Url::parse(ADVERTISED)?).ok_or(UpgradeTestError::Missing { what: "the receiver" })?,
        default_carriage,
    })
}

/// What an update is owed to: a local subscription, and its companion or one of
/// its copies.
type Owed = (Identifier, RedirectTarget);

/// The debt of [`LOCAL`] for its copy at `registration`.
fn owed_copy(registration: &str) -> Result<Owed, UpgradeTestError> {
    Ok((uri(LOCAL)?, RedirectTarget::CopyAt(uri(registration)?)))
}

/// The copy `remote` at `registration`.
fn copy(registration: &str, remote: &str) -> Result<ForwardedCopy, UpgradeTestError> {
    Ok(ForwardedCopy {
        registration: uri(registration)?,
        remote_subscription: uri(remote)?,
    })
}

/// The record of the copy of `local` at `registration`.
async fn recorded(ledger: &SubscriptionForwardingRepository, local: &Identifier, registration: &Identifier) -> Result<RecordedCopy, UpgradeTestError> {
    ledger.copy_at(local, registration).await?.ok_or(UpgradeTestError::Missing { what: "the copy" })
}

/// The debt of the copy of `local` at `registration`.
async fn debt_of(ledger: &SubscriptionForwardingRepository, local: &Identifier, registration: &Identifier) -> Result<DebtKey, UpgradeTestError> {
    recorded(ledger, local, registration)
        .await?
        .debt
        .ok_or(UpgradeTestError::Missing { what: "the debt of the copy" })
}

/// Record that the source of the copy of `local` at `registration` took the
/// update it is owed.
async fn take_update(ledger: &SubscriptionForwardingRepository, local: &Identifier, registration: &Identifier) -> Result<(), UpgradeTestError> {
    let debt = debt_of(ledger, local, registration).await?;
    ledger.copy_updated(local, registration, debt, EnumSet::only(CopyMember::Q)).await?;
    Ok(())
}

/// Adopt `terms` and carry them to every companion and copy placed before, one
/// of each in a page, as the background pass does.
async fn adopt(ledger: &SubscriptionForwardingRepository, terms: &PlacementTerms) -> Result<(), UpgradeTestError> {
    ledger.adopt_terms(terms).await?;
    while ledger.owe_adopted_receiver(1).await? > 0 {}
    while ledger.owe_adopted_terms(1).await? > 0 {}
    Ok(())
}

/// Every companion and copy whose update has fallen due.
async fn overdue(ledger: &SubscriptionForwardingRepository) -> Result<Vec<Owed>, UpgradeTestError> {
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

#[tokio::test]
async fn a_v1_0_0_companion_and_settled_copy_owe_an_update_once_the_terms_of_this_build_are_adopted() -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(SealedRelease::V1_0_0).await?;
    let local = insert_subscription(database.pool(), LOCAL, 1, "https://subscriber.example.com/notify", Vec::new()).await?;
    let companion = insert_subscription(database.pool(), COMPANION, 2, V1_0_0_RECEIVER, Vec::new()).await?;
    insert(
        database.pool(),
        "subscription_companions",
        vec![
            ("local_subscription_key", Expr::val(local)),
            ("companion_subscription_key", Expr::val(companion)),
        ],
    )
    .await?;
    insert_registration(database.pool(), SOURCE, &json!({})).await?;
    insert_copy(database.pool(), local, SOURCE, COPY).await?;

    database.migrate_to_current().await?;

    insert_registration(database.pool(), CLAIMED_SOURCE, &json!({})).await?;
    insert_copy(database.pool(), local, CLAIMED_SOURCE, CLAIMED_COPY).await?;
    insert(
        database.pool(),
        "forwarded_subscription_placements",
        vec![
            ("local_subscription_key", Expr::val(local)),
            ("lease_until", instant("2999-01-01T00:00:00Z")),
            ("registration_id", Expr::val(CLAIMED_SOURCE)),
        ],
    )
    .await?;
    let terms = terms(FilterCarriage::Keep)?;
    let due = context_obligations(database.pool(), Some(&terms))
        .await
        .map_err(UpgradeTestError::Obligation)?
        .subscription_forwarding
        .map(SystemTime::from);
    assert!(
        due.is_some_and(|due| due <= SystemTime::now()),
        "terms not yet adopted are due at once: {due:?}"
    );

    let ledger = SubscriptionForwardingRepository::new(database.pool());
    ledger.adopt_terms(&terms).await?;
    assert_eq!(overdue(&ledger).await?, [], "the adoption itself owes nothing");
    assert_eq!(
        ledger.standing_of(&uri(COPY)?).await?,
        Some(CopyStanding::Outdated),
        "a copy of earlier terms is behind before it is owed them"
    );
    adopt(&ledger, &terms).await?;
    let mut owed = overdue(&ledger).await?;
    owed.sort_by_key(|debt| format!("{debt:?}"));
    let mut every = vec![(uri(LOCAL)?, RedirectTarget::Companion), owed_copy(SOURCE)?, owed_copy(CLAIMED_SOURCE)?];
    every.sort_by_key(|debt| format!("{debt:?}"));
    assert_eq!(owed, every);

    let (local, source) = (uri(LOCAL)?, uri(SOURCE)?);
    let linked = ledger.companion_of(&local).await?.ok_or(UpgradeTestError::Missing { what: "the companion" })?;
    assert_eq!((linked.id.as_ref(), linked.came_through.as_ref()), (Some(&uri(COMPANION)?), None));
    assert!(linked.origin_unknown_since.is_some(), "v1.0.0 recorded no source the subscription came through");
    let debt = linked.debt.ok_or(UpgradeTestError::Missing {
        what: "the debt of the companion",
    })?;
    ledger.companion_updated(&local, debt).await?;
    assert_eq!(
        recorded(&ledger, &local, &source).await?.held,
        EnumSet::all(),
        "what the source holds is not known, so it may hold every member"
    );
    take_update(&ledger, &local, &source).await?;
    assert_eq!(recorded(&ledger, &local, &source).await?.held, EnumSet::only(CopyMember::Q));
    take_update(&ledger, &local, &uri(CLAIMED_SOURCE)?).await?;
    ledger.adopt_terms(&terms).await?;
    assert_eq!(overdue(&ledger).await?, []);
    let due = context_obligations(database.pool(), Some(&terms))
        .await
        .map_err(UpgradeTestError::Obligation)?
        .subscription_forwarding
        .map(SystemTime::from);
    assert!(due.is_some_and(|due| due > SystemTime::now()), "only the open claim's lease is left: {due:?}");
    database.drop_database().await?;
    Ok(())
}

/// The subscription that states `splitEntities` of its own.
const STATED: &str = "urn:ngsi-ld:Subscription:stated";

/// The registration of a second source holding a copy of [`LOCAL`].
const SECOND_SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:second";

/// The copy of [`LOCAL`] at the second source.
const SECOND_COPY: &str = "urn:ngsi-ld:Subscription:second-copy";

#[tokio::test]
async fn a_v1_1_1_copy_owes_one_update_and_another_split_default_owes_one_to_the_copies_that_follow_it() -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(SealedRelease::V1_1_1).await?;
    let whole = terms(FilterCarriage::Keep)?;
    let receiver = whole.receiver.url().as_str().to_owned();
    insert(database.pool(), "subscription_receiver", vec![("receiver", Expr::val(receiver.as_str()))]).await?;
    let local = insert_subscription(database.pool(), LOCAL, 1, "https://subscriber.example.com/notify", Vec::new()).await?;
    let companion = insert_subscription(database.pool(), COMPANION, 2, &receiver, Vec::new()).await?;
    insert(
        database.pool(),
        "subscription_companions",
        vec![
            ("local_subscription_key", Expr::val(local)),
            ("companion_subscription_key", Expr::val(companion)),
        ],
    )
    .await?;
    let stated = insert_subscription(
        database.pool(),
        STATED,
        1,
        "https://subscriber.example.com/notify",
        vec![("split_entities", Expr::val(false))],
    )
    .await?;
    for source in [SOURCE, SECOND_SOURCE] {
        insert_registration(database.pool(), source, &json!({})).await?;
    }
    insert_copy(database.pool(), local, SOURCE, COPY).await?;
    insert_copy(database.pool(), local, SECOND_SOURCE, SECOND_COPY).await?;
    insert_copy(database.pool(), stated, SOURCE, CLAIMED_COPY).await?;
    insert(
        database.pool(),
        "forwarded_subscription_claims",
        vec![
            ("local_subscription_key", Expr::val(stated)),
            ("lease_until", instant("2999-01-01T00:00:00Z")),
            ("registration_id", Expr::val(SOURCE)),
        ],
    )
    .await?;

    database.migrate_to_current().await?;

    let ledger = SubscriptionForwardingRepository::new(database.pool());
    assert_eq!(
        recorded(&ledger, &uri(STATED)?, &uri(SOURCE)?).await?.claim,
        Some(OpenClaim::Recorded),
        "a copy its source has not confirmed is sent again after the upgrade"
    );
    adopt(&ledger, &whole).await?;
    let mut owed = overdue(&ledger).await?;
    owed.sort_by_key(|debt| format!("{debt:?}"));
    let missing = (uri(STATED)?, RedirectTarget::Companion);
    let mut every = vec![
        missing.clone(),
        owed_copy(SOURCE)?,
        owed_copy(SECOND_SOURCE)?,
        (uri(STATED)?, RedirectTarget::CopyAt(uri(SOURCE)?)),
    ];
    every.sort_by_key(|debt| format!("{debt:?}"));
    assert_eq!(owed, every, "every copy owes one update, and no companion that is linked");
    let given = ledger
        .companion_of(&missing.0)
        .await?
        .and_then(|state| state.debt)
        .ok_or(UpgradeTestError::Missing {
            what: "the debt of the missing companion",
        })?;
    ledger.companion_updated(&missing.0, given).await?;
    for (local, source) in [(LOCAL, SOURCE), (LOCAL, SECOND_SOURCE), (STATED, SOURCE)] {
        take_update(&ledger, &uri(local)?, &uri(source)?).await?;
    }
    assert_eq!(overdue(&ledger).await?, []);

    let split = terms(FilterCarriage::Strip)?;
    adopt(&ledger, &split).await?;
    let mut owed = overdue(&ledger).await?;
    owed.sort_by_key(|debt| format!("{debt:?}"));
    let mut following = vec![owed_copy(SOURCE)?, owed_copy(SECOND_SOURCE)?];
    following.sort_by_key(|debt| format!("{debt:?}"));
    assert_eq!(owed, following, "the subscription that states splitEntities follows no default");

    // A broker that stops after the first update and starts again adopts the
    // terms it adopted before.
    take_update(&ledger, &uri(LOCAL)?, &uri(SOURCE)?).await?;
    adopt(&ledger, &split).await?;
    assert_eq!(overdue(&ledger).await?, [owed_copy(SECOND_SOURCE)?]);
    for (copy, standing) in [(COPY, CopyStanding::UpToDate), (SECOND_COPY, CopyStanding::Outdated)] {
        let notifying = ledger.notifying_copy(&uri(copy)?).await?;
        assert_eq!(notifying.map(|copy| copy.local), Some(uri(LOCAL)?), "{copy}");
        assert_eq!(ledger.standing_of(&uri(copy)?).await?, Some(standing), "{copy}");
    }
    database.drop_database().await?;
    Ok(())
}

/// The copy sent to take the place of [`COPY`].
const REPLACEMENT: &str = "urn:ngsi-ld:Subscription:replacement";

/// The copy sent to take the place of [`REPLACEMENT`].
const LATER_REPLACEMENT: &str = "urn:ngsi-ld:Subscription:later-replacement";

/// The lease a placement of these tests holds its claim for.
const LEASE: Duration = Duration::from_secs(60);

/// The copy [`SECOND_COPY`], claimed at `second` and refused there, leaves its
/// record and is owed its deletion, which stands even at a source that takes
/// none.
async fn a_refused_copy_is_owed_its_deletion(
    ledger: &SubscriptionForwardingRepository,
    local: &Identifier,
    second: &Identifier,
) -> Result<(), UpgradeTestError> {
    let refused = uri(SECOND_COPY)?;
    assert_eq!(ledger.withdraw_claimed(local, second, &refused).await?, Some(copy(SECOND_SOURCE, SECOND_COPY)?));
    assert_eq!(ledger.withdraw_claimed(local, second, &refused).await?, None, "its claim has ended");
    assert_eq!(ledger.copy_at(local, second).await?, None);
    ledger.suspend_withdrawal(&refused).await?;
    assert_eq!(
        ledger.deletions_at(second).await?,
        SourceDeletions::Outstanding,
        "a source that takes no deletion keeps the copy"
    );
    ledger.withdrawn(&refused).await?;
    Ok(())
}

/// A replacement its source notifies under is held as it was first sent, so it
/// settles the debt of that state and leaves the one a later change wrote. The
/// copy goes on under [`LATER_REPLACEMENT`] and ends under [`REPLACEMENT`] again.
async fn a_notified_replacement_settles_the_debt_it_was_sent_for(
    ledger: &SubscriptionForwardingRepository,
    local: &Identifier,
    source: &Identifier,
) -> Result<(), UpgradeTestError> {
    let later = uri(LATER_REPLACEMENT)?;
    let notified = SettledPlacement {
        claimed: later.clone(),
        assigned: later.clone(),
        held: HeldCopy::EarlierSend,
    };
    adopt(ledger, &terms(FilterCarriage::Strip)?).await?;
    let sent_for = debt_of(ledger, local, source).await?;
    ledger.claim_replacement(local, source, &later, sent_for, LEASE).await?;
    adopt(ledger, &terms(FilterCarriage::Keep)?).await?;
    let since = debt_of(ledger, local, source).await?;
    ledger.suspend(local, source, sent_for).await?;
    assert!(
        overdue(ledger).await?.contains(&owed_copy(SOURCE)?),
        "the debt written since keeps the instant it is due at"
    );

    assert_eq!(ledger.settle_forwarded(local, source, &notified).await?, PlacementRecord::Settled);
    let standing = recorded(ledger, local, source).await?;
    assert_eq!((&standing.remote, standing.debt, standing.claim), (&later, Some(since), None));
    ledger.withdrawn(&uri(REPLACEMENT)?).await?;

    ledger.claim_replacement(local, source, &uri(REPLACEMENT)?, since, LEASE).await?;
    let notified = SettledPlacement {
        claimed: uri(REPLACEMENT)?,
        assigned: uri(REPLACEMENT)?,
        held: HeldCopy::EarlierSend,
    };
    assert_eq!(ledger.settle_forwarded(local, source, &notified).await?, PlacementRecord::Settled);
    assert_eq!(recorded(ledger, local, source).await?.debt, None, "nothing changed since that one was sent");
    ledger.withdrawn(&later).await?;
    Ok(())
}

/// The upgrade owes a companion to `local`, which had none, and linking one leaves
/// that debt as it is. A companion linked once it is settled owes the copies.
async fn a_companion_owed_since_the_upgrade_is_linked(ledger: &SubscriptionForwardingRepository, local: &Identifier) -> Result<(), UpgradeTestError> {
    let companion = uri(COMPANION)?;
    assert_eq!(
        ledger.link_companion(local, &companion).await?,
        None,
        "the companion was owed since the upgrade"
    );
    let linked = ledger.companion_of(local).await?.ok_or(UpgradeTestError::Missing { what: "the companion" })?;
    assert_eq!((linked.id.as_ref(), linked.origin_unknown_since), (Some(&companion), None));
    let owed = linked.debt.ok_or(UpgradeTestError::Missing {
        what: "the debt of the companion",
    })?;
    ledger.companion_updated(local, owed).await?;
    assert!(
        ledger.link_companion(local, &companion).await?.is_some(),
        "the copies a linked companion calls for are still to be placed"
    );
    assert_eq!(ledger.local_of_companion(&companion).await?.as_ref(), Some(local));
    Ok(())
}

/// A copy v1.0.0 placed stays recorded, and notifies, beside the one claimed to
/// take its place, until the source has accepted the other. It is then owed its
/// deletion, as each copy is that a withdrawal takes from the records.
#[tokio::test]
async fn a_v1_0_0_copy_is_replaced_and_withdrawn_like_one_this_build_placed() -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(SealedRelease::V1_0_0).await?;
    let key = insert_subscription(database.pool(), LOCAL, 1, "https://subscriber.example.com/notify", Vec::new()).await?;
    insert_subscription(database.pool(), COMPANION, 2, V1_0_0_RECEIVER, Vec::new()).await?;
    insert_registration(database.pool(), SOURCE, &json!({})).await?;
    insert_registration(database.pool(), SECOND_SOURCE, &json!({})).await?;
    insert_copy(database.pool(), key, SOURCE, COPY).await?;
    database.migrate_to_current().await?;

    let ledger = SubscriptionForwardingRepository::new(database.pool());
    let (local, source, second) = (uri(LOCAL)?, uri(SOURCE)?, uri(SECOND_SOURCE)?);
    let (placed, replacement) = (uri(COPY)?, uri(REPLACEMENT)?);

    a_companion_owed_since_the_upgrade_is_linked(&ledger, &local).await?;

    adopt(&ledger, &terms(FilterCarriage::Keep)?).await?;
    let first = debt_of(&ledger, &local, &source).await?;
    assert_eq!(
        ledger.claim_replacement(&local, &source, &replacement, first, LEASE).await?,
        ForwardedClaim::Claimed
    );
    assert_eq!(
        ledger.claim_replacement(&local, &source, &uri(SECOND_COPY)?, first, LEASE).await?,
        ForwardedClaim::Declined,
        "a placement is open"
    );
    let claimed = recorded(&ledger, &local, &source).await?;
    assert_eq!((&claimed.remote, claimed.claim), (&placed, Some(OpenClaim::Replacement(replacement.clone()))));
    for (remote, record) in [(&placed, NotifyingRecord::Settled), (&replacement, NotifyingRecord::Claimed)] {
        let notifying = ledger.notifying_copy(remote).await?;
        assert_eq!(
            notifying.map(|copy| (copy.local, copy.sender, copy.record)),
            Some((local.clone(), source.clone(), record)),
            "{remote}"
        );
    }
    let settled = SettledPlacement {
        claimed: replacement.clone(),
        assigned: replacement.clone(),
        held: HeldCopy::AsSent {
            members: CopyMember::Q | CopyMember::ExpiresAt,
            settles: Some(first),
        },
    };
    assert_eq!(ledger.settle_forwarded(&local, &source, &settled).await?, PlacementRecord::Settled);
    let standing = recorded(&ledger, &local, &source).await?;
    assert_eq!(
        (&standing.remote, standing.held, standing.debt, standing.claim),
        (&replacement, CopyMember::Q | CopyMember::ExpiresAt, None, None)
    );
    assert_eq!(
        ledger.deletions_at(&source).await?,
        SourceDeletions::Confirmed,
        "the deletion was not tried yet"
    );
    ledger.postpone_withdrawal(&placed).await?;
    assert_eq!(ledger.deletions_at(&source).await?, SourceDeletions::Outstanding);
    ledger.withdrawn(&placed).await?;
    assert_eq!(ledger.deletions_at(&source).await?, SourceDeletions::Confirmed);
    a_notified_replacement_settles_the_debt_it_was_sent_for(&ledger, &local, &source).await?;

    assert_eq!(
        ledger.claim_forwarded(&local, &second, &uri(SECOND_COPY)?, LEASE).await?,
        ForwardedClaim::Claimed
    );
    assert_eq!(
        ledger.claim_forwarded(&local, &second, &uri(CLAIMED_COPY)?, LEASE).await?,
        ForwardedClaim::Declined
    );
    let mut held = ledger.forwarded_of(&local).await?;
    held.sort_by_key(|copy| format!("{copy:?}"));
    let mut both = vec![copy(SOURCE, REPLACEMENT)?, copy(SECOND_SOURCE, SECOND_COPY)?];
    both.sort_by_key(|copy| format!("{copy:?}"));
    assert_eq!(held, both);
    ledger.postpone(&local, &RedirectTarget::CopyAt(second.clone())).await?;
    a_refused_copy_is_owed_its_deletion(&ledger, &local, &second).await?;
    assert_eq!(ledger.settle_forwarded(&local, &second, &settled).await?, PlacementRecord::Gone);

    assert_eq!(ledger.withdraw_every_copy(&local).await?, [copy(SOURCE, REPLACEMENT)?]);
    assert_eq!(ledger.withdraw_copy(&local, &source).await?, []);
    assert_eq!(ledger.due_at(&source, 100).await?, [], "the withdrawal itself asks first");
    assert_eq!(ledger.notifying_copy(&replacement).await?, None);
    assert_eq!(ledger.standing_of(&replacement).await?, None);
    ledger.owe_withdrawal(&copy(SOURCE, REPLACEMENT)?, CopyArrival::Settled).await?;
    ledger.withdrawn(&replacement).await?;
    let due = context_obligations(database.pool(), Some(&terms(FilterCarriage::Keep)?))
        .await
        .map_err(UpgradeTestError::Obligation)?
        .subscription_forwarding;
    assert!(due.is_some(), "the companion is still owed its update");
    database.drop_database().await?;
    Ok(())
}

/// The companion of the deleted subscription.
const DELETED_COMPANION: &str = "urn:ngsi-ld:Subscription:deleted-companion";

/// The deletion of a subscription and the expiry of one write what they owe in
/// the transaction of the change, so a broker that stops right after either
/// finds the copies it still has to delete. The companion of a deleted
/// subscription goes with it, since nothing would name it afterwards.
#[tokio::test]
async fn the_copies_of_a_deleted_and_of_an_expired_subscription_are_owed_their_withdrawal() -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(SealedRelease::V1_0_0).await?;
    let deleted = insert_subscription(database.pool(), LOCAL, 1, "https://subscriber.example.com/notify", Vec::new()).await?;
    let expiring = insert_subscription(
        database.pool(),
        STATED,
        1,
        "https://subscriber.example.com/notify",
        vec![("expires_at", instant("2026-01-01T00:00:00Z"))],
    )
    .await?;
    for (local, companion) in [(expiring, COMPANION), (deleted, DELETED_COMPANION)] {
        let companion = insert_subscription(database.pool(), companion, 2, V1_0_0_RECEIVER, Vec::new()).await?;
        insert(
            database.pool(),
            "subscription_companions",
            vec![
                ("local_subscription_key", Expr::val(local)),
                ("companion_subscription_key", Expr::val(companion)),
            ],
        )
        .await?;
    }
    insert_registration(database.pool(), SOURCE, &json!({})).await?;
    insert_copy(database.pool(), deleted, SOURCE, COPY).await?;
    insert_copy(database.pool(), expiring, SOURCE, SECOND_COPY).await?;
    database.migrate_to_current().await?;

    let ledger = SubscriptionForwardingRepository::new(database.pool());
    let epoch = Arc::new(SchemaEpoch::new());
    let attribute_names = Arc::new(NameCache::<AttributeName>::new(database.pool(), &NameCacheConfig::default(), &epoch));
    let store = SubscriptionRepository::new(database.pool(), attribute_names);
    assert_eq!(store.delete(&ContextTarget::Live, &uri(LOCAL)?).await?, 1);
    let mut left: Vec<String> = read_column(database.pool(), "subscriptions", "id").await?;
    left.sort_unstable();
    assert_eq!(left, [COMPANION, STATED], "the companion goes with its subscription");
    ledger.postpone_withdrawal(&uri(COPY)?).await?;
    assert_eq!(
        ledger.deletions_at(&uri(SOURCE)?).await?,
        SourceDeletions::Outstanding,
        "the copy of the deleted subscription is owed its deletion"
    );
    assert_eq!(store.delete(&ContextTarget::Live, &uri(LOCAL)?).await?, 0);

    let expired = store.expire_due(&ContextTarget::Live, Utc::now()).await?;
    assert_eq!(expired, [uri(STATED)?]);
    let owing = ledger
        .companion_of(&uri(STATED)?)
        .await?
        .ok_or(UpgradeTestError::Missing { what: "the companion" })?;
    assert!(owing.debt.is_some(), "the companion of an expired subscription is owed its withdrawal");
    database.drop_database().await?;
    Ok(())
}

/// The answer of a source that it holds none ends the deletion of a copy that can
/// no longer be on its way there. What is owed at a registration outlives it no
/// further than its row.
#[tokio::test]
async fn a_deletion_ends_once_the_copy_cannot_arrive_or_its_registration_is_gone() -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(SealedRelease::V1_1_1).await?;
    insert_registration(database.pool(), SOURCE, &json!({})).await?;
    database.migrate_to_current().await?;
    let ledger = SubscriptionForwardingRepository::new(database.pool());
    let (awaited, settled, orphan) = (uri(COPY)?, uri(SECOND_COPY)?, uri(REPLACEMENT)?);

    ledger.owe_withdrawal(&copy(SOURCE, COPY)?, CopyArrival::OpenFor(LEASE)).await?;
    ledger.owe_withdrawal(&copy(SOURCE, SECOND_COPY)?, CopyArrival::Settled).await?;
    ledger.owe_withdrawal(&copy(SECOND_SOURCE, REPLACEMENT)?, CopyArrival::Settled).await?;
    assert_eq!(ledger.await_arrival(&awaited).await?, CopyAbsence::Open);
    assert_eq!(ledger.await_arrival(&settled).await?, CopyAbsence::Final);

    assert_eq!(ledger.forget_orphan(&settled).await?, CopyAbsence::Open, "its registration has a row");
    assert_eq!(ledger.forget_orphan(&orphan).await?, CopyAbsence::Final);
    let mut owed: Vec<String> = read_column(database.pool(), "withdrawn_subscription_copies", "remote_subscription_id").await?;
    owed.sort_unstable();
    let mut left = vec![COPY.to_owned(), SECOND_COPY.to_owned()];
    left.sort_unstable();
    assert_eq!(owed, left);
    database.drop_database().await?;
    Ok(())
}

/// Have a registration noted as written at `at`, as its transaction does.
async fn note_registration_at(pool: &PgPool, at: DateTime<Utc>) -> Result<(), UpgradeTestError> {
    Query::update()
        .table(name("registration_comparison"))
        .value(name("changed_since"), at)
        .to_owned()
        .to_query()
        .execute(pool)
        .await?;
    Ok(())
}

/// One walk over the companions serves every registration written before it began.
/// What is written meanwhile is for the next one, and a page counts once it was
/// compared.
#[tokio::test]
async fn the_companions_are_walked_once_for_the_registrations_written_before() -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(SealedRelease::V1_1_1).await?;
    for (local, companion) in [(LOCAL, COMPANION), (STATED, DELETED_COMPANION)] {
        insert_subscription(database.pool(), local, 1, "https://subscriber.example.com/notify", Vec::new()).await?;
        insert_subscription(database.pool(), companion, 2, V1_0_0_RECEIVER, Vec::new()).await?;
    }
    database.migrate_to_current().await?;
    let ledger = SubscriptionForwardingRepository::new(database.pool());
    for (local, companion) in [(LOCAL, COMPANION), (STATED, DELETED_COMPANION)] {
        ledger.link_companion(&uri(local)?, &uri(companion)?).await?;
    }
    assert_eq!(ledger.next_page(1).await?, None, "the upgrade asks for no walk");

    let first = DateTime::UNIX_EPOCH + TimeDelta::days(20_000);
    let second = first + TimeDelta::minutes(5);
    note_registration_at(database.pool(), first).await?;
    let mut walked = Vec::new();
    for noted in [None, Some(second), None, None, None, None] {
        let Some(page) = ledger.next_page(1).await? else {
            break;
        };
        assert_eq!(
            ledger.next_page(1).await?.as_ref(),
            Some(&page),
            "a page not recorded as compared is read again"
        );
        if let Some(noted) = noted {
            note_registration_at(database.pool(), noted).await?;
        }
        ledger.compared(&page).await?;
        walked.push((page.start.since, page.companions));
    }
    let walk = |since| -> Result<_, UpgradeTestError> { Ok([(since, vec![uri(LOCAL)?]), (since, vec![uri(STATED)?]), (since, Vec::new())]) };
    assert_eq!(walked, [walk(first)?, walk(second)?].concat());
    assert_eq!(ledger.next_page(1).await?, None);

    note_registration_at(database.pool(), Utc::now()).await?;
    assert_eq!(ledger.next_page(1).await?, None, "its notification is given a minute");
    database.drop_database().await?;
    Ok(())
}

/// The fields of an active subscription that notifies by `notification` and
/// selects nothing of its own.
const fn fields(notification: &NotificationParams) -> SubscriptionFields<'_> {
    SubscriptionFields {
        subscription_name: None,
        description: None,
        entities: None,
        watched_attributes: None,
        notification_trigger: None,
        time_interval: None,
        q: None,
        geo_q: None,
        scope_q: None,
        csf: None,
        dataset_id: None,
        is_active: true,
        notification: Some(notification),
        expires_at: None,
        throttling: None,
        temporal_q: None,
        expand_values: None,
        json_keys: None,
        lang: None,
        jsonld_context: None,
        local_only: false,
        split_entities: None,
        ngsild_conformance: None,
    }
}

/// The broker that placed a subscription here knows more of its way with every
/// update it is sent itself, so the chain grows until it names every source. A
/// client's request that came through a proxy names the proxy alone and changes
/// nothing.
#[tokio::test]
async fn a_v1_1_1_subscription_learns_its_way_here_from_the_updates_that_reach_it() -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(SealedRelease::V1_1_1).await?;
    insert_subscription(database.pool(), LOCAL, 1, "https://subscriber.example.com/notify", Vec::new()).await?;
    database.migrate_to_current().await?;

    let ledger = SubscriptionForwardingRepository::new(database.pool());
    let epoch = Arc::new(SchemaEpoch::new());
    let attribute_names = Arc::new(NameCache::<AttributeName>::new(database.pool(), &NameCacheConfig::default(), &epoch));
    let store = SubscriptionRepository::new(database.pool(), attribute_names);
    let notification: NotificationParams = sonic_rs::from_value(&json!({"endpoint": {"uri": "https://subscriber.example.com/notify"}}))?;
    let local = uri(LOCAL)?;
    let restart = NotifyingRestart {
        active: SinceRestart::Kept,
        selected: SinceRestart::Kept,
    };
    let placer: &[&str] = &["1.1 broker-b"];
    let whole_way: &[&str] = &["1.1 broker-a", "1.1 broker-b"];
    for (named, recorded) in [
        (&[][..], &[][..]),
        (placer, placer),
        (whole_way, whole_way),
        (placer, whole_way),
        (&["1.1 proxy"], whole_way),
        (&[], whole_way),
    ] {
        let updated = store
            .update_subscription(
                &ContextTarget::Live,
                &local,
                &fields(&notification),
                SubscriptionStatus::Active,
                restart,
                Via::from_elements(named)?.as_ref(),
            )
            .await?;
        assert_eq!(updated, 1);
        let state = ledger.companion_of(&local).await?;
        assert_eq!(state.and_then(|state| state.came_through), Via::from_elements(recorded)?, "after {named:?}");
    }
    database.drop_database().await?;
    Ok(())
}
