//! What becomes of a copy under an identifier its source assigned (clause 5.2.12)
//! once the registration names another source, which may hold a subscription of its
//! own under the same one, run against a service wired to in-memory doubles.

use crate::reassembly_harness::{
    ReassemblyScene,
    SceneSpec,
    forwarding_maps::PlacementStanding,
    identifier,
    scripted_answers::{InTurn, Meanwhile},
    subscribing_source::SubscribingSource,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use futures::future::join;
use sonic_rs::json;
use std::time::Duration;
use tokio::time::sleep;
use wiremock::ResponseTemplate;

/// The registration that moves.
const MOVED: &str = "urn:ngsi-ld:ContextSourceRegistration:moved";

/// The identifier each source assigns to the first subscription it is given.
const FIRST: &str = "urn:ngsi-ld:Subscription:1";

/// The path of the deletion of the subscription under [`FIRST`].
const DELETION: &str = "/ngsi-ld/v1/subscriptions/urn:ngsi-ld:Subscription:1";

/// The acceptance of a source that assigns [`FIRST`].
fn numbered() -> ResponseTemplate {
    ResponseTemplate::new(201).set_body_json(json!({"id": FIRST, "type": "Subscription"}))
}

/// A source that numbers its subscriptions and answers a deletion with `status`.
async fn numbering_source(status: u16) -> SubscribingSource {
    SubscribingSource::start_scripted(&identifier(MOVED), numbered(), ResponseTemplate::new(204), ResponseTemplate::new(status)).await
}

/// A scene whose subscription has a copy under [`FIRST`] at `source`.
async fn scene_with_a_copy_at(source: &SubscribingSource) -> ReassemblyScene {
    let scene = Box::pin(ReassemblyScene::start(SceneSpec::default())).await;
    Box::pin(scene.place_at(&source.stored())).await.expect("the placement ends");
    pretty_assertions::assert_eq!(scene.maps().recorded_at(&identifier(MOVED)), Some(identifier(FIRST)));
    scene
}

/// The other source assigns the same identifier to the copy it is given, which
/// stays in place with its route whatever the source before answers.
#[tokio::test]
async fn a_copy_left_is_asked_about_at_the_source_that_assigned_its_identifier_alone() {
    for (status, asked) in [(204, 1), (404, 1), (503, 4)] {
        let before = numbering_source(status).await;
        let after = numbering_source(204).await;
        let scene = scene_with_a_copy_at(&before).await;

        scene.move_registration(&before.stored(), after.stored()).await;
        scene.steps_ended().await;
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");

        pretty_assertions::assert_eq!(before.deleted().await, vec![DELETION; asked], "{status}");
        pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new(), "{status}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new(), "{status}");
        pretty_assertions::assert_eq!(scene.maps().recorded_at(&identifier(MOVED)), Some(identifier(FIRST)), "{status}");
        pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(MOVED)), PlacementStanding::Settled, "{status}");
        assert!(scene.router().routes(&identifier(FIRST)), "{status}");
    }
}

/// The other source assigns none, so nothing but the copy left had the route.
#[tokio::test]
async fn a_copy_left_under_an_assigned_identifier_loses_its_route() {
    let before = numbering_source(503).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = scene_with_a_copy_at(&before).await;

    scene.move_registration(&before.stored(), after.stored()).await;
    scene.steps_ended().await;

    assert!(!scene.router().routes(&identifier(FIRST)));
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
}

/// Nothing records the copy left, so whoever acts on the registration later knows
/// nothing of it.
#[tokio::test]
async fn nobody_asks_another_source_about_a_copy_left_under_an_assigned_identifier() {
    let before = numbering_source(503).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let third = SubscribingSource::start(&identifier(MOVED)).await;
    let mut scene = scene_with_a_copy_at(&before).await;
    scene.left_copy_waits().hold();
    scene.move_registration(&before.stored(), after.stored()).await;
    scene.left_copy_waits().reached().await;

    scene.move_registration(&after.stored(), third.stored()).await;
    scene.remove_registration(&third.stored()).await.expect("the registration is removed");
    scene.restart().await;
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    for source in [&after, &third] {
        let asked = source.deleted().await;
        pretty_assertions::assert_eq!(asked.len(), 1, "the copy placed there");
        assert!(!asked.contains(&DELETION.to_owned()));
    }
    pretty_assertions::assert_eq!(before.deleted().await, vec![DELETION]);
}

/// A deletion the source failed before the registration moved is owed there alone.
#[tokio::test]
async fn a_deletion_owed_from_before_stays_with_the_source_that_assigned_the_identifier() {
    let before = numbering_source(503).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = scene_with_a_copy_at(&before).await;
    scene.delete_with(async {}).await.expect("the deletion is followed");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(FIRST)]);
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(before.deleted().await.len(), 2, "asked again while its registration names it");

    scene.move_registration(&before.stored(), after.stored()).await;
    scene.steps_ended().await;

    pretty_assertions::assert_eq!(before.deleted().await.len(), 6);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// The source before accepts the copy after the registration came to name the
/// other. It is asked to delete it as often as for any copy left there, and what it
/// refuses is owed to nobody.
#[tokio::test]
async fn a_copy_accepted_after_the_move_is_not_owed_under_the_identifier_it_was_assigned() {
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    let accepting = Meanwhile {
        while_answering: scene.moving_to(after.stored()),
        answer: numbered(),
    };
    let before = SubscribingSource::start_scripted(&identifier(MOVED), accepting, ResponseTemplate::new(204), ResponseTemplate::new(503)).await;

    scene.place_at(&before.stored()).await.expect("the placement ends");
    scene.steps_ended().await;

    pretty_assertions::assert_eq!(before.deleted().await, vec![DELETION; 4]);
    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
    assert!(!scene.maps().withdrawn_copies().contains(&identifier(FIRST)));
    assert!(!scene.router().routes(&identifier(FIRST)));
}

/// The pass reads what is due before the registration it reads the source from,
/// which an update can have name another meanwhile.
#[tokio::test]
async fn a_deletion_read_before_the_move_is_not_asked_of_the_other_source() {
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![after.stored()],
        ..SceneSpec::default()
    })
    .await;

    scene
        .delete_read_earlier(&ForwardedCopy {
            registration: identifier(MOVED),
            remote_subscription: identifier(FIRST),
        })
        .await
        .expect("the deletion ends");

    pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new());
}

/// A registration created again under the identifier of a removed one can name
/// another source, whose copy the background pass would take for the one the removed
/// one left.
#[tokio::test]
async fn a_registration_created_again_elsewhere_is_not_asked_about_the_copy_the_removed_one_left() {
    for status in [204, 404, 405, 503] {
        let before = numbering_source(status).await;
        let after = numbering_source(204).await;
        let scene = scene_with_a_copy_at(&before).await;

        scene.remove_registration(&before.stored()).await.expect("the registration is removed");
        pretty_assertions::assert_eq!(before.deleted().await, vec![DELETION], "{status}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new(), "{status}");
        assert!(!scene.router().routes(&identifier(FIRST)), "{status}");

        Box::pin(scene.place_at(&after.stored())).await.expect("the placement ends");
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
        pretty_assertions::assert_eq!(after.deleted().await, Vec::<String>::new(), "{status}");
        pretty_assertions::assert_eq!(scene.maps().recorded_at(&identifier(MOVED)), Some(identifier(FIRST)), "{status}");
        assert!(scene.router().routes(&identifier(FIRST)), "{status}");
    }
}

/// The source before is asked for a copy withdrawn earlier when the registration
/// comes to name one that assigns the same identifier to the copy it is given. The
/// route is that copy's by the time the answer comes.
#[tokio::test]
async fn a_deletion_answered_after_the_move_leaves_the_live_copy_its_route() {
    for status in [204, 404, 405] {
        let placements = InTurn::new(numbered(), ResponseTemplate::new(201));
        let deletions = InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(status).set_delay(Duration::from_secs(1)));
        let before = SubscribingSource::start_scripted(&identifier(MOVED), placements, ResponseTemplate::new(204), deletions).await;
        let after = numbering_source(204).await;
        let scene = scene_with_a_copy_at(&before).await;
        scene.update().await;
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(FIRST)], "{status}");
        scene.maps().make_due();

        let pass = async { scene.settle_overdue().await.expect("the pass runs") };
        let moving = async {
            while before.deleted().await.len() < 2 {
                sleep(Duration::from_millis(5)).await;
            }
            scene.move_registration(&before.stored(), after.stored()).await;
        };
        join(pass, moving).await;
        scene.steps_ended().await;

        pretty_assertions::assert_eq!(scene.maps().recorded_at(&identifier(MOVED)), Some(identifier(FIRST)), "{status}");
        assert!(scene.router().routes(&identifier(FIRST)), "{status}");
        assert!(!after.deleted().await.contains(&DELETION.to_owned()), "{status}");
    }
}

/// The transaction of the update ends the record of the copy left, so another
/// source can assign its identifier before the step of the update runs.
#[tokio::test]
async fn a_copy_recorded_under_the_identifier_of_the_one_left_keeps_its_route() {
    let before = numbering_source(204).await;
    let after = SubscribingSource::start(&identifier(MOVED)).await;
    let other = numbering_source(204).await;
    let elsewhere = identifier("urn:ngsi-ld:ContextSourceRegistration:other");
    let scene = scene_with_a_copy_at(&before).await;

    let placing = async { Box::pin(scene.place_at(&other.stored_under(&elsewhere))).await.expect("the placement ends") };
    scene.move_registration_with(&before.stored(), after.stored(), placing).await;
    scene.steps_ended().await;

    pretty_assertions::assert_eq!(scene.maps().recorded_at(&elsewhere), Some(identifier(FIRST)));
    assert!(scene.router().routes(&identifier(FIRST)));
    pretty_assertions::assert_eq!(before.deleted().await, vec![DELETION]);
}

/// The registration is removed while its source is sent the copy, which it accepts
/// afterwards. One created again under the same identifier may name another source.
#[tokio::test]
async fn a_copy_accepted_after_the_removal_is_not_owed_under_the_identifier_it_was_assigned() {
    let scene = ReassemblyScene::start(SceneSpec::default()).await;
    let accepting = Meanwhile {
        while_answering: scene.removing(&identifier(MOVED)),
        answer: numbered(),
    };
    let before = SubscribingSource::start_scripted(&identifier(MOVED), accepting, ResponseTemplate::new(204), ResponseTemplate::new(503)).await;

    scene.place_at(&before.stored()).await.expect("the placement ends");
    scene.steps_ended().await;

    pretty_assertions::assert_eq!(before.deleted().await, vec![DELETION; 4]);
    assert!(!scene.maps().withdrawn_copies().contains(&identifier(FIRST)));
}
