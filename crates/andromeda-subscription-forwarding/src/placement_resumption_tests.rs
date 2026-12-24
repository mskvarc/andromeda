//! What becomes of a reduced copy whose placement was cut off before its
//! source answered (clause 5.8.1.4), run against a service wired to in-memory
//! doubles.

use crate::{
    reassembly_harness::{
        ReassemblyScene,
        SceneSpec,
        forwarding_maps::PlacementStanding,
        identifier,
        scripted_answers::{InTurn, Switched, already_exists, late_acceptance},
        subscribing_source::{SPEED, SubscribingSource},
    },
    redirect_ledger::RedirectTarget,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use chrono::{TimeDelta, Utc};
use futures::future::join;
use sonic_rs::{JsonValueTrait, Value, json};
use std::time::Duration;
use tokio::{task::yield_now, time::timeout};
use wiremock::ResponseTemplate;

/// The registration of the source the copy is placed at.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:resumed";

/// How long a test lets a placement held on its routing run before it drops
/// it, as the request deadline would.
const CUT_OFF_AFTER: Duration = Duration::from_millis(200);

/// The forwarding timeout of a registration whose source answers late.
const FORWARDING_TIMEOUT: Duration = Duration::from_secs(1);

/// A scene whose registration store holds `registrations`.
async fn scene_keeping(registrations: Vec<ContextSourceRegistration>) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        registrations,
        ..SceneSpec::default()
    })
    .await
}

/// Place a copy at `registration` with its routing held, and drop the
/// placement once it has waited [`CUT_OFF_AFTER`], after its claim and before
/// its send.
async fn cut_off_placement(scene: &ReassemblyScene, registration: &ContextSourceRegistration) {
    scene.router().hold_routing();
    let cut_off = timeout(CUT_OFF_AFTER, scene.place_at(registration)).await;
    assert!(cut_off.is_err(), "the placement waits on its held routing until it is dropped");
    scene.router().release_routing();
}

/// The identifier of every copy the source received, in the order they came.
async fn placed_ids(source: &SubscribingSource) -> Vec<Identifier> {
    source
        .placed()
        .await
        .iter()
        .map(|copy| identifier(copy["id"].as_str().expect("a placed copy names its identifier")))
        .collect()
}

/// The identifier the first claim at [`SOURCE`] recorded.
fn first_claimed(scene: &ReassemblyScene) -> Identifier {
    let claimed = scene.maps().claimed();
    let first = claimed.first().expect("a copy was claimed");
    pretty_assertions::assert_eq!(first.registration, identifier(SOURCE));
    first.remote_subscription.clone()
}

/// Where the placement at [`SOURCE`] stands.
fn placement(scene: &ReassemblyScene) -> PlacementStanding {
    scene.maps().placement_at(&identifier(SOURCE))
}

/// A notification the source sends under the copy `copy`, of one `Vehicle`
/// holding the Property its registration names.
fn notification_under(copy: &Identifier) -> Value {
    json!({
        "id": "urn:ngsi-ld:Notification:resumed",
        "type": "Notification",
        "subscriptionId": copy.as_str(),
        "notifiedAt": "2026-11-09T12:00:00Z",
        "data": [{"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", (SPEED): {"type": "Property", "value": 40}}]
    })
}

/// A placement answered at once is settled, so the resumption has nothing to
/// place again even after every lease has run out.
#[tokio::test]
async fn a_copy_its_source_accepted_is_settled_and_never_placed_again() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_keeping(vec![source.stored()]).await;

    scene.place_at(&source.stored()).await.expect("the copy is placed");
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(placed_ids(&source).await, vec![first_claimed(&scene)]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled);
}

/// A placement the request deadline cuts off between its claim and its send
/// leaves its claim and no copy at the source. While the claim's lease runs, a
/// pass leaves it alone. Once the lease has run out, the pass sends the copy
/// under the identifier claimed, the claim is settled, and a notification the
/// source sends under the copy reaches the subscriber.
#[tokio::test]
async fn a_placement_cut_off_between_its_claim_and_its_send_is_placed_again_once_its_lease_runs_out() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let mut scene = scene_keeping(vec![source.stored()]).await;

    cut_off_placement(&scene, &source.stored()).await;
    let claimed = first_claimed(&scene);
    pretty_assertions::assert_eq!(placed_ids(&source).await, Vec::<Identifier>::new());
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Claimed, "the cut-off claim stays under its lease");

    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(placed_ids(&source).await, Vec::<Identifier>::new());

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(placed_ids(&source).await, vec![claimed.clone()]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled);
    pretty_assertions::assert_eq!(scene.router().registered(), vec![claimed.clone()]);
    scene.post(&notification_under(&claimed)).await.expect("the notification is handled");
    let delivered = scene.delivered().await.expect("the subscriber is sent the notification");
    pretty_assertions::assert_eq!(delivered["data"][0]["id"], json!("urn:ngsi-ld:Vehicle:1"));
}

/// The steps of a copy run one after the other, so a claim the next one finds
/// was left by a placement that ended. An update sends the copy at once
/// under the identifier claimed, not under one minted for it, and as the
/// subscription stands then.
#[tokio::test]
async fn an_update_sends_an_abandoned_copy_under_its_identifier_as_the_subscription_stands() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_keeping(vec![source.stored()]).await;

    cut_off_placement(&scene, &source.stored()).await;
    let claimed = first_claimed(&scene);
    scene.store_local(&json!({"description": "updated since"}));
    scene.update().await;

    pretty_assertions::assert_eq!(placed_ids(&source).await, vec![claimed.clone()]);
    pretty_assertions::assert_eq!(source.placed().await[0]["description"], json!("updated since"));
    pretty_assertions::assert_eq!(scene.maps().claimed().len(), 1);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled);
    assert!(
        !scene.maps().owes(&RedirectTarget::CopyAt(identifier(SOURCE))),
        "what was sent settles the update"
    );
}

/// A source that held the copy without answering in time answers the copy
/// sent again with `AlreadyExists`, which settles the claim and keeps the
/// route, so the source holds one copy.
#[tokio::test]
async fn a_copy_that_got_no_answer_in_time_is_sent_again_and_settled_by_already_exists() {
    let source = SubscribingSource::start_answering(&identifier(SOURCE), InTurn::new(late_acceptance(), already_exists())).await;
    let registration = source.stored_timing_out_after(FORWARDING_TIMEOUT);
    let scene = scene_keeping(vec![registration.clone()]).await;

    scene.place_at(&registration).await.expect("the placement is settled");
    let claimed = first_claimed(&scene);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Claimed, "a copy that got no answer stays claimed");
    pretty_assertions::assert_eq!(scene.router().registered(), vec![claimed.clone()]);

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(placed_ids(&source).await, vec![claimed.clone(), claimed.clone()]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled);
    pretty_assertions::assert_eq!(scene.router().registered(), vec![claimed.clone(), claimed]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), Vec::<Identifier>::new());
}

/// A source that never stored the copy it did not answer in time accepts the
/// copy sent again, which settles the claim.
#[tokio::test]
async fn a_copy_that_got_no_answer_in_time_is_sent_again_and_settled_by_its_acceptance() {
    let source = SubscribingSource::start_answering(&identifier(SOURCE), InTurn::new(late_acceptance(), ResponseTemplate::new(201))).await;
    let registration = source.stored_timing_out_after(FORWARDING_TIMEOUT);
    let scene = scene_keeping(vec![registration.clone()]).await;

    scene.place_at(&registration).await.expect("the placement is settled");
    let claimed = first_claimed(&scene);
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(placed_ids(&source).await, vec![claimed.clone(), claimed]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled);
    pretty_assertions::assert_eq!(scene.router().unregistered(), Vec::<Identifier>::new());
}

/// A source can refuse the copy sent again while it holds the one the earlier
/// send left, so the claim ends with the deletion of that one, which stays owed
/// until the source answers it. Nothing it notifies meanwhile is relayed.
#[tokio::test]
async fn a_copy_sent_again_and_refused_is_deleted_at_its_source() {
    let deletion = Switched::to(ResponseTemplate::new(503));
    let source = SubscribingSource::start_scripted(
        &identifier(SOURCE),
        InTurn::new(late_acceptance(), ResponseTemplate::new(400)),
        ResponseTemplate::new(204),
        deletion.clone(),
    )
    .await;
    let registration = source.stored_timing_out_after(FORWARDING_TIMEOUT);
    let scene = scene_keeping(vec![registration.clone()]).await;

    scene.place_at(&registration).await.expect("the placement is settled");
    let claimed = first_claimed(&scene);
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(placed_ids(&source).await, vec![claimed.clone(), claimed.clone()]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Absent);
    pretty_assertions::assert_eq!(source.deleted().await, vec![format!("/ngsi-ld/v1/subscriptions/{claimed}")]);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![claimed.clone()]);
    assert!(scene.post(&notification_under(&claimed)).await.is_err(), "a withdrawn copy notifies nobody");

    deletion.switch(ResponseTemplate::new(204));
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![claimed]);
}

/// The source may hold the copy a send that got no answer in time left, and a
/// 503 to the copy sent again (RFC 9110 section 15.6.4) depends on the moment it
/// came, so it says nothing of what the source holds. The claim and the route
/// stay under a new lease and nothing is removed, so a pass once the lease has
/// run out sends the copy once more.
#[tokio::test]
async fn a_copy_sent_again_that_its_unavailable_source_did_not_rule_on_stays_claimed() {
    let source = SubscribingSource::start_answering(&identifier(SOURCE), InTurn::new(late_acceptance(), ResponseTemplate::new(503))).await;
    let registration = source.stored_timing_out_after(FORWARDING_TIMEOUT);
    let scene = scene_keeping(vec![registration.clone()]).await;

    scene.place_at(&registration).await.expect("the placement is settled");
    let claimed = first_claimed(&scene);
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(placed_ids(&source).await, vec![claimed.clone(), claimed.clone()]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Claimed, "the claim taken over stays under a lease");
    pretty_assertions::assert_eq!(scene.router().registered(), vec![claimed.clone(), claimed]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), Vec::<Identifier>::new());
}

/// An expired subscription takes part in no distributed operation (clause
/// 5.8.1.4), so its abandoned claim is not placed again. Its source may hold the
/// copy, so it is asked to delete it.
#[tokio::test]
async fn an_abandoned_claim_of_an_expired_subscription_is_withdrawn() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_keeping(vec![source.stored()]).await;

    cut_off_placement(&scene, &source.stored()).await;
    let claimed = first_claimed(&scene);
    scene.store_local(&json!({"status": "expired"}));
    for _ in 0..2 {
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
    }

    pretty_assertions::assert_eq!(placed_ids(&source).await, Vec::<Identifier>::new());
    pretty_assertions::assert_eq!(source.deleted().await, vec![format!("/ngsi-ld/v1/subscriptions/{claimed}")]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Absent);
}

/// An auxiliary source never takes a copy (clause 5.8.1.4), so an abandoned
/// claim at a registration made auxiliary since is withdrawn from the source,
/// which may hold the copy, and released rather than left overdue.
#[tokio::test]
async fn an_abandoned_claim_at_a_registration_made_auxiliary_is_withdrawn() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_keeping(vec![source.stored()]).await;

    cut_off_placement(&scene, &source.stored()).await;
    let claimed = first_claimed(&scene);
    scene.registrations().replace(source.stored_as_auxiliary());
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(placed_ids(&source).await, Vec::<Identifier>::new());
    pretty_assertions::assert_eq!(source.deleted().await, vec![format!("/ngsi-ld/v1/subscriptions/{claimed}")]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Absent);
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![claimed]);
}

/// A registration that no longer advertises the creation of subscriptions
/// takes no copy (clause 5.8.1.4), so an abandoned claim at it is withdrawn
/// from the source, which may hold the copy, and released rather than left
/// overdue.
#[tokio::test]
async fn an_abandoned_claim_at_a_registration_that_stopped_taking_copies_is_withdrawn() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_keeping(vec![source.stored()]).await;

    cut_off_placement(&scene, &source.stored()).await;
    let claimed = first_claimed(&scene);
    scene.registrations().replace(source.stored_without_subscription_creation());
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(placed_ids(&source).await, Vec::<Identifier>::new());
    pretty_assertions::assert_eq!(source.deleted().await, vec![format!("/ngsi-ld/v1/subscriptions/{claimed}")]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Absent);
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![claimed]);
}

/// A send that never reaches the source (here a refused connection) learns
/// nothing of what an earlier one left there. The claim and the route stay under
/// a new lease, which a pass right after leaves alone, and the copy reaches the
/// source by the pass that finds it back.
#[tokio::test]
async fn a_copy_that_never_reached_its_source_stays_claimed_until_the_source_is_back() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_keeping(vec![source.stored_at_a_closed_port()]).await;

    scene.create().await;
    let claimed = first_claimed(&scene);
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Claimed);
    assert!(!scene.router().unregistered().contains(&claimed));

    scene.registrations().replace(source.stored());
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(placed_ids(&source).await, vec![claimed]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled);
}

/// A source loads the `@context` of a copy before it stores it, and a deletion
/// can overtake that. Its answer that it holds none counts once the request that
/// placed the copy can't arrive any more.
#[tokio::test]
async fn a_copy_withdrawn_while_it_may_be_on_its_way_is_deleted_until_it_can_no_longer_arrive() {
    let source = SubscribingSource::start_scripted(
        &identifier(SOURCE),
        ResponseTemplate::new(201),
        ResponseTemplate::new(204),
        ResponseTemplate::new(404),
    )
    .await;
    let scene = scene_keeping(vec![source.stored()]).await;
    cut_off_placement(&scene, &source.stored()).await;
    let claimed = first_claimed(&scene);

    scene.store_local(&json!({"localOnly": true}));
    scene.update().await;
    pretty_assertions::assert_eq!(source.deleted().await.len(), 1);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![claimed], "the copy may still arrive");

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.deleted().await.len(), 2);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The record can be gone, and its deletion over, before the request that placed
/// the copy ends without an answer. The source may hold it from then on, so it is
/// owed its deletion once more.
#[tokio::test]
async fn a_copy_whose_record_went_while_it_was_sent_is_owed_its_deletion() {
    let source = SubscribingSource::start_answering(&identifier(SOURCE), InTurn::new(late_acceptance(), already_exists())).await;
    let registration = source.stored_timing_out_after(FORWARDING_TIMEOUT);
    let scene = scene_keeping(vec![registration.clone()]).await;

    let (placed, ()) = join(scene.place_at(&registration), async {
        while scene.maps().claimed().is_empty() {
            yield_now().await;
        }
        scene.maps().forget(&identifier(SOURCE));
    })
    .await;

    placed.expect("the placement ends");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![first_claimed(&scene)]);
}

/// Credentials that ran out and a gateway without its source say nothing of the
/// copy, so a first one refused for either is sent again under its identifier.
#[tokio::test]
async fn a_first_copy_refused_for_a_reason_that_can_pass_is_sent_again() {
    for status in [401, 403, 404] {
        let source = SubscribingSource::start_answering(&identifier(SOURCE), InTurn::new(ResponseTemplate::new(status), ResponseTemplate::new(201))).await;
        let scene = scene_keeping(vec![source.stored()]).await;

        scene.place_at(&source.stored()).await.expect("the placement ends");
        let claimed = first_claimed(&scene);
        pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Claimed, "{status}");

        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
        pretty_assertions::assert_eq!(placed_ids(&source).await, vec![claimed.clone(), claimed], "{status}");
        pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled, "{status}");
        pretty_assertions::assert_eq!(source.deleted().await, Vec::<String>::new(), "{status}");
    }
}

/// A day of the same refusal is a verdict. The source may hold the copy from an
/// earlier send, so it is asked to delete it.
#[tokio::test]
async fn a_first_copy_refused_for_a_day_is_given_up() {
    let source = SubscribingSource::start_answering(&identifier(SOURCE), ResponseTemplate::new(403)).await;
    let scene = scene_keeping(vec![source.stored()]).await;
    scene.place_at(&source.stored()).await.expect("the placement ends");

    for (since, stands) in [
        (TimeDelta::hours(23), PlacementStanding::Claimed),
        (TimeDelta::hours(25), PlacementStanding::Absent),
    ] {
        scene.maps().refused_since(&identifier(SOURCE), Utc::now() - since);
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
        pretty_assertions::assert_eq!(placement(&scene), stands, "refused for {since}");
    }
    pretty_assertions::assert_eq!(source.deleted().await.len(), 1);
}

/// A notification under a copy shows that its source holds it, though the answer
/// to its placement never came. A refusal of the copy sent again would end it.
#[tokio::test]
async fn a_notification_settles_the_placement_of_the_copy_it_comes_under() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let mut scene = scene_keeping(vec![source.stored()]).await;
    cut_off_placement(&scene, &source.stored()).await;

    scene
        .post(&notification_under(&first_claimed(&scene)))
        .await
        .expect("the notification is handled");

    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled);
    assert!(scene.delivered().await.is_some(), "the notification is relayed");
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(placed_ids(&source).await, Vec::<Identifier>::new());
}

/// A step that waits for its source holds the copy for as long. The pass has
/// other copies to see to, so it leaves this one due.
#[tokio::test]
async fn a_pass_leaves_a_copy_a_step_holds_alone() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_keeping(vec![source.stored()]).await;
    cut_off_placement(&scene, &source.stored()).await;
    scene.maps().make_due();

    timeout(Duration::from_secs(20), scene.settle_overdue_beside_a_step_at(&identifier(SOURCE)))
        .await
        .expect("the pass doesn't wait for the step")
        .expect("the pass runs");
    pretty_assertions::assert_eq!(placed_ids(&source).await, Vec::<Identifier>::new());

    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(placed_ids(&source).await, vec![first_claimed(&scene)]);
}
