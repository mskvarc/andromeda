//! Which context sources a local subscription's context source filter places
//! its reduced copies at (Table 5.2.12-1, clauses 5.8.1.4 and 5.11.2.4), run
//! against a service wired to in-memory doubles.

use crate::reassembly_harness::{
    ReassemblyScene,
    SceneSpec,
    chain_of,
    identifier,
    subscribing_source::{SPEED, SubscribingSource},
};
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use chrono::Utc;
use sonic_rs::{JsonValueTrait, json};

/// The `csf` of the local subscription as the store holds it, its property
/// term expanded: the sources whose registration has the `tier` "gold".
const GOLD_TIER: &str = r#""https://uri.etsi.org/ngsi-ld/default-context/tier"=="gold""#;

/// [`GOLD_TIER`] as the copy carries it: the core context a copy without a
/// `jsonldContext` is written under abbreviates `tier`.
const GOLD_TIER_FORWARDED: &str = r#"tier=="gold""#;

/// Table 5.2.12-1 has the `csf` of an entity subscription "met by Context
/// Source Registrations describing Context Sources to be used", so the copy
/// goes to the source registered in the gold tier alone, carrying the `csf`
/// spelled in the `@context` the copy is written under, and to neither the
/// silver one nor the one registered without a tier.
#[tokio::test]
async fn a_context_source_filter_places_the_copy_only_at_the_sources_whose_registration_meets_it() {
    let gold = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:gold")).await;
    let silver = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:silver")).await;
    let untiered = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:untiered")).await;
    let scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"watchedAttributes": [SPEED], "csf": GOLD_TIER}),
        registrations: vec![gold.stored_in_tier("gold"), silver.stored_in_tier("silver"), untiered.stored()],
        ..SceneSpec::default()
    })
    .await;

    scene.create().await;

    let placed = gold.placed().await;
    let [copy] = placed.as_slice() else {
        panic!("one copy is placed at the gold source: {placed:?}");
    };
    pretty_assertions::assert_eq!(copy["csf"], json!(GOLD_TIER_FORWARDED));
    pretty_assertions::assert_eq!(silver.placed().await, Vec::<sonic_rs::Value>::new());
    pretty_assertions::assert_eq!(untiered.placed().await, Vec::<sonic_rs::Value>::new());
}

/// Without a `csf` the copy goes to every source the selectors and the
/// watched attributes match, whatever tier its registration declares.
#[tokio::test]
async fn a_subscription_without_a_context_source_filter_places_a_copy_at_every_matching_source() {
    let gold = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:gold")).await;
    let silver = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:silver")).await;
    let untiered = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:untiered")).await;
    let scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"watchedAttributes": [SPEED]}),
        registrations: vec![gold.stored_in_tier("gold"), silver.stored_in_tier("silver"), untiered.stored()],
        ..SceneSpec::default()
    })
    .await;

    scene.create().await;

    for source in [&gold, &silver, &untiered] {
        let placed = source.placed().await;
        pretty_assertions::assert_eq!(placed.len(), 1, "{placed:?}");
        assert!(placed.first().is_some_and(|copy| copy.get("csf").is_none()), "{placed:?}");
    }
}

/// Table 6.3.18-2: a subscription another broker forwarded here is not placed at
/// that broker again, at its creation, by a companion notification naming the
/// broker's registration, by an update, or by one that makes it active again
/// after its expiry. It would come back to the broker it came from, which would
/// be notified of its own entities twice.
#[tokio::test]
async fn a_source_the_subscription_came_through_is_never_given_a_copy() {
    let forwarder = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:forwarder")).await;
    let other = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:other"))
        .await
        .advertising_updates();
    let scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"watchedAttributes": [SPEED]}),
        registrations: vec![forwarder.stored_aliased("broker-a"), other.stored()],
        ..SceneSpec::default()
    })
    .await;

    scene.create_through(chain_of(&["broker-a"]).as_ref()).await;
    let companion = scene.linked_companion().expect("a companion is linked");
    let notified = json!({
        "id": "urn:ngsi-ld:Notification:companion",
        "type": "ContextSourceNotification",
        "subscriptionId": companion.as_str(),
        "notifiedAt": "2026-12-23T12:00:00Z",
        "triggerReason": "newlyMatching",
        "data": [forwarder.notified(), other.notified()]
    });
    scene.post(&notified).await.expect("the notification is handled");
    scene.update().await;
    pretty_assertions::assert_eq!(other.placed().await.len(), 1);

    scene.store_local(&json!({"watchedAttributes": [SPEED], "status": "expired"}));
    scene.expire().await;
    scene.maps().unlink_companion();
    scene.store_local(&json!({"watchedAttributes": [SPEED]}));
    scene.update().await;

    pretty_assertions::assert_eq!(other.placed().await.len(), 2);
    pretty_assertions::assert_eq!(forwarder.placed().await, Vec::<sonic_rs::Value>::new());
}

/// A database of an earlier release does not say which context sources a
/// subscription came through. One that notifies the receiver of a registered
/// broker is a copy that broker placed here, and is never placed back at it.
#[tokio::test]
async fn a_copy_an_earlier_release_took_from_a_broker_is_not_placed_back_at_it() {
    let forwarder = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:forwarder")).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![forwarder.stored_aliased("broker-a")],
        notified: Some(forwarder.receiver()),
        ..SceneSpec::default()
    })
    .await;

    scene.adopt_terms_in_force().await.expect("the terms are adopted");
    scene.settle_overdue().await.expect("the pass runs");
    scene.update().await;

    pretty_assertions::assert_eq!(forwarder.placed().await, Vec::<sonic_rs::Value>::new());
}

/// In a ring of brokers a subscription comes back to where it was made through
/// one whose receiver it does not notify, so while its sources are not recorded
/// a source without a copy may be on that way. It is given one once a write of
/// the subscription says that it still calls for it, and a source that holds a
/// copy goes on following the subscription.
#[tokio::test]
async fn a_source_without_a_copy_is_given_none_by_an_upgrade_that_finds_the_origin_unknown() {
    let bare = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:bare")).await;
    let holding = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:holding"))
        .await
        .advertising_updates();
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![bare.stored(), holding.stored()],
        copies: vec![ForwardedCopy {
            registration: identifier("urn:ngsi-ld:ContextSourceRegistration:holding"),
            remote_subscription: identifier("urn:ngsi-ld:Subscription:placed"),
        }],
        ..SceneSpec::default()
    })
    .await;
    scene.maps().forget_origin(Utc::now());

    scene.adopt_terms_in_force().await.expect("the terms are adopted");
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(bare.placed().await, Vec::<sonic_rs::Value>::new());
    pretty_assertions::assert_eq!(holding.updated().await.len(), 1);

    scene.store_local(&json!({"modifiedAt": "2999-01-01T00:00:00Z"}));
    scene.update().await;
    pretty_assertions::assert_eq!(bare.placed().await.len(), 1);
}
