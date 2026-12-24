//! What a pass does for a registration no companion was compared with (clauses
//! 5.8.1.4 and 5.12), run against a service wired to in-memory doubles.

use crate::{
    reassembly_harness::{ReassemblyScene, SceneSpec, forwarding_maps::PlacementStanding, identifier, subscribing_source::SubscribingSource},
    redirect_ledger::RedirectTarget,
};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use chrono::{DateTime, TimeDelta, Utc};

/// The registration that was written.
const WRITTEN: &str = "urn:ngsi-ld:ContextSourceRegistration:written";

/// A registration written long before it.
const EARLIER: &str = "urn:ngsi-ld:ContextSourceRegistration:earlier";

/// When it was written.
fn at() -> DateTime<Utc> {
    "2026-12-24T03:00:00Z".parse().expect("an instant")
}

/// The registration of `source`, last modified at [`at`].
fn written(source: &SubscribingSource) -> ContextSourceRegistration {
    let mut registration = source.stored();
    registration.lifecycle.modified_at = at();
    registration
}

/// The broker is notified of a registration that starts to match as the receiver
/// of the companion. It can stop before that, and the copy is placed all the
/// same.
#[tokio::test]
async fn a_registration_whose_notification_was_lost_is_given_its_copy_by_a_pass() {
    let source = SubscribingSource::start(&identifier(WRITTEN)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![written(&source)],
        ..SceneSpec::default()
    })
    .await;
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.placed().await.len(), 0, "nothing asks for a comparison");

    scene.maps().note_registration(at());
    for _ in 0..2 {
        scene.settle_overdue().await.expect("the pass runs");
        pretty_assertions::assert_eq!(source.placed().await.len(), 1);
        pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(WRITTEN)), PlacementStanding::Settled);
        assert!(!scene.maps().is_to_be_compared(), "one walk is enough");
    }
}

/// The notification of a registration places its copy at once, so the walk gives
/// it a minute.
#[tokio::test]
async fn a_registration_just_written_is_left_to_its_notification() {
    let source = SubscribingSource::start(&identifier(WRITTEN)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![written(&source)],
        ..SceneSpec::default()
    })
    .await;

    scene.maps().note_registration(Utc::now());
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.placed().await.len(), 0);
    assert!(scene.maps().is_to_be_compared());
}

/// A walk compares what was written since the last one, so a tenant with many
/// registrations reads few of them.
#[tokio::test]
async fn a_walk_compares_no_registration_written_before_it_was_asked_for() {
    let source = SubscribingSource::start(&identifier(WRITTEN)).await;
    let earlier = SubscribingSource::start(&identifier(EARLIER)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![earlier.stored(), written(&source)],
        ..SceneSpec::default()
    })
    .await;

    scene.maps().note_registration(at());
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.placed().await.len(), 1);
    pretty_assertions::assert_eq!(earlier.placed().await.len(), 0);
}

/// A database of an earlier release does not say which sources a subscription came
/// through, so a source that has no copy may be one of them. A renewal of its
/// registration, as many sources make every few minutes, says nothing new about
/// that. An update of what decides on its copies asks for one.
#[tokio::test]
async fn a_renewal_brings_no_copy_to_a_source_the_subscription_may_have_come_from() {
    let source = SubscribingSource::start(&identifier(WRITTEN)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![written(&source)],
        ..SceneSpec::default()
    })
    .await;
    scene.maps().forget_origin(at() - TimeDelta::days(1));

    scene.maps().note_registration(at());
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.placed().await.len(), 0, "it was renewed since");

    scene.maps().reconsider(&identifier(WRITTEN));
    scene.maps().note_registration(at());
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.placed().await.len(), 1);
}

/// The registration a walk was asked for can be deleted before it begins. The walk
/// then ends with its first page and asks for no subscription.
#[tokio::test]
async fn a_walk_ends_at_once_where_no_registration_is_left_that_was_written_since() {
    let earlier = SubscribingSource::start(&identifier(EARLIER)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![earlier.stored()],
        ..SceneSpec::default()
    })
    .await;

    scene.maps().note_registration(at());
    scene.settle_overdue().await.expect("the pass runs");

    assert!(!scene.maps().is_to_be_compared());
    pretty_assertions::assert_eq!(scene.registrations().searches(), 0);
    pretty_assertions::assert_eq!(earlier.placed().await.len(), 0);
}

/// The walk goes on past a companion it can't compare, which is owed the
/// comparison with every registration instead.
#[tokio::test]
async fn a_companion_that_cannot_be_compared_is_compared_later() {
    let source = SubscribingSource::start(&identifier(WRITTEN)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![written(&source)],
        registration_failures: 1,
        ..SceneSpec::default()
    })
    .await;

    scene.maps().note_registration(at());
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.placed().await.len(), 0);
    assert!(!scene.maps().is_to_be_compared());
    assert!(scene.maps().owes(&RedirectTarget::Companion));

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.placed().await.len(), 1);
}
