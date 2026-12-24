//! What becomes of the copies at a context source its registration stops naming
//! (clauses 5.8.1.4 and 5.9.3), run against a service wired to in-memory doubles.

use crate::reassembly_harness::{
    ReassemblyScene,
    SceneSpec,
    forwarding_maps::PlacementStanding,
    identifier,
    scripted_answers::InTurn,
    subscribing_source::SubscribingSource,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use sonic_rs::JsonValueTrait;
use std::time::Duration;
use tokio::time::{sleep, timeout};
use wiremock::ResponseTemplate;

/// The registration that moves.
const MOVED: &str = "urn:ngsi-ld:ContextSourceRegistration:moved";

/// The copy at the source it names first.
const PLACED: &str = "urn:ngsi-ld:Subscription:placed";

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

    pretty_assertions::assert_eq!(before.deleted().await, vec![format!("/ngsi-ld/v1/subscriptions/{PLACED}")]);
    pretty_assertions::assert_eq!(before.updated().await.len() + after.updated().await.len(), 0);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
    let placed = after.placed().await;
    pretty_assertions::assert_eq!(placed.len(), 1);
    pretty_assertions::assert_ne!(placed[0]["id"].as_str(), Some(PLACED));
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(MOVED)), PlacementStanding::Settled);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The source left may be the reason the registration names another, so nothing
/// waits for it.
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
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new(), "it never held the copy left behind");
}

/// One lost connection or one 503 says nothing of the source, and nobody can ask
/// it once its address is forgotten. So it is asked again, and the other source is
/// asked nothing meanwhile.
#[tokio::test]
async fn a_source_left_that_fails_one_deletion_is_asked_again() {
    let failing_once = InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(204));
    let before = SubscribingSource::start_scripted(&identifier(MOVED), ResponseTemplate::new(201), ResponseTemplate::new(204), failing_once).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = scene_with_a_copy_at(before.stored()).await;

    scene.move_registration(&before.stored(), after.stored()).await;
    settled_withdrawals(&scene).await;

    pretty_assertions::assert_eq!(before.deleted().await.len(), 2);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
}

/// A source that never answers is given up after the attempts there are, and its
/// copy is forgotten.
#[tokio::test]
async fn a_source_left_that_deletes_nothing_is_given_up() {
    let before = SubscribingSource::start_scripted(
        &identifier(MOVED),
        ResponseTemplate::new(201),
        ResponseTemplate::new(204),
        ResponseTemplate::new(503),
    )
    .await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = scene_with_a_copy_at(before.stored()).await;

    scene.move_registration(&before.stored(), after.stored()).await;
    settled_withdrawals(&scene).await;

    pretty_assertions::assert_eq!(before.deleted().await.len(), 4);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
    assert!(scene.router().unregistered().contains(&identifier(PLACED)));
}
