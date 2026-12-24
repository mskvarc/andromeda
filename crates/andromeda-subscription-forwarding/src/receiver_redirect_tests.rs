//! What the distributed subscription side sends the companion and the copies
//! placed before the receiver (clause 5.8.1.4, the copy's notification endpoint
//! "set to that of the local Broker") or the deployment's default of
//! `splitEntities` changed, run against a service wired to in-memory doubles.

use crate::{
    copy_members::CopyMember,
    reassembly_harness::{
        ReassemblyScene,
        SceneSpec,
        companion_subscription,
        forwarding_maps::PlacementStanding,
        identifier,
        scripted_answers::{InTurn, already_exists, late_acceptance},
        subscribing_source::SubscribingSource,
    },
    redirect_ledger::RedirectTarget,
    reduced_copy::FilterCarriage,
};
use andromeda_configuration::schema::federation::query::SplitEntitiesDefault;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use enumset::EnumSet;
use sonic_rs::{JsonValueTrait, Value, json};
use std::time::Duration;
use wiremock::ResponseTemplate;

/// The registration of the source holding the copy.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:redirected";

/// The identifier of the copy the source took before the receiver changed.
const PLACED: &str = "urn:ngsi-ld:Subscription:placed-before-the-change";

/// The receiver below the origin the harness advertises.
const CURRENT_RECEIVER: &str = "http://broker.example:1056/ngsi-ld/andromeda/v1/notifications";

/// The forwarding timeout of a registration whose source answers late.
const FORWARDING_TIMEOUT: Duration = Duration::from_millis(200);

/// The copy the source took before the receiver changed.
fn placed() -> ForwardedCopy {
    ForwardedCopy {
        registration: identifier(SOURCE),
        remote_subscription: identifier(PLACED),
    }
}

/// The ledger's name for the copy the source took before the receiver changed.
fn placed_copy() -> RedirectTarget {
    RedirectTarget::CopyAt(identifier(SOURCE))
}

/// A scene whose store holds `registration`, whose source holds the copy
/// [`PLACED`], and whose local subscription takes `members` over the defaults.
async fn scene_holding_the_copy(registration: &ContextSourceRegistration, members: Value) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        subscription_members: members,
        registrations: vec![registration.clone()],
        copies: vec![placed()],
        ..SceneSpec::default()
    })
    .await
}

/// The path the source answers the copy `id` under.
fn copy_path(id: &str) -> String {
    format!("/ngsi-ld/v1/subscriptions/{id}")
}

/// The notification endpoint URI a subscription body names.
fn endpoint_of(body: &Value) -> &Value {
    &body["notification"]["endpoint"]["uri"]
}

#[tokio::test]
async fn a_copy_placed_before_the_receiver_changed_is_updated_at_its_source_to_the_current_receiver() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene_holding_the_copy(&source.stored(), json!({})).await;

    scene.adopt_terms_in_force().await.expect("the receiver is adopted");
    assert!(scene.maps().owes(&placed_copy()), "a copy placed before the change owes the current receiver");
    scene.settle_overdue().await.expect("the pass runs");

    let updated = source.updated().await;
    pretty_assertions::assert_eq!(updated.len(), 1);
    pretty_assertions::assert_eq!(updated[0].0, copy_path(PLACED));
    pretty_assertions::assert_eq!(endpoint_of(&updated[0].1), &json!(CURRENT_RECEIVER));
    assert!(!scene.maps().owes(&placed_copy()), "the copy the source took owes nothing");
    pretty_assertions::assert_eq!(source.placed().await, Vec::<Value>::new());
}

#[tokio::test]
async fn a_copy_that_names_the_current_receiver_is_not_sent_again() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene_holding_the_copy(&source.stored(), json!({})).await;

    scene.adopt_terms_in_force().await.expect("the receiver is adopted");
    scene.settle_overdue().await.expect("the pass runs");
    scene.adopt_terms_in_force().await.expect("the receiver is adopted again");
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
    assert!(!scene.maps().owes(&placed_copy()));
}

#[tokio::test]
async fn a_companion_placed_before_the_receiver_changed_is_updated_to_notify_the_current_receiver() {
    let scene = ReassemblyScene::start(SceneSpec::default()).await;

    scene.adopt_terms_in_force().await.expect("the receiver is adopted");
    assert!(scene.maps().owes(&RedirectTarget::Companion));
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(scene.endpoints_written(&companion_subscription()), vec![CURRENT_RECEIVER.to_owned()]);
    assert!(!scene.maps().owes(&RedirectTarget::Companion));
}

/// A 503 (RFC 9110 section 15.6.4) depends on the moment the update came, so
/// the copy stays owed, is left alone by a pass before its retry falls due,
/// and is updated by the first pass after.
#[tokio::test]
async fn a_copy_whose_source_gives_no_verdict_stays_owed_and_is_updated_once_its_retry_falls_due() {
    let source = SubscribingSource::start_updating(&identifier(SOURCE), InTurn::new(ResponseTemplate::new(503), ResponseTemplate::new(204)))
        .await
        .advertising_updates();
    let scene = scene_holding_the_copy(&source.stored(), json!({})).await;

    scene.adopt_terms_in_force().await.expect("the receiver is adopted");
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
    pretty_assertions::assert_eq!(
        scene.maps().seconds_until_due(&placed_copy()),
        Some(60),
        "the copy stays owed with its retry ahead"
    );

    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.updated().await.len(), 1);

    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    let updated = source.updated().await;
    pretty_assertions::assert_eq!(updated.len(), 2);
    pretty_assertions::assert_eq!(endpoint_of(&updated[1].1), &json!(CURRENT_RECEIVER));
    assert!(!scene.maps().owes(&placed_copy()));
}

/// A 404 says the source holds no copy under the identifier, which no update
/// mends, so a copy is placed under a new identifier, notifying the current
/// receiver, and the other is forgotten.
#[tokio::test]
async fn a_copy_its_source_no_longer_holds_is_placed_again_under_a_new_identifier() {
    let not_found = ResponseTemplate::new(404).set_body_json(json!({
        "type": "https://uri.etsi.org/ngsi-ld/errors/ResourceNotFound",
        "title": "Resource not found",
        "detail": "no subscription with this id"
    }));
    let source = SubscribingSource::start_updating(&identifier(SOURCE), not_found).await.advertising_updates();
    let scene = scene_holding_the_copy(&source.stored(), json!({})).await;

    scene.adopt_terms_in_force().await.expect("the receiver is adopted");
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
    pretty_assertions::assert_eq!(source.deleted().await, vec![copy_path(PLACED)]);
    let placed_again = source.placed().await;
    pretty_assertions::assert_eq!(placed_again.len(), 1);
    assert_ne!(placed_again[0]["id"], json!(PLACED), "the copy is placed under a new identifier");
    pretty_assertions::assert_eq!(endpoint_of(&placed_again[0]), &json!(CURRENT_RECEIVER));
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new());
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![identifier(PLACED)]);
    assert!(!scene.maps().owes(&placed_copy()));
}

/// Clause 5.8.1.4 updates a copy only at a source whose registration
/// indicates support for the Update Subscription operation, so a copy at one
/// that does not is replaced by one notifying the current receiver.
#[tokio::test]
async fn a_copy_at_a_registration_that_takes_no_update_is_placed_again() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_holding_the_copy(&source.stored(), json!({})).await;

    scene.adopt_terms_in_force().await.expect("the receiver is adopted");
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.updated().await, Vec::<(String, Value)>::new());
    pretty_assertions::assert_eq!(source.deleted().await, vec![copy_path(PLACED)]);
    let placed_again = source.placed().await;
    pretty_assertions::assert_eq!(placed_again.len(), 1);
    pretty_assertions::assert_eq!(endpoint_of(&placed_again[0]), &json!(CURRENT_RECEIVER));
    assert!(!scene.maps().owes(&placed_copy()));
}

/// A send that got no answer in time may have left the copy at the source, and
/// the source answers the copy sent again with `AlreadyExists`. What it holds is
/// what the earlier send left. A change of the terms since then is owed to the
/// claimed copy like to any other, so the pass that settles the copy updates it
/// too. Without a change the earlier send is what a later one would
/// be, and the copy owes nothing.
#[tokio::test]
async fn a_copy_its_source_already_held_when_its_claim_settled_owes_what_changed_since() {
    for (changed, updates) in [(true, 1), (false, 0)] {
        let source = SubscribingSource::start_with(
            &identifier(SOURCE),
            InTurn::new(late_acceptance(), already_exists()),
            ResponseTemplate::new(204),
        )
        .await
        .advertising_updates();
        let registration = source.stored_timing_out_after(FORWARDING_TIMEOUT);
        let scene = ReassemblyScene::start(SceneSpec {
            registrations: vec![registration.clone()],
            ..SceneSpec::default()
        })
        .await;

        scene.place_at(&registration).await.expect("the placement is claimed");
        let claimed = scene.maps().claimed()[0].remote_subscription.clone();
        if changed {
            scene.adopt_terms_in_force().await.expect("the terms are adopted");
        }
        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
        pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(SOURCE)), PlacementStanding::Settled);

        scene.maps().make_due();
        scene.settle_overdue().await.expect("the pass runs");
        let updated = source.updated().await;
        pretty_assertions::assert_eq!(updated.len(), updates, "changed {changed}");
        assert!(
            updated
                .iter()
                .all(|(path, body)| *path == copy_path(claimed.as_str()) && endpoint_of(body) == &json!(CURRENT_RECEIVER)),
            "{updated:?}"
        );
        assert!(!scene.maps().owes(&placed_copy()), "changed {changed}");
    }
}

/// Clause 5.8.2.4 updates the companion and the copies with every update of
/// the subscription, and that update names the current receiver, so nothing
/// is owed after it and the pass sends nothing more.
#[tokio::test]
async fn an_update_of_the_subscription_settles_what_the_companion_and_the_copy_owed() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene_holding_the_copy(&source.stored(), json!({})).await;

    scene.adopt_terms_in_force().await.expect("the receiver is adopted");
    scene.owe_adopted_terms().await.expect("the terms are owed");
    scene.update().await;

    assert!(!scene.maps().owes(&RedirectTarget::Companion));
    assert!(!scene.maps().owes(&placed_copy()));
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
}

/// An expired subscription takes part in no distributed operation (clause
/// 5.8.1.4). Its expiry withdraws its copies, and one that was cut off before it
/// did leaves them owed, so the pass withdraws them and the companion instead of
/// putting the update off. A later one deletes them at their sources, and nothing
/// stays owed.
#[tokio::test]
async fn the_copies_an_expired_subscription_still_owes_are_withdrawn() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene_holding_the_copy(&source.stored(), json!({"status": "expired"})).await;

    scene.adopt_terms_in_force().await.expect("the receiver is adopted");
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), vec![identifier(PLACED)]);
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.updated().await, Vec::<(String, Value)>::new());
    pretty_assertions::assert_eq!(source.deleted().await, vec![copy_path(PLACED)]);
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(SOURCE)), PlacementStanding::Absent);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::new());
    pretty_assertions::assert_eq!(
        scene.linked_companion(),
        Some(companion_subscription()),
        "the store unlinks a deleted companion"
    );
    pretty_assertions::assert_eq!(scene.deleted_subscriptions(), vec![companion_subscription()]);
}

/// An auxiliary source never holds a copy (clause 5.8.1.4), so a copy owed an
/// update at a registration made auxiliary since is withdrawn rather than
/// updated.
#[tokio::test]
async fn an_owed_copy_at_a_registration_made_auxiliary_is_withdrawn() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene_holding_the_copy(&source.stored_as_auxiliary(), json!({})).await;

    scene.maps().owe_registration_update(&identifier(SOURCE));
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.updated().await, Vec::<(String, Value)>::new());
    pretty_assertions::assert_eq!(source.deleted().await, vec![copy_path(PLACED)]);
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(SOURCE)), PlacementStanding::Absent);
}

/// The `q` of the local subscription as the store holds it.
const STORED_Q: &str = r#""https://example.org/terms/speed">10"#;

/// Clause 5.8.1.4 has the deployment's default decide whether the copy of a
/// subscription that leaves `splitEntities` out carries its `q`, so a copy
/// placed under the other default is updated to the one in force: it gains the
/// `q`, or loses it by the NGSI-LD Null. The companion carries no filter and
/// is left alone.
#[tokio::test]
async fn a_copy_placed_under_another_split_default_is_updated_to_the_one_in_force() {
    for (placed_as, held, in_force, q) in [
        (FilterCarriage::Strip, EnumSet::empty(), SplitEntitiesDefault::Complete, STORED_Q),
        (
            FilterCarriage::Keep,
            EnumSet::only(CopyMember::Q),
            SplitEntitiesDefault::Split,
            "urn:ngsi-ld:null",
        ),
    ] {
        let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
        let scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"q": STORED_Q}),
            registrations: vec![source.stored()],
            copies: vec![placed()],
            held_members: held,
            split_default: Some(in_force),
            ..SceneSpec::default()
        })
        .await;
        scene.adopt_carriage(placed_as).await.expect("the earlier terms are adopted");
        scene.maps().settle_debts();

        scene.adopt_terms_in_force().await.expect("the terms in force are adopted");
        assert!(scene.maps().owes(&placed_copy()), "{in_force:?}");
        assert!(!scene.maps().owes(&RedirectTarget::Companion), "{in_force:?}");
        scene.settle_overdue().await.expect("the pass runs");

        let updated = source.updated().await;
        pretty_assertions::assert_eq!(updated.len(), 1, "{in_force:?}");
        pretty_assertions::assert_eq!(updated.last().and_then(|(_, body)| body["q"].as_str()), Some(q), "{in_force:?}");
        assert!(!scene.maps().owes(&placed_copy()), "{in_force:?}");
    }
}

/// A change of the terms puts every copy behind at once. A pass goes through them
/// page after page while the sources answer, and sends each one update.
#[tokio::test]
async fn a_pass_goes_on_until_every_copy_holds_the_adopted_terms() {
    /// More copies than a pass owes their update at once.
    const COPIES: usize = 401;

    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let registrations: Vec<_> = (0..COPIES)
        .map(|number| source.stored_under(&identifier(&format!("urn:ngsi-ld:ContextSourceRegistration:numbered-{number}"))))
        .collect();
    let copies = registrations
        .iter()
        .enumerate()
        .map(|(number, registration)| ForwardedCopy {
            registration: registration.id.clone(),
            remote_subscription: identifier(&format!("urn:ngsi-ld:Subscription:numbered-{number}")),
        })
        .collect();
    let scene = ReassemblyScene::start(SceneSpec {
        registrations,
        copies,
        ..SceneSpec::default()
    })
    .await;

    for _ in 0..2 {
        scene.adopt_terms_in_force().await.expect("the terms are adopted");
        scene.settle_overdue().await.expect("the pass runs");
        let mut updated: Vec<String> = source.updated().await.into_iter().map(|(path, _)| path).collect();
        pretty_assertions::assert_eq!(updated.len(), COPIES);
        updated.sort_unstable();
        updated.dedup();
        pretty_assertions::assert_eq!(updated.len(), COPIES, "each copy is updated once");
    }
}

/// What a client changed is sent before the copies a change of the terms put
/// behind, and a source that gives no verdict on one of those is sent no other in
/// the same pass, however many it holds.
#[tokio::test]
async fn an_owed_update_goes_before_the_copies_of_earlier_terms() {
    let refusing = SubscribingSource::start_updating(&identifier(SOURCE), ResponseTemplate::new(503))
        .await
        .advertising_updates();
    let answering = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let numbered = |number: usize| identifier(&format!("urn:ngsi-ld:ContextSourceRegistration:numbered-{number}"));
    let registrations = vec![
        refusing.stored_under(&numbered(0)),
        answering.stored_under(&numbered(1)),
        answering.stored_under(&numbered(2)),
    ];
    let copies = (0..3)
        .map(|number| ForwardedCopy {
            registration: numbered(number),
            remote_subscription: identifier(&format!("urn:ngsi-ld:Subscription:numbered-{number}")),
        })
        .collect();
    let scene = ReassemblyScene::start(SceneSpec {
        registrations,
        copies,
        ..SceneSpec::default()
    })
    .await;

    scene.adopt_terms_in_force().await.expect("the terms are adopted");
    scene.maps().owe_registration_update(&numbered(2));
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    let paths: Vec<String> = answering.updated().await.into_iter().map(|(path, _)| path).collect();
    pretty_assertions::assert_eq!(
        paths.first(),
        Some(&copy_path("urn:ngsi-ld:Subscription:numbered-2")),
        "the changed registration first: {paths:?}"
    );
    pretty_assertions::assert_eq!(refusing.updated().await.len(), 1);
    assert!(scene.maps().owes(&RedirectTarget::CopyAt(numbered(0))), "what it did not rule on stays owed");
}
