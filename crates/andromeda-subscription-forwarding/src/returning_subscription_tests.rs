//! What becomes of a subscription that came back to a tenant it had passed
//! through, and the chain that shows it (clauses 5.8.1.4 and 6.3.18), run
//! against a service wired to in-memory doubles.

use crate::{
    reassembly_harness::{
        OWN_ALIAS,
        ReassemblyScene,
        SceneSpec,
        chain_of,
        companion_subscription,
        forwarding_maps::PlacementStanding,
        identifier,
        subscribing_source::SubscribingSource,
    },
    redirect_ledger::RedirectTarget,
};
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use chrono::Utc;
use http::Method;
use sonic_rs::Value;

/// The registration of a source without an alias, so no chain says that the
/// subscription came through it.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:unnamed";

/// The copy at [`SOURCE`].
const PLACED: &str = "urn:ngsi-ld:Subscription:placed";

/// A scene whose registration store holds `source` and whose subscription has a
/// copy there.
async fn scene_with_a_copy_at(source: &SubscribingSource, notified: Option<String>) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        registrations: vec![source.stored()],
        copies: vec![ForwardedCopy {
            registration: identifier(SOURCE),
            remote_subscription: identifier(PLACED),
        }],
        notified,
        ..SceneSpec::default()
    })
    .await
}

/// Two brokers registered with each other would place a copy of each other's
/// copies without end. The tenant finds its own name in the chain, as an
/// operation on entities does, whatever the registrations say, and places the
/// subscription nowhere at its creation, by an update and by the background
/// pass.
#[tokio::test]
async fn a_subscription_that_passed_through_this_tenant_is_placed_nowhere() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![source.stored()],
        ..SceneSpec::default()
    })
    .await;

    scene.create_through(chain_of(&[OWN_ALIAS, "broker-b"]).as_ref()).await;
    scene.update().await;
    scene.maps().make_due();
    scene.settle_overdue().await.expect("the pass runs");

    pretty_assertions::assert_eq!(source.placed().await, Vec::<Value>::new());
    pretty_assertions::assert_eq!(scene.linked_companion(), None);
    assert!(!scene.maps().owes(&RedirectTarget::Companion), "nothing is left to be done for it");
}

/// Clause 4.3.6.4 considers each tenant separately, so a chain that names
/// another tenant of this broker is no loop.
#[tokio::test]
async fn a_subscription_that_passed_through_another_tenant_of_this_broker_is_placed() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![source.stored()],
        ..SceneSpec::default()
    })
    .await;

    let another_tenant = format!("{OWN_ALIAS}~city");
    scene.create_through(chain_of(&[&another_tenant, "broker-b"]).as_ref()).await;

    pretty_assertions::assert_eq!(source.placed().await.len(), 1);
}

/// Clause 6.3.18: a broker passing a request on adds its own alias to the chain
/// it received. The copy is placed and updated long after the request that
/// created the subscription, and names every source it came through all the same.
#[tokio::test]
async fn a_copy_is_placed_and_updated_with_the_chain_of_its_subscription_and_this_broker() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = ReassemblyScene::start(SceneSpec {
        registrations: vec![source.stored()],
        ..SceneSpec::default()
    })
    .await;

    scene.create_through(chain_of(&["broker-z", "broker-y"]).as_ref()).await;
    scene.update().await;

    let chain = vec![format!("1.1 broker-z, 1.1 broker-y, 1.1 {OWN_ALIAS}")];
    pretty_assertions::assert_eq!(source.chains(Method::POST).await, chain);
    pretty_assertions::assert_eq!(source.chains(Method::PATCH).await, chain);
}

/// A release that stored no chain placed copies of a subscription that had come
/// back. The next update from the broker that placed it here names the chain, and
/// the copies and the companion are withdrawn.
#[tokio::test]
async fn a_subscription_found_to_have_come_back_loses_its_copies() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene_with_a_copy_at(&source, None).await;
    scene.maps().forget_origin(Utc::now());

    scene.maps().learn_origin(chain_of(&[OWN_ALIAS, "broker-b"]).as_ref());
    scene.update().await;

    pretty_assertions::assert_eq!(source.updated().await, Vec::<(String, Value)>::new());
    pretty_assertions::assert_eq!(source.deleted().await, vec![format!("/ngsi-ld/v1/subscriptions/{PLACED}")]);
    // The source may be one the chain names, which a request carrying the chain
    // would never reach.
    pretty_assertions::assert_eq!(source.chains(Method::DELETE).await, vec![format!("1.1 {OWN_ALIAS}")]);
    pretty_assertions::assert_eq!(scene.maps().placement_at(&identifier(SOURCE)), PlacementStanding::Absent);
    pretty_assertions::assert_eq!(scene.deleted_subscriptions(), vec![companion_subscription()]);
}

/// Two brokers on a release that stored no chain multiplied each other's copies.
/// The copy that went back to where the subscription came from can't be told from
/// one at another tenant of that broker, so the first pass after the upgrade
/// updates it. The other broker does the same with its copy here and names itself,
/// and the one that went back is withdrawn.
#[tokio::test]
async fn a_copy_placed_back_where_it_came_from_is_withdrawn_once_its_broker_names_itself() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let scene = scene_with_a_copy_at(&source, Some(source.receiver())).await;
    scene.maps().forget_origin(Utc::now());

    scene.adopt_terms_in_force().await.expect("the terms are adopted");
    scene.settle_overdue().await.expect("the pass runs");
    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
    pretty_assertions::assert_eq!(source.deleted().await, Vec::<String>::new());

    scene.maps().learn_origin(chain_of(&["broker-b"]).as_ref());
    scene.update().await;

    pretty_assertions::assert_eq!(source.updated().await.len(), 1);
    pretty_assertions::assert_eq!(source.placed().await, Vec::<Value>::new());
    pretty_assertions::assert_eq!(source.deleted().await, vec![format!("/ngsi-ld/v1/subscriptions/{PLACED}")]);
}
