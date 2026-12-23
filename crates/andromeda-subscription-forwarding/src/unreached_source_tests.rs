//! What the distributed subscription side still knows after a step was cut off,
//! overtaken or answered by nothing (clauses 5.8.1.4, 5.8.2.4 and 5.8.5.4), run
//! against a service wired to in-memory doubles. Whatever a source holds is
//! recorded here, and whatever it is behind by is owed.

use crate::{
    copy_members::CopyMember,
    reassembly_harness::{
        ReassemblyScene,
        SceneSpec,
        companion_subscription,
        forwarding_maps::{ForwardingMaps, PlacementStanding},
        identifier,
        scripted_answers::{Meanwhile, Switched, already_exists, late_acceptance},
        subscribing_source::{SPEED, SubscribingSource},
    },
    redirect_ledger::RedirectTarget,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use enumset::EnumSet;
use sonic_rs::{JsonValueTrait, Value, json};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use wiremock::ResponseTemplate;

/// The registration of the source holding the first copy.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:unreached-1";

/// The registration of a second source holding a copy.
const SECOND: &str = "urn:ngsi-ld:ContextSourceRegistration:unreached-2";

/// The copy at [`SOURCE`].
const PLACED: &str = "urn:ngsi-ld:Subscription:placed-1";

/// The copy at [`SECOND`].
const PLACED_SECOND: &str = "urn:ngsi-ld:Subscription:placed-2";

/// The `q` of the local subscription once updated, as the store holds it: a
/// speed above 50.
fn updated_q() -> Value {
    json!({"q": format!("\"{SPEED}\">50")})
}

/// How long an impatient scene has a request wait for the sources, and the
/// forwarding timeout of a registration whose source answers late.
const PATIENCE: Duration = Duration::from_millis(200);

/// How long a hanging source takes, and its registration gives it, past the end
/// of every test.
const HANGS_FOR: Duration = Duration::from_secs(60);

/// How long a test waits for what a step does after its request was answered.
const STEP_TIME: Duration = Duration::from_secs(10);

/// Wait until `reached` holds, as it does once a step that outlived its request
/// got there.
async fn until(what: &str, reached: impl Fn() -> bool + Send + Sync) {
    timeout(STEP_TIME, async {
        while !reached() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

/// The debt of the copy at `registration`.
fn copy_at(registration: &str) -> RedirectTarget {
    RedirectTarget::CopyAt(identifier(registration))
}

/// A scene whose local subscription, as `members` updated it, has a copy at
/// each of `registrations`, [`SOURCE`] and [`SECOND`].
async fn scene(registrations: Vec<ContextSourceRegistration>, members: Value) -> ReassemblyScene {
    ReassemblyScene::start(holding_a_copy_at_each(registrations, members)).await
}

/// As [`scene`], but one whose requests wait for the sources for [`PATIENCE`].
async fn impatient_scene(registrations: Vec<ContextSourceRegistration>, members: Value) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        patience: Some(PATIENCE),
        ..holding_a_copy_at_each(registrations, members)
    })
    .await
}

/// Let the request `asked` be answered, which takes no longer than the patience
/// of its scene whatever its sources do.
async fn answered(asked: impl Future<Output = ()> + Send) {
    timeout(STEP_TIME, asked).await.expect("the client is answered while a source hangs");
}

/// What a scene holds whose local subscription, as `members` updated it, has a
/// copy at each of `registrations`.
fn holding_a_copy_at_each(registrations: Vec<ContextSourceRegistration>, members: Value) -> SceneSpec {
    let copies = registrations
        .iter()
        .zip([PLACED, PLACED_SECOND])
        .map(|(registration, remote)| ForwardedCopy {
            registration: registration.id.clone(),
            remote_subscription: identifier(remote),
        })
        .collect();
    SceneSpec {
        subscription_members: members,
        registrations,
        copies,
        held_members: EnumSet::only(CopyMember::Q),
        ..SceneSpec::default()
    }
}

/// The notification a source sends under the copy `copy`, of a Vehicle of
/// `speed`.
fn notification_under(copy: &str, speed: i64) -> Value {
    let mut vehicle = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"});
    vehicle[SPEED] = json!({"type": "Property", "value": speed});
    json!({
        "id": "urn:ngsi-ld:Notification:unreached",
        "type": "Notification",
        "subscriptionId": copy,
        "notifiedAt": "2026-12-23T12:00:00Z",
        "data": [vehicle]
    })
}

/// A `newlyMatching` notification of the companion naming `source`.
fn companion_notification(source: &SubscribingSource) -> Value {
    json!({
        "id": "urn:ngsi-ld:Notification:companion",
        "type": "ContextSourceNotification",
        "subscriptionId": companion_subscription().as_str(),
        "notifiedAt": "2026-12-23T12:00:00Z",
        "triggerReason": "newlyMatching",
        "data": [source.notified()]
    })
}

/// The path a deletion of `copy` is sent to.
fn path_of(copy: &str) -> String {
    format!("/ngsi-ld/v1/subscriptions/{copy}")
}

/// A client is answered while a source hangs, and the other sources have the
/// update by then or soon after. The transaction of the update owes it to every
/// copy, so the end of the process leaves the one at the hanging source owed.
/// What such a copy notifies meets the filters of the subscription here until its
/// source took the update, which the background pass sends.
#[tokio::test]
async fn an_update_ended_at_a_hanging_source_leaves_its_copy_owed_and_filtered_here() {
    let hanging = SubscribingSource::start_updating(&identifier(SOURCE), ResponseTemplate::new(204).set_delay(HANGS_FOR))
        .await
        .advertising_updates();
    let second = SubscribingSource::start(&identifier(SECOND)).await.advertising_updates();
    let mut scene = impatient_scene(vec![hanging.stored_timing_out_after(HANGS_FOR), second.stored()], updated_q()).await;

    answered(scene.update()).await;
    until("the source that answers has the update", || !scene.maps().owes(&copy_at(SECOND))).await;
    scene.stop().await;

    pretty_assertions::assert_eq!(second.updated().await.len(), 1);
    assert!(scene.maps().owes(&copy_at(SOURCE)));
    for (speed, delivered) in [(20, false), (60, true)] {
        scene.post(&notification_under(PLACED, speed)).await.expect("the notification is handled");
        pretty_assertions::assert_eq!(scene.delivered().await.is_some(), delivered, "speed {speed}");
    }

    scene.registrations().replace(second.stored_under(&identifier(SOURCE)));
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(second.updated().await.len(), 2);
    assert!(!scene.maps().owes(&copy_at(SOURCE)));
}

/// A copy that cannot be brought up to date, here because its registration
/// cannot be read, keeps none of the others from it and stays owed.
#[tokio::test]
async fn a_failure_at_one_copy_leaves_it_owed_and_the_others_updated() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let second = SubscribingSource::start(&identifier(SECOND)).await.advertising_updates();
    let scene = scene(vec![source.stored(), second.stored()], updated_q()).await;
    scene.registrations().make_unreadable(&identifier(SOURCE));

    scene.update().await;

    pretty_assertions::assert_eq!(second.updated().await.len(), 1);
    assert!(scene.maps().owes(&copy_at(SOURCE)) && !scene.maps().owes(&copy_at(SECOND)));

    scene.registrations().make_readable();
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
    assert!(!scene.maps().owes(&copy_at(SOURCE)));
}

/// An update committed while an earlier state of the subscription is on its way
/// to the source leaves the copy owed, since the acceptance of the earlier one
/// says nothing of it, and the step of the later update sends it.
#[tokio::test]
async fn the_acceptance_of_an_earlier_state_clears_no_later_debt() {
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
        answer: ResponseTemplate::new(204),
    };
    let source = SubscribingSource::start_updating(&identifier(SOURCE), overtaking).await.advertising_updates();
    let scene = scene(vec![source.stored()], updated_q()).await;
    assert!(maps.set(scene.maps()).is_ok(), "the mappings are set once");

    scene.update().await;
    assert!(scene.maps().owes(&copy_at(SOURCE)), "the later update stays owed");

    scene.follow_write().await;
    pretty_assertions::assert_eq!(source.updated().await.len(), 2);
}

/// A source that is down when its copy is to be replaced holds the copy still,
/// so it stays recorded, routed and owed, and what it notifies is relayed under
/// the filters of the subscription. Once the source is back it is given the
/// replacement, and the copy is deleted there. A 401 can come from credentials
/// that ran out, whatever the source holds, so a replacement it refuses with one
/// is deleted there before another is sent.
#[tokio::test]
async fn a_copy_whose_source_is_down_when_it_is_replaced_is_kept_until_the_source_is_back() {
    for status in [503, 401] {
        let placement = Switched::to(ResponseTemplate::new(status));
        let deletion = Switched::to(ResponseTemplate::new(status));
        let source = SubscribingSource::start_scripted(&identifier(SOURCE), placement.clone(), ResponseTemplate::new(204), deletion.clone()).await;
        let mut scene = scene(vec![source.stored()], updated_q()).await;

        scene.update().await;

        pretty_assertions::assert_eq!(scene.maps().recorded_at(&identifier(SOURCE)), Some(identifier(PLACED)), "{status}");
        assert!(!source.deleted().await.contains(&path_of(PLACED)), "{status}");
        assert!(!scene.router().unregistered().contains(&identifier(PLACED)), "{status}");
        assert!(scene.maps().owes(&copy_at(SOURCE)), "{status}");
        for (speed, delivered) in [(20, false), (60, true)] {
            scene.post(&notification_under(PLACED, speed)).await.expect("the notification is handled");
            pretty_assertions::assert_eq!(scene.delivered().await.is_some(), delivered, "{status}, speed {speed}");
        }

        placement.switch(ResponseTemplate::new(201));
        deletion.switch(ResponseTemplate::new(204));
        for _ in 0..2 {
            scene.maps().make_due();
            scene.settle_overdue().await.expect("the pass runs");
        }

        let replacement = scene.maps().recorded_at(&identifier(SOURCE)).expect("a copy is recorded");
        assert_ne!(replacement, identifier(PLACED), "{status}");
        pretty_assertions::assert_eq!(source.deleted().await.last(), Some(&path_of(PLACED)), "{status}");
        assert!(!scene.maps().owes(&copy_at(SOURCE)), "{status}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new(), "{status}");
        scene
            .post(&notification_under(replacement.as_str(), 60))
            .await
            .expect("the replacement notifies under its own identifier");
        assert!(scene.delivered().await.is_some(), "{status}");
    }
}

/// A source that gives a replacement no answer in time may hold it. A
/// notification under the copy it replaces is relayed until one comes under the
/// replacement, which shows that the source holds both. From then on the first
/// copy is owed its deletion and notifies nobody, so a change reaches the
/// subscriber once, and the replacement is not sent again.
#[tokio::test]
async fn a_replacement_its_source_notifies_under_takes_the_place_of_the_copy() {
    let source = SubscribingSource::start_answering(&identifier(SOURCE), late_acceptance()).await;
    let registration = source.stored_timing_out_after(PATIENCE);
    let mut scene = scene(vec![registration], updated_q()).await;

    scene.update().await;

    let replacement = scene.maps().claimed()[0].remote_subscription.clone();
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(SOURCE)), PlacementStanding::Claimed);
    for copy in [PLACED, replacement.as_str()] {
        scene.post(&notification_under(copy, 60)).await.expect("the notification is handled");
        assert!(scene.delivered().await.is_some(), "{copy}");
    }

    pretty_assertions::assert_eq!(scene.maps().recorded_at(&identifier(SOURCE)), Some(replacement));
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(PLACED)]);
    assert!(!scene.maps().owes(&copy_at(SOURCE)), "the replacement was sent as the subscription stands");
    assert!(scene.post(&notification_under(PLACED, 60)).await.is_err(), "the replaced copy notifies nobody");

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.placed().await.len(), 1);
    pretty_assertions::assert_eq!(source.deleted().await, vec![path_of(PLACED)]);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new());
}

/// A replacement no notification came under is sent again under its identifier,
/// and the copy it replaces is deleted once the source accepts it. An update
/// committed since the first send stays owed, since the source may hold the
/// replacement as it was sent then.
#[tokio::test]
async fn a_replacement_that_got_no_answer_is_sent_again() {
    let placement = Switched::to(late_acceptance());
    let source = SubscribingSource::start_answering(&identifier(SOURCE), placement.clone()).await;
    let scene = scene(vec![source.stored_timing_out_after(PATIENCE)], updated_q()).await;

    scene.update().await;
    let replacement = scene.maps().claimed()[0].remote_subscription.clone();
    scene.commit_update();
    placement.switch(already_exists());
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    let sent: Vec<Identifier> = source
        .placed()
        .await
        .iter()
        .map(|copy| identifier(copy["id"].as_str().expect("a copy names its identifier")))
        .collect();
    pretty_assertions::assert_eq!(sent, vec![replacement.clone(), replacement.clone()]);
    pretty_assertions::assert_eq!(scene.maps().recorded_at(&identifier(SOURCE)), Some(replacement));
    pretty_assertions::assert_eq!(source.deleted().await, vec![path_of(PLACED)]);
    assert!(scene.maps().owes(&copy_at(SOURCE)), "the update committed since stays owed");
}

/// Clause 5.8.5.4 deletes the copies of a deleted subscription. A source that is
/// down then holds its copy still, so the deletion stays owed, is spaced like
/// every retry, and ends once the source answers that it holds none.
#[tokio::test]
async fn a_copy_whose_source_is_down_when_its_subscription_is_deleted_is_deleted_later() {
    let deletion = Switched::to(ResponseTemplate::new(503));
    let source = SubscribingSource::start_scripted(&identifier(SOURCE), ResponseTemplate::new(201), ResponseTemplate::new(204), deletion.clone()).await;
    let scene = scene(vec![source.stored()], json!({})).await;

    scene.delete_with(async {}).await.expect("the deletion is followed");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(PLACED)]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![companion_subscription()]);
    let refused = scene.post(&notification_under(PLACED, 60)).await;
    assert!(refused.is_err(), "a withdrawn copy notifies nobody");

    deletion.switch(ResponseTemplate::new(404));
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.deleted().await.len(), 1, "the retry is not due yet");
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.deleted().await.len(), 2);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new());
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![companion_subscription(), identifier(PLACED)]);
}

/// A subscription deleted while a copy of it is on its way leaves a source that
/// accepts the copy, and nothing that records it. The placement deletes it
/// again.
#[tokio::test]
async fn a_copy_accepted_after_its_subscription_was_deleted_is_deleted_again() {
    let maps = Arc::new(OnceLock::new());
    let deleted_meanwhile = Meanwhile {
        while_answering: {
            let maps: Arc<OnceLock<Arc<ForwardingMaps>>> = Arc::clone(&maps);
            move || {
                if let Some(maps) = maps.get() {
                    maps.delete_local();
                }
            }
        },
        answer: ResponseTemplate::new(201),
    };
    let source = SubscribingSource::start_answering(&identifier(SOURCE), deleted_meanwhile).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![source.stored()],
        ..SceneSpec::default()
    })
    .await;
    assert!(maps.set(scene.maps()).is_ok(), "the mappings are set once");

    scene.place_at(&source.stored()).await.expect("the placement is settled");

    let sent = scene.maps().claimed()[0].remote_subscription.clone();
    pretty_assertions::assert_eq!(source.deleted().await, vec![path_of(sent.as_str())]);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new());
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![sent]);
}

/// A source that hangs holds up its own copy alone. A registration that starts
/// to match meanwhile is given its copy while the update of the other one still
/// waits.
#[tokio::test]
async fn a_companion_notification_is_not_held_up_by_a_source_that_hangs() {
    let hanging = SubscribingSource::start_updating(&identifier(SOURCE), ResponseTemplate::new(204).set_delay(HANGS_FOR))
        .await
        .advertising_updates();
    let late = SubscribingSource::start(&identifier(SECOND)).await;
    let scene = impatient_scene(vec![hanging.stored_timing_out_after(HANGS_FOR)], json!({})).await;

    answered(scene.update()).await;
    scene.registrations().replace(late.stored());
    scene.post(&companion_notification(&late)).await.expect("the notification is handled");

    until("the source that starts to match is given its copy", || {
        scene.maps().placement_at(&identifier(SECOND)) == PlacementStanding::Settled
    })
    .await;
    pretty_assertions::assert_eq!(late.placed().await.len(), 1);
    assert!(scene.maps().owes(&copy_at(SOURCE)), "the other source still hangs");
    scene.stop().await;
}

/// The copies a new subscription calls for are claimed before the first is
/// sent, so a creation that ends at a hanging source leaves a companion that is
/// linked and routed, and a claim for the copy it did not place. The client is
/// answered meanwhile, and the other source has its copy.
#[tokio::test]
async fn a_creation_ended_at_a_hanging_source_leaves_its_copy_claimed() {
    let hanging = SubscribingSource::start_answering(&identifier(SOURCE), ResponseTemplate::new(201).set_delay(HANGS_FOR)).await;
    let second = SubscribingSource::start(&identifier(SECOND)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![hanging.stored_timing_out_after(HANGS_FOR), second.stored()],
        patience: Some(PATIENCE),
        ..SceneSpec::default()
    })
    .await;

    answered(scene.create()).await;
    until("the source that answers holds its copy", || {
        scene.maps().placement_at(&identifier(SECOND)) == PlacementStanding::Settled
    })
    .await;
    scene.stop().await;

    let companion = scene.linked_companion().expect("a companion is linked");
    assert!(scene.router().registered().contains(&companion), "the companion is routed");
    assert!(!scene.maps().owes(&RedirectTarget::Companion));
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(SOURCE)), PlacementStanding::Claimed);

    scene.registrations().replace(second.stored_under(&identifier(SOURCE)));
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    let placed = second.placed().await;
    pretty_assertions::assert_eq!(placed.len(), 2);
    assert!(placed.iter().all(|copy| copy["entities"].is_array()), "{placed:?}");
}
