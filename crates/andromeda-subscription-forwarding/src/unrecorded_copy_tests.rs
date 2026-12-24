//! What becomes of a copy its source stores once the registration it was sent by
//! names another source or is gone (clauses 5.8.1.4, 5.9.3 and 5.9.4), run against a
//! service wired to in-memory doubles.

use crate::reassembly_harness::{
    ReassemblyScene,
    SceneSpec,
    forwarding_maps::PlacementStanding,
    identifier,
    scripted_answers::{InTurn, Meanwhile},
    subscribing_source::SubscribingSource,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use futures::future::join;
use sonic_rs::JsonValueTrait;
use std::time::Duration;
use tokio::time::sleep;
use wiremock::{Respond, ResponseTemplate};

/// The registration that changes.
const CHANGED: &str = "urn:ngsi-ld:ContextSourceRegistration:changed";

/// A source of [`CHANGED`] answering a placed copy as `placement` says and the
/// deletions it is asked for by `deletions` in turn.
async fn source_of(placement: impl Respond + 'static, deletions: &[u16]) -> SubscribingSource {
    SubscribingSource::start_scripted(&identifier(CHANGED), placement, ResponseTemplate::new(204), InTurn::of_statuses(deletions)).await
}

/// The registration of `source`, whose timeout ends before the source answers a copy
/// it hangs on.
fn impatient(source: &SubscribingSource) -> ContextSourceRegistration {
    source.stored_timing_out_after(Duration::from_secs(1))
}

/// The answer to a copy its source hangs on.
fn too_late() -> ResponseTemplate {
    ResponseTemplate::new(201).set_delay(Duration::from_secs(5))
}

/// Have `scene` place a copy at `source`, which hangs on it.
async fn place(scene: &ReassemblyScene, source: &SubscribingSource) {
    Box::pin(scene.place_at(&impatient(source))).await.expect("the placement ends");
}

/// Wait until `source` was sent `copies` of the subscription.
async fn sent(source: &SubscribingSource, copies: usize) {
    while source.placed().await.len() < copies {
        sleep(Duration::from_millis(5)).await;
    }
}

/// The identifier of the copy `source` was sent last.
async fn last_sent(source: &SubscribingSource) -> Identifier {
    let placed = source.placed().await;
    placed.last().and_then(|copy| copy["id"].as_str()).map(identifier).expect("a copy was sent")
}

/// How often `source` was asked to delete `copy`.
async fn asked_about(source: &SubscribingSource, copy: &Identifier) -> usize {
    let deletion = format!("/ngsi-ld/v1/subscriptions/{copy}");
    source.deleted().await.into_iter().filter(|path| *path == deletion).count()
}

/// The source answers the four deletions asked for by the change that it holds none,
/// and stores the copy after it was given up on. The deletions that follow the send
/// find it.
#[tokio::test]
async fn a_copy_its_source_stores_after_the_move_is_deleted_there() {
    let before = source_of(too_late(), &[404, 404, 404, 404, 404, 204]).await;
    let after = source_of(ResponseTemplate::new(201), &[404]).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    let sending = place(&scene, &before);
    let moving = async {
        sent(&before, 1).await;
        scene.move_registration(&impatient(&before), after.stored()).await;
    };

    join(sending, moving).await;
    scene.steps_ended().await;

    let copy = last_sent(&before).await;
    pretty_assertions::assert_eq!(asked_about(&before, &copy).await, 6);
    pretty_assertions::assert_eq!(asked_about(&after, &copy).await, 1, "by the attempts of the move alone");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
    assert!(!scene.router().routes(&copy));
}

/// The removal asks the source once. No registration leads to it any more, and it
/// is asked again once the send has ended.
#[tokio::test]
async fn a_copy_its_source_stores_after_the_removal_is_deleted_there() {
    let source = source_of(too_late(), &[404, 404, 204]).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    let sending = place(&scene, &source);
    let removing = async {
        sent(&source, 1).await;
        scene.remove_registration(&impatient(&source)).await.expect("the registration is removed");
    };

    join(sending, removing).await;
    scene.steps_ended().await;

    let copy = last_sent(&source).await;
    pretty_assertions::assert_eq!(asked_about(&source, &copy).await, 3);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
    assert!(!scene.router().routes(&copy));
}

/// Nobody can ask the source later, so the copy goes the way of any other one left
/// once the attempts are spent: to the source the registration names now, or into
/// oblivion where it is gone.
#[tokio::test]
async fn a_copy_its_source_never_stores_is_given_up_after_the_attempts() {
    for (change, asked_by_the_change, asked_after) in [("move", 4, 3), ("removal", 1, 0)] {
        let before = source_of(too_late(), &[404]).await;
        let after = source_of(ResponseTemplate::new(201), &[404]).await;
        let scene = ReassemblyScene::start(SceneSpec::default()).await;
        let sending = place(&scene, &before);
        let changing = async {
            sent(&before, 1).await;
            if change == "move" {
                scene.move_registration(&impatient(&before), after.stored()).await;
            } else {
                scene.remove_registration(&impatient(&before)).await.expect("the registration is removed");
            }
        };

        join(sending, changing).await;
        scene.steps_ended().await;
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");

        let copy = last_sent(&before).await;
        pretty_assertions::assert_eq!(asked_about(&before, &copy).await, asked_by_the_change + 4, "{change}");
        pretty_assertions::assert_eq!(asked_about(&after, &copy).await, asked_after, "{change}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new(), "{change}");
    }
}

/// The lease of a copy sent again has run out, and both sources fail the deletions
/// the move asks for, so the deletion is owed as one that no request can overtake.
/// The send that ends after that still may, and the answer that the source holds
/// none ends nothing.
#[tokio::test]
async fn a_deletion_owed_since_the_lease_ran_out_is_asked_for_after_the_send() {
    let hanging = InTurn::new(ResponseTemplate::new(503), too_late());
    let before = source_of(hanging, &[503, 503, 503, 503, 404, 204]).await;
    let after = source_of(ResponseTemplate::new(201), &[503]).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    place(&scene, &before).await;
    scene.maps().make_due();
    let resending = async { scene.settle_overdue().await.expect("the pass runs") };
    let moving = async {
        sent(&before, 2).await;
        scene.move_registration(&impatient(&before), after.stored()).await;
    };

    join(resending, moving).await;
    scene.steps_ended().await;

    let copy = last_sent(&before).await;
    pretty_assertions::assert_eq!(asked_about(&before, &copy).await, 6);
    pretty_assertions::assert_eq!(asked_about(&after, &copy).await, 1);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The same where the subscription is deleted and the registration goes on leading
/// to the source: whoever asks it for the deletion later asks once more when it
/// answers that it holds none.
#[tokio::test]
async fn a_deletion_owed_while_a_copy_is_sent_again_outlasts_the_answer_that_there_is_none() {
    let hanging = InTurn::new(ResponseTemplate::new(503), too_late());
    let source = source_of(hanging, &[503, 404, 204]).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    place(&scene, &source).await;
    scene.maps().make_due();
    let resending = async { scene.settle_overdue().await.expect("the pass runs") };
    let deleting = async {
        sent(&source, 2).await;
        scene.delete_with(async {}).await.expect("the deletion is followed");
    };

    join(resending, deleting).await;
    scene.steps_ended().await;
    let copy = last_sent(&source).await;
    pretty_assertions::assert_eq!(asked_about(&source, &copy).await, 1);

    scene.maps().make_deletions_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(asked_about(&source, &copy).await, 2);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![copy.clone()]);

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(asked_about(&source, &copy).await, 3);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The source accepts the copy and fails the first deletion. The other source, which
/// knows nothing of the copy, is not asked in its place.
#[tokio::test]
async fn a_copy_accepted_after_the_change_is_asked_about_where_it_was_accepted() {
    let after = source_of(ResponseTemplate::new(201), &[404]).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    let accepting = Meanwhile {
        while_answering: scene.moving_to(after.stored()),
        answer: ResponseTemplate::new(201),
    };
    let before = source_of(accepting, &[503, 204]).await;

    scene.place_at(&before.stored()).await.expect("the placement ends");
    scene.steps_ended().await;

    let copy = last_sent(&before).await;
    pretty_assertions::assert_eq!(asked_about(&before, &copy).await, 2);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The registration still leads to the source, so whoever is owed a deletion there
/// can ask for it later.
#[tokio::test]
async fn a_copy_withdrawn_while_it_is_sent_stays_owed_where_the_registration_leads_to_its_source() {
    let source = source_of(too_late(), &[404, 204]).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    let sending = place(&scene, &source);
    let deleting = async {
        sent(&source, 1).await;
        scene.delete_with(async {}).await.expect("the deletion is followed");
    };

    join(sending, deleting).await;
    scene.steps_ended().await;

    let copy = last_sent(&source).await;
    pretty_assertions::assert_eq!(asked_about(&source, &copy).await, 1);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![copy.clone()]);
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(asked_about(&source, &copy).await, 2);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(CHANGED)), PlacementStanding::Absent);
}
