//! What becomes of a withdrawn copy by the answer of its source (clause
//! 5.8.5.4), and when its registration goes, run against a service wired to
//! in-memory doubles.

use crate::reassembly_harness::{ReassemblyScene, SceneSpec, copy_subscription, identifier, scripted_answers::Switched, subscribing_source::SubscribingSource};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use enumset::EnumSet;
use sonic_rs::json;
use wiremock::ResponseTemplate;

/// The registration of the source holding the copy.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:withdrawn";

/// A scene whose copy at `source` is replaced by an update, since the source
/// advertises no update.
async fn scene(source: &SubscribingSource) -> ReassemblyScene {
    scene_holding(source, copy_subscription()).await
}

/// The scene of [`scene`], its copy carrying the identifier `copy` at `source`.
async fn scene_holding(source: &SubscribingSource, copy: Identifier) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        subscription_members: json!({}),
        registrations: vec![source.stored()],
        copies: vec![ForwardedCopy {
            registration: identifier(SOURCE),
            remote_subscription: copy,
        }],
        held_members: EnumSet::empty(),
        ..SceneSpec::default()
    })
    .await
}

/// A source answering a deletion as `deletion` says.
async fn source_deleting(deletion: Switched) -> SubscribingSource {
    SubscribingSource::start_scripted(&identifier(SOURCE), ResponseTemplate::new(201), ResponseTemplate::new(204), deletion).await
}

/// A 404 and a 410 say that the source holds no copy. Any other status leaves
/// it holding one: credentials that ran out can be renewed, a failure can pass,
/// and a source that takes no deletion at all is asked again once its
/// registration changes.
#[tokio::test]
async fn a_deletion_ends_only_once_the_source_holds_no_copy() {
    for (status, owed, due) in [
        (204, 0, None),
        (404, 0, None),
        (410, 0, None),
        (400, 1, Some(60)),
        (401, 1, Some(60)),
        (403, 1, Some(60)),
        (503, 1, Some(60)),
        (405, 1, None),
        (501, 1, None),
    ] {
        let source = source_deleting(Switched::to(ResponseTemplate::new(status))).await;
        let scene = scene(&source).await;

        scene.delete_with(async {}).await.expect("the deletion is followed");

        pretty_assertions::assert_eq!(source.deleted().await.len(), 1, "{status}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies().len(), owed, "{status}");
        pretty_assertions::assert_eq!(scene.maps().seconds_until_deletion(&copy_subscription()), due, "{status}");
    }
}

/// A source that takes no deletion though its registration advertises it keeps
/// every copy it is given, so a copy replaced there is the last one until the
/// registration changes. The deletion is then asked for again, and once it is
/// answered the source is given the copy it is owed.
#[tokio::test]
async fn a_source_that_refuses_every_deletion_is_given_no_further_copy_until_its_registration_changes() {
    let deletion = Switched::to(ResponseTemplate::new(405));
    let source = source_deleting(deletion.clone()).await;
    let scene = scene(&source).await;

    for _ in 0..3 {
        scene.update().await;
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
    }
    pretty_assertions::assert_eq!(source.placed().await.len(), 1);
    pretty_assertions::assert_eq!(source.deleted().await.len(), 1);
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![copy_subscription()]);

    deletion.switch(ResponseTemplate::new(204));
    scene.maps().owe_registration_update(&identifier(SOURCE));
    for _ in 0..2 {
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
    }
    pretty_assertions::assert_eq!(source.placed().await.len(), 2);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new());
}

/// A removed registration names the source for the last time, so its copies are
/// deleted there at once. One the source does not delete can be asked for no
/// more, and is forgotten with its route by the background pass, or at once when
/// the source assigned its identifier.
#[tokio::test]
async fn the_copies_of_a_removed_registration_lose_their_routes_whatever_the_source_answers() {
    let minted = identifier("urn:ngsi-ld:Subscription:forwarded-3b1f8d52-6c47-4e9a-a1d3-5f209b7ce648");
    for (copy, status, left) in [
        (minted.clone(), 204, 0),
        (minted.clone(), 404, 0),
        (minted.clone(), 503, 1),
        (minted, 405, 1),
        (copy_subscription(), 204, 0),
        (copy_subscription(), 503, 0),
    ] {
        let source = source_deleting(Switched::to(ResponseTemplate::new(status))).await;
        let scene = scene_holding(&source, copy.clone()).await;

        scene.remove_registration(&source.stored()).await.expect("the registration is removed");
        pretty_assertions::assert_eq!(source.deleted().await.len(), 1, "{copy} {status}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies().len(), left, "{copy} {status}");

        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
        pretty_assertions::assert_eq!(source.deleted().await.len(), 1, "{copy} {status}");
        pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new(), "{copy} {status}");
        pretty_assertions::assert_eq!(scene.router().unregistered(), vec![copy], "{status}");
    }
}

/// A registration past its `expiresAt` is read as gone (clause 5.9.2.4) before
/// the sweep has removed it. The sweep asks its source for the last time, for
/// what is owed then, so a deletion is forgotten only after it.
#[tokio::test]
async fn a_deletion_outlives_its_expired_registration_until_the_sweep() {
    let source = source_deleting(Switched::to(ResponseTemplate::new(503))).await;
    let scene = scene(&source).await;
    scene.delete_with(async {}).await.expect("the deletion is followed");
    scene.registrations().remove(&identifier(SOURCE));
    scene.maps().await_sweep_of(&identifier(SOURCE));

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![copy_subscription()]);
    pretty_assertions::assert_eq!(scene.maps().seconds_until_deletion(&copy_subscription()), Some(120), "it is put off once more");

    scene.maps().sweep();
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new());
    assert!(scene.router().unregistered().contains(&copy_subscription()));
}
