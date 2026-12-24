//! What becomes of the copies at a context source its registration stops naming
//! (clauses 5.8.1.4 and 5.9.3), run against a service wired to in-memory doubles.

use crate::reassembly_harness::{
    ReassemblyScene,
    SceneSpec,
    forwarding_maps::PlacementStanding,
    identifier,
    scripted_answers::{HoldingAllBut, InTurn, Switched},
    subscribing_source::SubscribingSource,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use futures::future::join;
use sonic_rs::JsonValueTrait;
use std::time::Duration;
use tokio::time::{sleep, timeout};
use wiremock::{Respond, ResponseTemplate};

/// The registration that moves.
const MOVED: &str = "urn:ngsi-ld:ContextSourceRegistration:moved";

/// The copy at the source it names first, under an identifier this broker minted.
const PLACED: &str = "urn:ngsi-ld:Subscription:forwarded-3b1f8d52-6c47-4e9a-a1d3-5f209b7ce648";

/// A scene whose subscription has the copy [`PLACED`] at the source of
/// `registration`.
async fn scene_with_a_copy_at(registration: ContextSourceRegistration) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        registrations: vec![registration],
        copies: vec![ForwardedCopy {
            registration: identifier(MOVED),
            remote_subscription: identifier(PLACED),
        }],
        ..SceneSpec::default()
    })
    .await
}

/// A source of [`MOVED`] answering a deletion as `deletion` says.
async fn source_deleting(deletion: impl Respond + 'static) -> SubscribingSource {
    SubscribingSource::start_scripted(&identifier(MOVED), ResponseTemplate::new(201), ResponseTemplate::new(204), deletion).await
}

/// The path of the deletion of `copy`.
fn deletion_of(copy: &str) -> String {
    format!("/ngsi-ld/v1/subscriptions/{copy}")
}

/// How often `source` was asked to delete [`PLACED`].
async fn asked_about_the_first_copy(source: &SubscribingSource) -> usize {
    source.deleted().await.into_iter().filter(|path| *path == deletion_of(PLACED)).count()
}

/// Wait until no copy is owed its deletion, which the attempts after the first
/// see to on a step of their own.
async fn settled_withdrawals(scene: &ReassemblyScene) {
    timeout(Duration::from_secs(30), async {
        while !scene.maps().withdrawn_copies().is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("every copy left is deleted or forgotten");
}

/// The source left is asked for the copy it holds, and the other one is placed a
/// copy it never heard of before and asked nothing about the first.
#[tokio::test]
async fn a_registration_that_names_another_source_takes_its_copies_from_the_one_before() {
    let before = SubscribingSource::start(&identifier(MOVED)).await.advertising_updates();
    let after = SubscribingSource::start(&identifier(MOVED)).await.advertising_updates();
    let scene = scene_with_a_copy_at(before.stored()).await;

    scene.move_registration(&before.stored(), after.stored()).await;

    pretty_assertions::assert_eq!(before.deleted().await, vec![deletion_of(PLACED)]);
    pretty_assertions::assert_eq!(before.updated().await.len() + after.updated().await.len(), 0);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
    let placed = after.placed().await;
    pretty_assertions::assert_eq!(placed.len(), 1);
    pretty_assertions::assert_ne!(placed[0]["id"].as_str(), Some(PLACED));
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(MOVED)), PlacementStanding::Settled);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The source left may be the reason the registration names another, so nothing
/// waits for it, and nobody can say whether the other one is the same broker
/// before it is asked.
#[tokio::test]
async fn a_source_left_that_is_not_reached_keeps_no_copy_from_the_other() {
    let before = SubscribingSource::start(&identifier(MOVED)).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = scene_with_a_copy_at(before.stored_at_a_closed_port()).await;

    scene.move_registration(&before.stored_at_a_closed_port(), after.stored()).await;

    pretty_assertions::assert_eq!(after.placed().await.len(), 1);
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(MOVED)), PlacementStanding::Settled);
    settled_withdrawals(&scene).await;
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(after.deleted().await, vec![deletion_of(PLACED)]);
}

/// One lost connection or one 503 says nothing of the source, and nobody can ask
/// it once its attempts are spent. So it is asked again, and the other source is
/// asked nothing meanwhile.
#[tokio::test]
async fn a_source_left_that_fails_one_deletion_is_asked_again() {
    let failing_once = InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(204));
    let before = source_deleting(failing_once).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = scene_with_a_copy_at(before.stored()).await;

    scene.move_registration(&before.stored(), after.stored()).await;
    settled_withdrawals(&scene).await;

    pretty_assertions::assert_eq!(before.deleted().await.len(), 2);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
}

/// Another address is often another name of the same broker, which then says 204,
/// and a broker that never held the copy says 404. Either ends the deletion.
#[tokio::test]
async fn a_source_left_that_deletes_nothing_hands_its_copy_to_the_one_named_now() {
    for status in [204, 404, 410] {
        let before = source_deleting(ResponseTemplate::new(503)).await;
        let after = source_deleting(ResponseTemplate::new(status)).await;
        let scene = scene_with_a_copy_at(before.stored()).await;

        scene.move_registration(&before.stored(), after.stored()).await;
        scene.steps_ended().await;

        pretty_assertions::assert_eq!(before.deleted().await, vec![deletion_of(PLACED); 4], "{status}");
        pretty_assertions::assert_eq!(after.deleted().await, vec![deletion_of(PLACED)], "{status}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new(), "{status}");
        assert!(scene.router().unregistered().contains(&identifier(PLACED)), "{status}");
    }
}

/// A proxy that has no route any more answers as a source that holds no copy. The
/// waits between the attempts are held, so a copy that waited for one would stay
/// owed.
#[tokio::test]
async fn a_source_left_that_holds_no_copy_hands_it_on_at_once() {
    for status in [404, 410] {
        let before = source_deleting(ResponseTemplate::new(status)).await;
        let after = SubscribingSource::start(&identifier(MOVED)).await;
        let scene = scene_with_a_copy_at(before.stored()).await;
        scene.left_copy_waits().hold();

        scene.move_registration(&before.stored(), after.stored()).await;
        scene.steps_ended().await;

        pretty_assertions::assert_eq!(before.deleted().await.len(), 1, "{status}");
        pretty_assertions::assert_eq!(after.deleted().await, vec![deletion_of(PLACED)], "{status}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new(), "{status}");
    }
}

/// The request that places a copy can reach its source after the deletion does,
/// and only the source it was sent to can come to hold it.
#[tokio::test]
async fn a_source_left_that_a_copy_may_still_reach_is_asked_again() {
    let missing_once = InTurn::new(ResponseTemplate::new(404), ResponseTemplate::new(204));
    let before = SubscribingSource::start_scripted(&identifier(MOVED), ResponseTemplate::new(503), ResponseTemplate::new(204), missing_once).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    scene.place_at(&before.stored()).await.expect("the placement ends");

    scene.move_registration(&before.stored(), after.stored()).await;
    scene.steps_ended().await;

    pretty_assertions::assert_eq!(before.deleted().await.len(), 2);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

#[tokio::test]
async fn a_copy_neither_source_deletes_stays_owed_at_the_one_named_now() {
    let before = source_deleting(ResponseTemplate::new(503)).await;
    let deletion = Switched::to(ResponseTemplate::new(503));
    let after = source_deleting(deletion.clone()).await;
    let scene = scene_with_a_copy_at(before.stored()).await;

    scene.move_registration(&before.stored(), after.stored()).await;
    scene.steps_ended().await;
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(PLACED)]);
    pretty_assertions::assert_eq!(scene.maps().seconds_until_deletion(&identifier(PLACED)), Some(60));

    deletion.switch(ResponseTemplate::new(204));
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(before.deleted().await.len(), 4);
    pretty_assertions::assert_eq!(after.deleted().await, vec![deletion_of(PLACED); 2]);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The address of the source before is not kept, so nobody can ask it after a
/// restart, and the other source is all that is left to ask.
#[tokio::test]
async fn a_copy_left_when_the_process_stops_is_deleted_at_the_source_named_now() {
    let before = source_deleting(ResponseTemplate::new(503)).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let mut scene = scene_with_a_copy_at(before.stored()).await;
    scene.left_copy_waits().hold();
    scene.move_registration(&before.stored(), after.stored()).await;
    scene.left_copy_waits().reached().await;

    scene.restart().await;
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(PLACED)]);
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(before.deleted().await.len(), 1);
    pretty_assertions::assert_eq!(after.deleted().await, vec![deletion_of(PLACED)]);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The attempts at a source whose registration lets it take minutes to answer
/// outlast the instant the deletion falls due. The answer that the other source
/// holds no copy would end the deletion while the one before may still come back.
#[tokio::test]
async fn the_source_named_now_is_not_asked_while_the_one_before_is() {
    let failing_once = InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(204));
    let before = source_deleting(failing_once).await;
    let after = source_deleting(ResponseTemplate::new(404)).await;
    let scene = scene_with_a_copy_at(before.stored()).await;
    scene.left_copy_waits().hold();
    scene.move_registration(&before.stored(), after.stored()).await;
    scene.left_copy_waits().reached().await;

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(PLACED)]);

    scene.left_copy_waits().release();
    scene.steps_ended().await;
    pretty_assertions::assert_eq!(before.deleted().await.len(), 2);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// A source that fails a deletion is given no copy in place of another. The one
/// the registration names now has failed none while only the one before was asked.
#[tokio::test]
async fn a_copy_is_replaced_at_the_source_named_now_while_the_one_before_is_asked() {
    let before = source_deleting(ResponseTemplate::new(503)).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = scene_with_a_copy_at(before.stored()).await;
    scene.left_copy_waits().hold();
    scene.move_registration(&before.stored(), after.stored()).await;
    scene.left_copy_waits().reached().await;
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    scene.update().await;

    pretty_assertions::assert_eq!(after.deleted().await.len(), 1, "only the copy replaced there");
    pretty_assertions::assert_eq!(after.placed().await.len(), 2);
}

/// The next attempt at a placement is put off up to an hour with no request under
/// way. The copy so claimed is waited for no longer than a request can take, and a
/// source that was only waited for is given a copy in place of another.
#[tokio::test]
async fn a_wrong_address_that_is_corrected_withholds_nothing_at_the_right_one() {
    let wrong = SubscribingSource::start_scripted(
        &identifier(MOVED),
        ResponseTemplate::new(404),
        ResponseTemplate::new(204),
        ResponseTemplate::new(404),
    )
    .await;
    let right = source_deleting(ResponseTemplate::new(404)).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    scene.place_at(&wrong.stored()).await.expect("the placement ends");
    for _ in 0..5 {
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
    }
    let claimed = scene.maps().recorded_at(&identifier(MOVED)).expect("the copy is recorded");

    scene.move_registration(&wrong.stored(), right.stored()).await;
    scene.steps_ended().await;

    let waits = scene.maps().seconds_until_deletion(&claimed).expect("the copy may still arrive");
    assert!(waits <= 60, "{waits}");
    scene.update().await;
    pretty_assertions::assert_eq!(right.placed().await.len(), 2);
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The registration as it stands says whether its source is asked for a deletion,
/// and the one before is asked for none it does not offer.
#[tokio::test]
async fn a_copy_left_by_a_registration_that_offers_no_deletion_is_asked_of_one_that_does() {
    for (offered, asked) in [("deleteSubscription", 1), ("retrieveEntity", 0)] {
        let before = SubscribingSource::start(&identifier(MOVED)).await;
        let after = SubscribingSource::start(&identifier(MOVED)).await;
        let retrieving = before.stored_offering(&["retrieveOps"]);
        let scene = scene_with_a_copy_at(retrieving.clone()).await;

        scene
            .move_registration(&retrieving, after.stored_offering(&["createSubscription", offered]))
            .await;
        scene.steps_ended().await;

        pretty_assertions::assert_eq!(after.placed().await.len(), 1, "{offered}");
        pretty_assertions::assert_eq!(before.deleted().await, Vec::<String>::new(), "{offered}");
        pretty_assertions::assert_eq!(after.deleted().await, vec![deletion_of(PLACED); asked], "{offered}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new(), "{offered}");
    }
}

/// Nobody can ask the source before once its attempts are given up, so a store
/// that can't be read for a moment ends none of them.
#[tokio::test]
async fn the_attempts_at_a_source_left_go_on_while_the_ledger_can_not_be_read() {
    let before = source_deleting(ResponseTemplate::new(503)).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = scene_with_a_copy_at(before.stored()).await;
    scene.maps().refuse_owed_reads();

    scene.move_registration(&before.stored(), after.stored()).await;
    scene.steps_ended().await;

    pretty_assertions::assert_eq!(before.deleted().await.len(), 4);
    pretty_assertions::assert_eq!(after.deleted().await, vec![deletion_of(PLACED)]);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The broker behind the first address answers under the second one or under the
/// third. The second, asked while the run at the first goes on, may not end the
/// deletion by a 404, and once it is confirmed nobody is asked again.
#[tokio::test]
async fn a_copy_left_twice_is_deleted_wherever_its_broker_is_reached() {
    for (held_by_the_second, asked_first, asked_third) in [(true, 1, 0), (false, 4, 1)] {
        let first = source_deleting(ResponseTemplate::new(503)).await;
        let second = if held_by_the_second {
            SubscribingSource::start(&identifier(MOVED)).await
        } else {
            source_deleting(HoldingAllBut { missing: PLACED }).await
        };
        let third = SubscribingSource::start(&identifier(MOVED)).await;
        let scene = scene_with_a_copy_at(first.stored()).await;
        scene.left_copy_waits().hold();
        scene.move_registration(&first.stored(), second.stored()).await;
        scene.left_copy_waits().reached().await;

        scene.move_registration(&second.stored(), third.stored()).await;
        pretty_assertions::assert_eq!(asked_about_the_first_copy(&second).await, 1);
        scene.left_copy_waits().release();
        scene.steps_ended().await;

        pretty_assertions::assert_eq!(asked_about_the_first_copy(&first).await, asked_first);
        pretty_assertions::assert_eq!(second.deleted().await.len(), 2);
        pretty_assertions::assert_eq!(third.deleted().await, vec![deletion_of(PLACED); asked_third]);
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
    }
}

/// Each run asks another source, so the third is asked once, by the run that ends
/// last.
#[tokio::test]
async fn a_copy_two_runs_ask_about_is_handed_on_by_the_last_of_them() {
    let first = source_deleting(ResponseTemplate::new(503)).await;
    let second = source_deleting(ResponseTemplate::new(503)).await;
    let third = source_deleting(ResponseTemplate::new(404)).await;
    let scene = scene_with_a_copy_at(first.stored()).await;
    scene.left_copy_waits().hold();
    scene.move_registration(&first.stored(), second.stored()).await;
    scene.left_copy_waits().reached().await;
    scene.move_registration(&second.stored(), third.stored()).await;
    scene.left_copy_waits().reached().await;

    scene.left_copy_waits().release();
    scene.steps_ended().await;

    pretty_assertions::assert_eq!(asked_about_the_first_copy(&first).await, 4);
    pretty_assertions::assert_eq!(asked_about_the_first_copy(&second).await, 4);
    pretty_assertions::assert_eq!(asked_about_the_first_copy(&third).await, 1);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// A registration that offers no deletion is asked for none, and says nothing of
/// the copy another source is still asked about.
#[tokio::test]
async fn a_copy_left_twice_outlasts_a_registration_that_offers_no_deletion() {
    let failing_once = InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(204));
    let first = source_deleting(failing_once).await;
    let second = SubscribingSource::start(&identifier(MOVED)).await;
    let third = SubscribingSource::start(&identifier(MOVED)).await;
    let retrieving = second.stored_offering(&["retrieveOps"]);
    let scene = scene_with_a_copy_at(first.stored()).await;
    scene.left_copy_waits().hold();
    scene.move_registration(&first.stored(), retrieving.clone()).await;
    scene.left_copy_waits().reached().await;

    scene.move_registration(&retrieving, third.stored()).await;
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(PLACED)]);
    scene.left_copy_waits().release();
    scene.steps_ended().await;

    pretty_assertions::assert_eq!(first.deleted().await.len(), 2);
    pretty_assertions::assert_eq!(second.deleted().await.len() + third.deleted().await.len(), 0);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// A removed registration names its source for the last time, which is asked at
/// once. The attempts at the source before go on, and once they are spent no source
/// is left to ask and the copy is forgotten.
#[tokio::test]
async fn the_attempts_at_a_source_left_outlast_the_registration() {
    for (second_answer, asked_before) in [(204, 2), (503, 4)] {
        let failing_first = InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(second_answer));
        let before = source_deleting(failing_first).await;
        let after = source_deleting(ResponseTemplate::new(404)).await;
        let scene = scene_with_a_copy_at(before.stored()).await;
        scene.left_copy_waits().hold();
        scene.move_registration(&before.stored(), after.stored()).await;
        scene.left_copy_waits().reached().await;

        scene.remove_registration(&after.stored()).await.expect("the registration is removed");
        pretty_assertions::assert_eq!(asked_about_the_first_copy(&after).await, 1);
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(PLACED)]);
        scene.left_copy_waits().release();
        scene.steps_ended().await;

        pretty_assertions::assert_eq!(before.deleted().await.len(), asked_before, "{second_answer}");
        pretty_assertions::assert_eq!(asked_about_the_first_copy(&after).await, 1, "{second_answer}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new(), "{second_answer}");
        assert!(scene.router().unregistered().contains(&identifier(PLACED)), "{second_answer}");
    }
}

/// The source before hangs on a copy it is sent again while the registration comes to
/// name another. It answers the deletion that it holds none and may store the copy
/// afterwards, so the deletion is owed once more, whatever is claimed for the other
/// source. That one was not attempted yet, so nothing puts it off.
#[tokio::test]
async fn a_copy_a_hanging_source_may_still_store_is_owed_its_deletion_beside_the_claim_of_the_move() {
    let hanging = InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(201).set_delay(Duration::from_secs(5)));
    let before = SubscribingSource::start_scripted(&identifier(MOVED), hanging, ResponseTemplate::new(204), ResponseTemplate::new(404)).await;
    let after = source_deleting(ResponseTemplate::new(404)).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    let slow = before.stored_timing_out_after(Duration::from_secs(1));
    scene.place_at(&slow).await.expect("the placement ends");
    let sent = scene.maps().recorded_at(&identifier(MOVED)).expect("the copy is recorded");
    scene.maps().make_due();

    let pass = async { scene.settle_overdue().await.expect("the pass runs") };
    let moving = async {
        while before.placed().await.len() < 2 {
            sleep(Duration::from_millis(5)).await;
        }
        scene.move_registration(&slow, after.stored()).await;
    };
    join(pass, moving).await;
    scene.steps_ended().await;
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![sent]);

    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(after.placed().await.len(), 1);
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(MOVED)), PlacementStanding::Settled);
}
