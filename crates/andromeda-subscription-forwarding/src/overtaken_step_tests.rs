//! What a step does when a change overtakes it, or when the one before it ended
//! early (clauses 5.8.1.4 and 5.8.2.4), run against a service wired to in-memory
//! doubles.

use crate::{
    copy_members::CopyMember,
    reassembly_harness::{
        ReassemblyScene,
        SceneSpec,
        chain_of,
        companion_subscription,
        default_iri,
        forwarding_maps::PlacementStanding,
        identifier,
        subscribing_source::{SPEED, SubscribingSource},
    },
    redirect_ledger::RedirectTarget,
};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use enumset::EnumSet;
use sonic_rs::{Value, json};
use std::time::Duration;
use tokio::{task::yield_now, time::timeout};
use wiremock::ResponseTemplate;

/// The registration of the source holding the copy.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:overtaken";

/// The copy at [`SOURCE`].
const PLACED: &str = "urn:ngsi-ld:Subscription:placed";

/// The debt of the copy at [`SOURCE`].
fn owed() -> RedirectTarget {
    RedirectTarget::CopyAt(identifier(SOURCE))
}

/// A scene whose local subscription holds `members` and has the copy [`PLACED`]
/// at the source of `registration`.
async fn scene(registration: ContextSourceRegistration, members: Value) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        subscription_members: members,
        registrations: vec![registration],
        copies: vec![ForwardedCopy {
            registration: identifier(SOURCE),
            remote_subscription: identifier(PLACED),
        }],
        held_members: EnumSet::only(CopyMember::Q),
        ..SceneSpec::default()
    })
    .await
}

/// A notification of the companion, giving `reason`, of the registration of
/// `source`.
fn companion_notification(source: &SubscribingSource, reason: &str) -> Value {
    json!({
        "id": "urn:ngsi-ld:Notification:companion",
        "type": "ContextSourceNotification",
        "subscriptionId": companion_subscription().as_str(),
        "notifiedAt": "2026-12-23T12:00:00Z",
        "triggerReason": reason,
        "data": [source.notified()]
    })
}

/// A notification of a Vehicle of `speed` the source generates at noon under
/// [`PLACED`].
fn notified_at_noon(speed: i64) -> Value {
    let mut vehicle = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"});
    vehicle[SPEED] = json!({"type": "Property", "value": speed});
    json!({
        "id": "urn:ngsi-ld:Notification:overtaken",
        "type": "Notification",
        "subscriptionId": PLACED,
        "notifiedAt": "2026-12-23T12:00:00Z",
        "data": [vehicle]
    })
}

/// The members of a subscription to speeds above 50, last written at `written`.
fn above_50_since(written: &str) -> Value {
    json!({"q": format!("\"{SPEED}\">50"), "modifiedAt": written})
}

/// An updated companion is notified of every registration it matches as newly
/// matching (clause 5.11.7), beside the step that sends the update. The source
/// gave that one no verdict, so sending the update for the notification as well
/// would not wait for the retry. A registration that was updated owes its copy
/// something of its own.
#[tokio::test]
async fn an_update_a_source_gave_no_verdict_on_is_not_repeated_by_the_companion() {
    let source = SubscribingSource::start_updating(&identifier(SOURCE), ResponseTemplate::new(503))
        .await
        .advertising_updates();
    let scene = scene(source.stored(), json!({})).await;

    scene.update().await;
    scene
        .post(&companion_notification(&source, "newlyMatching"))
        .await
        .expect("the notification is handled");
    pretty_assertions::assert_eq!(source.updated().await.len(), 1);

    scene
        .post(&companion_notification(&source, "updated"))
        .await
        .expect("the notification is handled");
    pretty_assertions::assert_eq!(source.updated().await.len(), 2);
}

/// The registration no longer matches what the companion mirrors, but the
/// subscription was updated since. Whether the source is to hold a copy is for
/// the step that brings the companion up to date, so a notification that comes
/// before it, and a step that read the rule before the update, leave the copy
/// alone.
#[tokio::test]
async fn a_rule_an_update_overtook_decides_nothing_about_a_copy() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene(source.stored(), json!({"watchedAttributes": [SPEED]})).await;

    scene
        .bring_by_the_rule_before(&identifier(SOURCE), || {
            scene.store_local(&json!({"entities": [{"type": default_iri("Bus")}]}));
            scene.commit_update();
        })
        .await
        .expect("the step ends");
    scene
        .post(&companion_notification(&source, "updated"))
        .await
        .expect("the notification is handled");

    pretty_assertions::assert_eq!(source.updated().await, Vec::<(String, Value)>::new());
    pretty_assertions::assert_eq!(source.deleted().await, Vec::<String>::new());
    assert!(scene.maps().owes(&owed()) && scene.maps().owes(&RedirectTarget::Companion));
}

/// A registration created right after a step read the registrations is notified
/// to the companion before the step has ended. The step misses it, so the
/// notification waits for the step and then places the copy.
#[tokio::test]
async fn a_registration_that_starts_to_match_during_a_step_is_given_its_copy() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    scene.registrations().matched().hold();

    tokio::join!(scene.update(), async {
        timeout(Duration::from_secs(10), scene.registrations().matched().reached())
            .await
            .expect("the step reads the registrations");
        scene.registrations().replace(source.stored());
        let notification = companion_notification(&source, "newlyMatching");
        let (notified, ()) = tokio::join!(scene.post(&notification), async {
            yield_now().await;
            scene.registrations().matched().release();
        });
        notified.expect("the notification is handled");
    });

    pretty_assertions::assert_eq!(source.placed().await.len(), 1);
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(SOURCE)), PlacementStanding::Settled);
}

/// The transaction that creates a subscription owes its companion and records
/// the context sources its request came through, so a creation that ended before
/// its companion existed is completed by the background pass, and still not
/// placed back where it came from.
#[tokio::test]
async fn a_creation_ended_before_its_companion_existed_is_completed_by_the_pass() {
    let forwarder = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:forwarder")).await;
    let other = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:other")).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![forwarder.stored_aliased("broker-a"), other.stored()],
        ..SceneSpec::default()
    })
    .await;
    scene.maps().record_creation(chain_of(&["broker-a"]).as_ref());

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    let companion = scene.linked_companion().expect("a companion is linked");
    assert!(scene.stores(&companion) && !scene.maps().owes(&RedirectTarget::Companion));
    pretty_assertions::assert_eq!(other.placed().await.len(), 1);
    pretty_assertions::assert_eq!(forwarder.placed().await, Vec::<Value>::new());
}

/// Nothing names a companion that was not linked, as when the subscription was
/// deleted while it was created, so nothing would ever delete it. It is deleted
/// at once, and the subscription stays owed one.
#[tokio::test]
async fn a_companion_that_cannot_be_linked_is_deleted_again() {
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    scene.maps().refuse_links();

    scene.create().await;

    pretty_assertions::assert_eq!(scene.linked_companion(), None);
    let deleted = scene.deleted_subscriptions();
    pretty_assertions::assert_eq!(deleted.len(), 1);
    assert!(deleted.iter().all(|companion| !scene.stores(companion)));
    assert!(scene.maps().owes(&RedirectTarget::Companion));
}

/// A source decides the filters its copy carries as it notifies (clause 5.8.6).
/// A notification generated before the subscription was last written was decided
/// by an earlier state of it, though the source holds the present one when it
/// arrives, so the filters are applied here.
#[tokio::test]
async fn a_notification_generated_before_an_update_meets_the_filters_of_the_update() {
    for (written, speed, delivered) in [
        ("2026-12-23T12:00:30Z", 20, false),
        ("2026-12-23T12:00:30Z", 60, true),
        ("2026-12-23T11:59:30Z", 20, true),
    ] {
        let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
        let mut scene = scene(source.stored(), above_50_since(written)).await;

        scene.post(&notified_at_noon(speed)).await.expect("the notification is handled");

        pretty_assertions::assert_eq!(scene.delivered().await.is_some(), delivered, "written {written}, speed {speed}");
    }
}

/// An update committed right after the subscription was read for a notification
/// is owed to the copy by the time the copy is looked at, so the source is not
/// trusted with filters it does not hold yet.
#[tokio::test]
async fn a_copy_that_falls_behind_while_its_notification_is_handled_is_filtered_here() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let mut scene = scene(source.stored(), above_50_since("2026-12-23T11:00:00Z")).await;
    let maps = scene.maps();
    scene.after_the_next_read(move || maps.owe_subscription_update());

    scene.post(&notified_at_noon(20)).await.expect("the notification is handled");

    assert!(scene.delivered().await.is_none());
}

/// A tenant can hold many registrations and few that a subscription to some
/// entities concerns, so those are read by the entities. One that names none
/// concerns every registration.
#[tokio::test]
async fn the_registrations_of_the_selected_entities_alone_are_read_for_a_step() {
    for (members, pages) in [
        (json!({"watchedAttributes": [SPEED]}), 0),
        (json!({"entities": null, "watchedAttributes": [SPEED]}), 1),
    ] {
        let source = SubscribingSource::start(&identifier(SOURCE)).await;
        let scene = ReassemblyScene::start(SceneSpec {
            subscription_members: members.clone(),
            registrations: vec![source.stored()],
            ..SceneSpec::default()
        })
        .await;

        scene.create().await;

        pretty_assertions::assert_eq!(scene.registrations().pages_read(), pages, "{members}");
        pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(SOURCE)), PlacementStanding::Settled, "{members}");
    }
}

/// A broker that withdraws its copy deletes the subscription here, and may do so
/// while the pass is giving it a companion. The step ends without one, and the
/// deletion withdraws the rest.
#[tokio::test]
async fn a_subscription_deleted_while_its_companion_is_created_leaves_nothing_behind() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![source.stored()],
        ..SceneSpec::default()
    })
    .await;
    scene.maps().record_creation(None);
    scene.maps().make_due();
    let maps = scene.maps();
    scene.after_the_next_read(move || maps.delete_local());

    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.placed().await, Vec::<Value>::new());
    pretty_assertions::assert_eq!(scene.linked_companion(), None);
    assert!(scene.deleted_subscriptions().iter().all(|companion| !scene.stores(companion)));
    assert!(!scene.maps().owes(&RedirectTarget::Companion));
}
