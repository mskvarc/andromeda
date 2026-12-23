//! How the distributed subscription side places one reduced copy at a context
//! source (clause 5.8.1.4), meaning what it records and routes before the
//! source receives the copy and what it keeps once the source has answered,
//! run against a service wired to in-memory doubles.

use crate::reassembly_harness::{
    ReassemblyScene,
    SceneSpec,
    copy_subscription,
    forwarding_maps::{ForwardingMaps, PlacementStanding},
    identifier,
    recording_router::RecordingRouter,
    subscribing_source::{SPEED, SubscribingSource},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use sonic_rs::{JsonValueTrait, Value, json};
use std::{
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use wiremock::{Request, Respond, ResponseTemplate};

/// The registration of the source the copy is placed at.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:placed";

/// What the mappings and the route held when the source received a copy.
#[derive(Debug, Clone)]
struct AtArrival {
    /// The copies claimed by then.
    claimed: Vec<ForwardedCopy>,
    /// The identifiers routed by then.
    routed: Vec<Identifier>,
    /// The identifier the copy the source received carries.
    placed: Identifier,
}

/// A placement answer that notes what the mappings and the route of a scene held
/// when the copy arrived, and accepts it.
#[derive(Clone, Default)]
struct ArrivalProbe {
    /// The mappings and the route of the scene, once it has started.
    scene: Arc<OnceLock<(Arc<ForwardingMaps>, Arc<RecordingRouter>)>>,
    /// What was held when the copy arrived, once it has.
    seen: Arc<Mutex<Option<AtArrival>>>,
}

impl Respond for ArrivalProbe {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let copy: Value = sonic_rs::from_slice(&request.body).expect("a placed subscription is JSON");
        let placed = identifier(copy["id"].as_str().expect("the copy names its identifier"));
        let (maps, router) = self.scene.get().expect("the scene has started");
        *self.seen.lock().expect("the probe is never poisoned") = Some(AtArrival {
            claimed: maps.claimed(),
            routed: router.registered(),
            placed,
        });
        ResponseTemplate::new(201)
    }
}

/// A scene whose local subscription watches [`SPEED`], whose registration
/// store holds `registration`, with the copies `copies` already held at the
/// sources.
async fn scene_holding(registration: ContextSourceRegistration, copies: Vec<ForwardedCopy>) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"watchedAttributes": [SPEED]}),
        registrations: vec![registration],
        copies,
        ..SceneSpec::default()
    })
    .await
}

/// Where the placement at [`SOURCE`] stands.
fn placement(scene: &ReassemblyScene) -> PlacementStanding {
    scene.maps().placement_at(&identifier(SOURCE))
}

/// The one copy claimed at [`SOURCE`], read off the mappings.
fn the_claim(maps: &ForwardingMaps) -> ForwardedCopy {
    let claimed = maps.claimed();
    let [claim] = claimed.as_slice() else {
        panic!("one copy is claimed: {claimed:?}");
    };
    pretty_assertions::assert_eq!(claim.registration, identifier(SOURCE));
    claim.clone()
}

/// A source answers a notification under an identifier this broker does not
/// know with nothing it retries, so the copy has to be recorded and routed by
/// the time the source holds it.
#[tokio::test]
async fn a_copy_is_recorded_and_routed_before_its_source_receives_it() {
    let probe = ArrivalProbe::default();
    let source = SubscribingSource::start_answering(&identifier(SOURCE), probe.clone()).await;
    let scene = scene_holding(source.stored(), Vec::new()).await;
    assert!(probe.scene.set((scene.maps(), scene.router())).is_ok(), "the scene is set once");

    scene.place_at(&source.stored()).await.expect("the copy is placed");

    let at_arrival = probe
        .seen
        .lock()
        .expect("the probe is never poisoned")
        .clone()
        .expect("the source received the copy");
    pretty_assertions::assert_eq!(
        at_arrival.claimed,
        vec![ForwardedCopy {
            registration: identifier(SOURCE),
            remote_subscription: at_arrival.placed.clone(),
        }]
    );
    pretty_assertions::assert_eq!(at_arrival.routed, vec![at_arrival.placed]);
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled);
    pretty_assertions::assert_eq!(scene.router().unregistered(), Vec::<Identifier>::new());
}

/// A source that refuses the copy is given it no further, so the claim and the
/// route end and a later placement can claim the source again. The claim does
/// not say whether an earlier send reached the source, so the copy is deleted
/// there.
#[tokio::test]
async fn a_copy_the_source_refuses_is_released() {
    let source = SubscribingSource::start_answering(&identifier(SOURCE), ResponseTemplate::new(400)).await;
    let scene = scene_holding(source.stored(), Vec::new()).await;

    scene.place_at(&source.stored()).await.expect("the placement is settled");

    let claim = the_claim(&scene.maps());
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Absent);
    pretty_assertions::assert_eq!(scene.router().registered(), vec![claim.remote_subscription.clone()]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![claim.remote_subscription]);
    pretty_assertions::assert_eq!(source.deleted().await.len(), 1);
    pretty_assertions::assert_eq!(scene.maps().withdrawn_copies(), Vec::<Identifier>::new());
}

/// A source that is not reached when a copy is first sent (here a refused
/// connection) may be reached later, so the claim and the route stay, and the
/// copy is sent again.
#[tokio::test]
async fn a_copy_whose_first_send_never_reached_its_source_stays_claimed() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_holding(source.stored(), Vec::new()).await;

    scene.place_at(&source.stored_at_a_closed_port()).await.expect("the placement is settled");

    let claim = the_claim(&scene.maps());
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Claimed);
    pretty_assertions::assert_eq!(scene.router().registered(), vec![claim.remote_subscription]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), Vec::<Identifier>::new());
}

/// A source that does not answer within the registration's timeout may still
/// create the copy and notify under it, so the claim and the route stay.
#[tokio::test]
async fn a_copy_the_source_does_not_answer_in_time_stays_recorded_and_routed() {
    let late = ResponseTemplate::new(201).set_delay(Duration::from_secs(5));
    let source = SubscribingSource::start_answering(&identifier(SOURCE), late).await;
    let scene = scene_holding(source.stored(), Vec::new()).await;

    scene
        .place_at(&source.stored_timing_out_after(Duration::from_millis(200)))
        .await
        .expect("the placement is settled");

    let claim = the_claim(&scene.maps());
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Claimed);
    pretty_assertions::assert_eq!(scene.router().registered(), vec![claim.remote_subscription]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), Vec::<Identifier>::new());
}

/// A gateway answers 504 once it has passed the copy on and the source behind
/// it gave no answer in time (RFC 9110 section 15.6.5), so the source may
/// still create the copy and notify under it, and the claim and the route
/// stay.
#[tokio::test]
async fn a_copy_a_gateway_timed_out_on_stays_recorded_and_routed() {
    let source = SubscribingSource::start_answering(&identifier(SOURCE), ResponseTemplate::new(504)).await;
    let scene = scene_holding(source.stored(), Vec::new()).await;

    scene.place_at(&source.stored()).await.expect("the placement is settled");

    let claim = the_claim(&scene.maps());
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Claimed);
    pretty_assertions::assert_eq!(scene.router().registered(), vec![claim.remote_subscription]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), Vec::<Identifier>::new());
}

/// A source that answers the copy with `AlreadyExists` (clause 5.5.2) holds a
/// subscription under its identifier, so the claim is settled and the route
/// kept.
#[tokio::test]
async fn a_copy_the_source_answers_already_exists_for_is_settled() {
    let already_exists = ResponseTemplate::new(409).set_body_json(json!({
        "type": "https://uri.etsi.org/ngsi-ld/errors/AlreadyExists",
        "detail": "a subscription with this id already exists"
    }));
    let source = SubscribingSource::start_answering(&identifier(SOURCE), already_exists).await;
    let scene = scene_holding(source.stored(), Vec::new()).await;

    scene.place_at(&source.stored()).await.expect("the placement is settled");

    let claim = the_claim(&scene.maps());
    pretty_assertions::assert_eq!(placement(&scene), PlacementStanding::Settled);
    pretty_assertions::assert_eq!(scene.router().registered(), vec![claim.remote_subscription]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), Vec::<Identifier>::new());
}

/// A source that echoes the copy under an identifier of its own notifies under
/// that one (clause 5.2.12), so the copy is recorded and routed under it, and
/// the minted identifier is forgotten.
#[tokio::test]
async fn a_copy_the_source_holds_under_another_identifier_is_recorded_and_routed_under_it() {
    let assigned = identifier("urn:ngsi-ld:Subscription:assigned");
    let echoed = ResponseTemplate::new(201).set_body_json(json!({"id": assigned.as_str(), "type": "Subscription"}));
    let source = SubscribingSource::start_answering(&identifier(SOURCE), echoed).await;
    let scene = scene_holding(source.stored(), Vec::new()).await;

    scene.place_at(&source.stored()).await.expect("the copy is placed");

    let minted = the_claim(&scene.maps()).remote_subscription;
    pretty_assertions::assert_eq!(scene.maps().recorded_at(&identifier(SOURCE)), Some(assigned.clone()));
    pretty_assertions::assert_eq!(scene.router().registered(), vec![minted.clone(), assigned]);
    pretty_assertions::assert_eq!(scene.router().unregistered(), vec![minted]);
}

/// Two placements of the same copy, such as the one a creation makes and the
/// one the companion's notification asks for, send it once, since the second
/// finds the first recorded and sends nothing.
#[tokio::test]
async fn a_source_already_holding_a_copy_is_sent_none() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let held = ForwardedCopy {
        registration: identifier(SOURCE),
        remote_subscription: copy_subscription(),
    };
    let scene = scene_holding(source.stored(), vec![held]).await;

    scene.place_at(&source.stored()).await.expect("the placement is settled");

    pretty_assertions::assert_eq!(source.placed().await, Vec::<Value>::new());
    pretty_assertions::assert_eq!(scene.maps().claimed(), Vec::<ForwardedCopy>::new());
    pretty_assertions::assert_eq!(scene.router().registered(), Vec::<Identifier>::new());
}

/// Clause 5.8.1.4 forwards a subscription only to a registration that
/// advertises its creation, so one that does not is neither claimed nor sent
/// anything.
#[tokio::test]
async fn a_registration_not_advertising_subscription_creation_is_neither_claimed_nor_sent_a_copy() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    let scene = scene_holding(source.stored(), Vec::new()).await;

    scene
        .place_at(&source.stored_without_subscription_creation())
        .await
        .expect("the placement is settled");

    pretty_assertions::assert_eq!(source.placed().await, Vec::<Value>::new());
    pretty_assertions::assert_eq!(scene.maps().claimed(), Vec::<ForwardedCopy>::new());
    pretty_assertions::assert_eq!(scene.router().registered(), Vec::<Identifier>::new());
}
