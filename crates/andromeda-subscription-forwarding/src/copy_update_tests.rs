//! What a copy is sent after its source did not take an update of the local
//! subscription (clauses 5.8.1.4 and 5.8.2.4), run against a service wired to
//! in-memory doubles. The source decides the filters its copy carries (clause
//! 5.8.6), so every copy ends up holding the filters the subscriber holds.

use crate::{
    reassembly_harness::{ReassemblyScene, SceneSpec, identifier, scripted_answers::InTurn, subscribing_source::SubscribingSource},
    redirect_ledger::RedirectTarget,
};
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, subscription::Subscription};
use andromeda_subscription::{deleted_members::DeletedMembers, forwarding_hook::ForwardedCopy};
use sonic_rs::{JsonValueTrait, Value, json};
use wiremock::ResponseTemplate;

/// The registration of the source holding the copy.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:updated";

/// The identifier of the copy the source took before the update.
const PLACED: &str = "urn:ngsi-ld:Subscription:placed-before-the-update";

/// The `q` the subscriber replaced the first one with, as the store holds it.
const REPLACED_Q: &str = r#""https://example.org/terms/speed">50"#;

/// The copy the source took before the update.
fn placed() -> ForwardedCopy {
    ForwardedCopy {
        registration: identifier(SOURCE),
        remote_subscription: identifier(PLACED),
    }
}

/// A scene whose local subscription, as `members` updated it, has the copy
/// [`PLACED`] at the source of `registration`.
async fn scene(registration: &ContextSourceRegistration, members: Value) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        subscription_members: members,
        registrations: vec![registration.clone()],
        copies: vec![placed()],
        ..SceneSpec::default()
    })
    .await
}

/// The members the update `fragment` takes from the copy of a subscription
/// that held the `q` [`REPLACED_Q`] before it.
fn taken_by(fragment: &Value) -> DeletedMembers {
    let existing: Subscription = sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:Subscription:local",
        "type": "Subscription",
        "entities": [{"type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}],
        "q": REPLACED_Q,
        "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify"}},
        "status": "active",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a stored subscription");
    DeletedMembers::of(&sonic_rs::from_value(fragment).expect("a readable fragment"), &existing)
}

/// The `q` members of the bodies in `sent`, `None` for one that names no `q`.
fn filters_of(sent: &[Value]) -> Vec<Option<&str>> {
    sent.iter().map(|body| body.get("q").and_then(|q| q.as_str())).collect()
}

/// The bodies of the updates the source received.
async fn update_bodies(source: &SubscribingSource) -> Vec<Value> {
    source.updated().await.into_iter().map(|(_, body)| body).collect()
}

/// A 400 refuses the update as sent, so no later one of it is taken, and the
/// copy is withdrawn and placed again with the filter the subscriber holds.
#[tokio::test]
async fn a_copy_whose_source_refuses_the_update_is_placed_again_with_the_new_filter() {
    let source = SubscribingSource::start_updating(&identifier(SOURCE), ResponseTemplate::new(400))
        .await
        .advertising_updates();
    let scene = scene(&source.stored(), json!({"q": REPLACED_Q})).await;

    scene.update_to_stored().await.expect("the update is followed");

    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
    pretty_assertions::assert_eq!(source.deleted().await, vec![format!("/ngsi-ld/v1/subscriptions/{PLACED}")]);
    pretty_assertions::assert_eq!(filters_of(&source.placed().await), vec![Some(REPLACED_Q)]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![identifier(PLACED)]);
}

/// Clause 5.8.1.4 updates a copy only where the registration indicates
/// support for the Update Subscription operation, so elsewhere the copy is
/// replaced by one with the filter the subscriber holds.
#[tokio::test]
async fn a_copy_at_a_registration_that_takes_no_update_is_replaced_by_an_update() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene(&source.stored(), json!({"q": REPLACED_Q})).await;

    scene.update_to_stored().await.expect("the update is followed");

    pretty_assertions::assert_eq!(source.updated().await, Vec::<(String, Value)>::new());
    pretty_assertions::assert_eq!(source.deleted().await.len(), 1);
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
        let scene = scene(&source.stored(), json!({})).await;

        scene
            .update_deleting(&taken_by(&json!({"q": "urn:ngsi-ld:null"})))
            .await
            .expect("the update is followed");
        let owed = RedirectTarget::Copy(placed());
        assert!(scene.maps().owes_later(&owed), "the update is owed with its retry ahead");

        if by_a_later_update {
            scene.update_to_stored().await.expect("the later update is followed");
        } else {
            scene.maps().end_redirect_retries();
            scene.redirect_overdue().await.expect("the pass runs");
        }

        pretty_assertions::assert_eq!(filters_of(&update_bodies(&source).await), vec![Some("urn:ngsi-ld:null"); 2]);
        assert!(!scene.maps().owes(&owed), "the copy the source took owes nothing");
        pretty_assertions::assert_eq!(source.placed().await, Vec::<Value>::new());
    }
}

/// V1.5.1 clause 5.5.8 deletes no member of a Subscription, so a 1.5 source
/// would go on deciding by the `q` the subscriber deleted. Its copy is placed
/// again without one, and any other deletion leaves the copy in place.
#[tokio::test]
async fn a_filter_deleted_at_a_source_that_reads_no_deletion_leaves_with_the_copy() {
    for (deleted, patches, placements) in [("q", 0, 1), ("expiresAt", 1, 0)] {
        let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
        let scene = scene(&source.stored_conforming_to("1.5"), json!({})).await;

        scene
            .update_deleting(&taken_by(&json!({deleted: "urn:ngsi-ld:null"})))
            .await
            .expect("the update is followed");

        pretty_assertions::assert_eq!(source.updated().await.len(), patches, "{deleted}");
        pretty_assertions::assert_eq!(filters_of(&source.placed().await), vec![None; placements], "{deleted}");
    }
}

/// Clause 5.8.1.4 removes the filters from the copy once entities may be
/// split, and the copy placed before still holds them.
#[tokio::test]
async fn an_update_that_splits_entities_takes_the_filters_from_the_copy() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene(&source.stored(), json!({"q": REPLACED_Q, "splitEntities": true})).await;

    scene
        .update_deleting(&taken_by(&json!({"splitEntities": true})))
        .await
        .expect("the update is followed");

    pretty_assertions::assert_eq!(filters_of(&update_bodies(&source).await), vec![Some("urn:ngsi-ld:null")]);
}
