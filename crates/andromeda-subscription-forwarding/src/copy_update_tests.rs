//! What a copy is sent when the local subscription is updated, and after its
//! source did not take the update (clauses 5.8.1.4 and 5.8.2.4), run against a
//! service wired to in-memory doubles. The source decides the filters its copy
//! carries (clause 5.8.6), so every copy ends up holding the filters the
//! subscriber holds.

use crate::{
    copy_members::CopyMember,
    reassembly_harness::{
        ReassemblyScene,
        SceneSpec,
        forwarding_maps::{ForwardingMaps, PlacementStanding},
        identifier,
        scripted_answers::{InTurn, Meanwhile, Switched},
        subscribing_source::SubscribingSource,
    },
    redirect_ledger::RedirectTarget,
    withdrawal_ledger::{CopyArrival, WithdrawalLedger},
};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use enumset::EnumSet;
use sonic_rs::{JsonValueTrait, Value, json};
use std::sync::{Arc, OnceLock};
use wiremock::ResponseTemplate;

/// The registration of the source holding the copy.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:updated";

/// The identifier of the copy the source took before the update.
const PLACED: &str = "urn:ngsi-ld:Subscription:placed-before-the-update";

/// The `q` the subscriber replaced the first one with, as the store holds it.
const REPLACED_Q: &str = r#""https://example.org/terms/speed">50"#;

/// The NGSI-LD Null (clause 4.5.0), which deletes a member.
const NULL: &str = "urn:ngsi-ld:null";

/// The debt of the copy at [`SOURCE`].
fn owed() -> RedirectTarget {
    RedirectTarget::CopyAt(identifier(SOURCE))
}

/// A scene whose local subscription, as `members` updated it, has the copy
/// [`PLACED`] at the source of `registration`, which holds `held` of it.
async fn scene(registration: &ContextSourceRegistration, members: Value, held: EnumSet<CopyMember>) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        subscription_members: members,
        registrations: vec![registration.clone()],
        copies: vec![ForwardedCopy {
            registration: identifier(SOURCE),
            remote_subscription: identifier(PLACED),
        }],
        held_members: held,
        ..SceneSpec::default()
    })
    .await
}

/// The `q` members of the bodies in `sent`, `None` for one that names no `q`.
fn filters_of(sent: &[Value]) -> Vec<Option<&str>> {
    sent.iter().map(|body| body.get("q").and_then(|q| q.as_str())).collect()
}

/// The bodies of the updates the source received.
async fn update_bodies(source: &SubscribingSource) -> Vec<Value> {
    source.updated().await.into_iter().map(|(_, body)| body).collect()
}

/// The path a deletion of the copy [`PLACED`] is sent to.
fn placed_path() -> String {
    format!("/ngsi-ld/v1/subscriptions/{PLACED}")
}

/// A 400 refuses the update as sent, so no later one of it is taken, and the
/// copy is replaced by one with the filter the subscriber holds, then deleted.
#[tokio::test]
async fn a_copy_whose_source_refuses_the_update_is_placed_again_with_the_new_filter() {
    let source = SubscribingSource::start_updating(&identifier(SOURCE), ResponseTemplate::new(400))
        .await
        .advertising_updates();
    let scene = scene(&source.stored(), json!({"q": REPLACED_Q}), EnumSet::only(CopyMember::Q)).await;

    scene.update().await;

    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
    pretty_assertions::assert_eq!(source.deleted().await, vec![placed_path()]);
    pretty_assertions::assert_eq!(filters_of(&source.placed().await), vec![Some(REPLACED_Q)]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![identifier(PLACED)]);
    assert!(!scene.maps().owes(&owed()), "the replacement holds the subscription as it stands");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new());
}

/// Clause 5.8.1.4 updates a copy only where the registration indicates
/// support for the Update Subscription operation, so elsewhere the copy is
/// replaced by one with the filter the subscriber holds.
#[tokio::test]
async fn a_copy_at_a_registration_that_takes_no_update_is_replaced_by_an_update() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene(&source.stored(), json!({"q": REPLACED_Q}), EnumSet::empty()).await;

    scene.update().await;

    pretty_assertions::assert_eq!(source.updated().await, Vec::<(String, Value)>::new());
    pretty_assertions::assert_eq!(source.deleted().await, vec![placed_path()]);
    pretty_assertions::assert_eq!(filters_of(&source.placed().await), vec![Some(REPLACED_Q)]);
}

/// A 503 (RFC 9110 section 15.6.4) depends on the moment the update came. The
/// copy still holds the `q` the update deleted, so the update stays owed and
/// the next one deletes it, whichever update of the subscription that is.
#[tokio::test]
async fn an_update_a_source_gave_no_verdict_on_is_sent_again_with_its_deletions() {
    for by_a_later_update in [false, true] {
        let source = SubscribingSource::start_updating(&identifier(SOURCE), InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(204)))
            .await
            .advertising_updates();
        let scene = scene(&source.stored(), json!({}), EnumSet::only(CopyMember::Q)).await;

        scene.update().await;
        pretty_assertions::assert_eq!(scene.maps().seconds_until_due(&owed()), Some(60), "the update is owed with its retry ahead");

        if by_a_later_update {
            scene.update().await;
        } else {
            scene.maps().make_due();
            scene.settle_overdue().await.expect("the pass runs");
        }

        pretty_assertions::assert_eq!(filters_of(&update_bodies(&source).await), vec![Some(NULL); 2]);
        assert!(!scene.maps().owes(&owed()), "the copy the source took owes nothing");
        pretty_assertions::assert_eq!(source.placed().await, Vec::<Value>::new());
    }
}

/// An update that got no verdict may have reached the source, so what the copy
/// held before and what the update gave it both count as held. A subscription
/// that then loses all of it has each member deleted there.
#[tokio::test]
async fn an_unanswered_update_leaves_what_it_gave_and_what_was_held_to_be_deleted() {
    let source = SubscribingSource::start_updating(&identifier(SOURCE), InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(204)))
        .await
        .advertising_updates();
    let scene = scene(&source.stored(), json!({"q": REPLACED_Q}), EnumSet::only(CopyMember::Throttling)).await;

    scene.update().await;
    scene.store_local(&json!({}));
    scene.update().await;

    let sent = update_bodies(&source).await;
    pretty_assertions::assert_eq!(filters_of(&sent), vec![Some(REPLACED_Q), Some(NULL)]);
    pretty_assertions::assert_eq!(sent.iter().map(|body| body["throttling"].as_str()).collect::<Vec<_>>(), vec![Some(NULL); 2]);
}

/// An update deletes what the source holds and the subscription lacks, and names
/// nothing else, so one that deletes no member sends no NGSI-LD Null however
/// many members the subscription lacks. Once the source has taken a deletion the
/// next update does not repeat it.
#[tokio::test]
async fn an_update_names_as_deleted_only_what_the_source_holds() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene(&source.stored(), json!({"q": REPLACED_Q}), CopyMember::Q | CopyMember::ExpiresAt).await;

    scene.update().await;
    scene.update().await;

    let sent = update_bodies(&source).await;
    pretty_assertions::assert_eq!(
        sent.iter()
            .map(|body| body.get("expiresAt").and_then(|value| value.as_str()))
            .collect::<Vec<_>>(),
        vec![Some(NULL), None]
    );
    for member in ["description", "scopeQ", "throttling", "csf"] {
        assert!(sent.iter().all(|body| body.get(member).is_none()), "{member}: {sent:?}");
    }
}

/// V1.5.1 clause 5.5.8 deletes no member of a Subscription, so a 1.5 source
/// would keep any member the subscriber deleted: a `q` it decides by, or an
/// `expiresAt` that ends its notifications. Its copy is replaced by one without
/// the member. An update that takes nothing from the copy is sent as it is.
#[tokio::test]
async fn a_member_deleted_at_a_source_that_reads_no_deletion_leaves_with_the_copy() {
    for (held, patches, placements) in [
        (EnumSet::only(CopyMember::Q), 0, 1),
        (EnumSet::only(CopyMember::ExpiresAt), 0, 1),
        (EnumSet::only(CopyMember::Throttling), 0, 1),
        (EnumSet::empty(), 1, 0),
    ] {
        let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
        let scene = scene(&source.stored_conforming_to("1.5"), json!({}), held).await;

        scene.update().await;

        pretty_assertions::assert_eq!(source.updated().await.len(), patches, "{held:?}");
        let placed = source.placed().await;
        pretty_assertions::assert_eq!(placed.len(), placements, "{held:?}");
        assert!(
            placed.iter().all(|copy| copy.get("expiresAt").is_none() && copy.get("q").is_none()),
            "{placed:?}"
        );
        assert!(!scene.maps().owes(&owed()), "{held:?}");
    }
}

/// Clause 5.8.1.4 removes the filters from the copy once entities may be
/// split, and the copy placed before still holds them.
#[tokio::test]
async fn an_update_that_splits_entities_takes_the_filters_from_the_copy() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene(&source.stored(), json!({"q": REPLACED_Q, "splitEntities": true}), EnumSet::only(CopyMember::Q)).await;

    scene.update().await;

    pretty_assertions::assert_eq!(filters_of(&update_bodies(&source).await), vec![Some(NULL)]);
}

/// A source whose registration offers the creation of subscriptions and not
/// their deletion would keep every copy an update replaced, so it is given no
/// further one: the copy it has stays recorded and outdated, and nothing is sent
/// until the subscription or the registration changes.
#[tokio::test]
async fn a_source_that_deletes_no_copy_is_given_no_further_one() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene(&source.stored_offering(&["createSubscription"]), json!({"q": REPLACED_Q}), EnumSet::empty()).await;

    for _ in 0..3 {
        scene.update().await;
    }
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.placed().await, Vec::<Value>::new());
    pretty_assertions::assert_eq!(scene.maps().recorded_at(&identifier(SOURCE)), Some(identifier(PLACED)));
    assert!(scene.maps().owes(&owed()), "the copy stays outdated");
    pretty_assertions::assert_eq!(scene.maps().seconds_until_due(&owed()), None, "nothing wakes the tenant for it");

    scene.registrations().replace(source.stored());
    scene.maps().owe_registration_update(&identifier(SOURCE));
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(filters_of(&source.placed().await), vec![Some(REPLACED_Q)]);
    pretty_assertions::assert_eq!(source.deleted().await, vec![placed_path()]);
}

/// A 1.5 source whose copy cannot be replaced is still sent what it reads of the
/// update, the receiver among it, and the copy stays outdated, since the source
/// keeps the member the update deletes.
#[tokio::test]
async fn an_irreplaceable_copy_at_a_source_that_reads_no_deletion_takes_the_rest_of_the_update() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let mut registration = source.stored_conforming_to("1.5");
    registration.access.operations = source.stored_offering(&["updateSubscription"]).access.operations;
    let scene = scene(&registration, json!({"q": REPLACED_Q}), CopyMember::Q | CopyMember::ExpiresAt).await;

    scene.update().await;

    let sent = update_bodies(&source).await;
    pretty_assertions::assert_eq!(filters_of(&sent), vec![Some(REPLACED_Q)]);
    assert!(sent[0].get("expiresAt").is_none(), "{sent:?}");
    assert!(scene.maps().owes(&owed()), "the source still holds the expiresAt");
    pretty_assertions::assert_eq!(scene.maps().seconds_until_due(&owed()), None);
}

/// A source that accepts a replacement and then fails to delete the copy it
/// replaced holds two. It is asked to delete the first until it has, and every
/// update until then stays owed rather than leaving another copy there.
#[tokio::test]
async fn a_source_that_failed_to_delete_a_copy_is_given_no_further_one_until_it_has() {
    let deletion = Switched::to(ResponseTemplate::new(503));
    let source = SubscribingSource::start_scripted(&identifier(SOURCE), ResponseTemplate::new(201), ResponseTemplate::new(204), deletion.clone()).await;
    let scene = scene(&source.stored(), json!({"q": REPLACED_Q}), EnumSet::empty()).await;

    for _ in 0..3 {
        scene.update().await;
    }
    pretty_assertions::assert_eq!(source.placed().await.len(), 1);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(PLACED)]);
    assert!(scene.maps().owes(&owed()), "the later updates stay owed");

    deletion.switch(ResponseTemplate::new(204));
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new());
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.placed().await.len(), 2);
    assert!(!scene.maps().owes(&owed()));
}

/// A 404 says the source holds no copy (clause 5.8.2.4), so placing one leaves
/// it with one, whether or not it deletes subscriptions and whatever it has yet
/// to delete.
#[tokio::test]
async fn a_source_that_lost_its_copy_is_given_another_whatever_deletions_it_takes() {
    for operations in [
        ["createSubscription", "updateSubscription"].as_slice(),
        ["createSubscription", "updateSubscription", "deleteSubscription"].as_slice(),
    ] {
        let source = SubscribingSource::start_scripted(
            &identifier(SOURCE),
            ResponseTemplate::new(201),
            ResponseTemplate::new(404),
            ResponseTemplate::new(503),
        )
        .await;
        let scene = scene(&source.stored_offering(operations), json!({"q": REPLACED_Q}), EnumSet::empty()).await;
        let undeleted = ForwardedCopy {
            registration: identifier(SOURCE),
            remote_subscription: identifier("urn:ngsi-ld:Subscription:undeleted"),
        };
        scene
            .maps()
            .owe_withdrawal(&undeleted, CopyArrival::Settled)
            .await
            .expect("the deletion is owed");
        scene
            .maps()
            .postpone_withdrawal(&undeleted.remote_subscription)
            .await
            .expect("the deletion is put off");

        scene.update().await;

        pretty_assertions::assert_eq!(filters_of(&source.placed().await), vec![Some(REPLACED_Q)], "{operations:?}");
        assert_ne!(scene.maps().recorded_at(&identifier(SOURCE)), Some(identifier(PLACED)), "{operations:?}");
        assert!(!scene.maps().owes(&owed()), "{operations:?}");
    }
}

/// An update no source takes waits without an instant it is due at. One
/// committed while the source was refusing it is another update, which keeps its
/// own.
#[tokio::test]
async fn an_update_committed_while_another_is_refused_for_good_stays_due() {
    let maps = Arc::new(OnceLock::new());
    let overtaking = Meanwhile {
        while_answering: {
            let maps: Arc<OnceLock<Arc<ForwardingMaps>>> = Arc::clone(&maps);
            move || {
                if let Some(maps) = maps.get() {
                    maps.owe_subscription_update();
                }
            }
        },
        answer: ResponseTemplate::new(400),
    };
    let source = SubscribingSource::start_updating(&identifier(SOURCE), overtaking).await;
    let registration = source.stored_offering(&["createSubscription", "updateSubscription"]);
    let scene = scene(&registration, json!({"q": REPLACED_Q}), EnumSet::empty()).await;
    assert!(maps.set(scene.maps()).is_ok(), "the mappings are set once");

    scene.update().await;

    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
    pretty_assertions::assert_eq!(scene.maps().seconds_until_due(&owed()), Some(60));
}

/// A source that never gives a verdict is sent an update again after a minute,
/// then after twice as long each time, and an hour at most. A new update starts
/// over.
#[tokio::test]
async fn the_retries_of_an_update_slow_down_to_one_an_hour() {
    let source = SubscribingSource::start_updating(&identifier(SOURCE), ResponseTemplate::new(500))
        .await
        .advertising_updates();
    let scene = scene(&source.stored(), json!({}), EnumSet::empty()).await;

    scene.update().await;
    let mut delays = vec![scene.maps().seconds_until_due(&owed())];
    for _ in 0..7 {
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
        delays.push(scene.maps().seconds_until_due(&owed()));
    }
    pretty_assertions::assert_eq!(delays, [60, 120, 240, 480, 960, 1_920, 3_600, 3_600].map(Some).to_vec());
    pretty_assertions::assert_eq!(source.updated().await.len(), 8);

    scene.update().await;
    pretty_assertions::assert_eq!(scene.maps().seconds_until_due(&owed()), Some(60));
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(SOURCE)), PlacementStanding::Settled);
}
