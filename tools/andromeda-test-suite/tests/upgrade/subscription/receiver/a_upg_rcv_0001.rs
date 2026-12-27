//! A copy and the companion a hub placed on the release keep the Subscription notified once the hub is upgraded.

use andromeda_test_suite::{
    body_json::json_equals,
    body_pattern::BodyPattern,
    broker::{self, BrokerClient},
    broker_process::BrokerProcess,
    broker_role::BrokerRole,
    context_source::ContextSource,
    core_context::core_context,
    forwarded_body,
    forwarded_operation::expect_forwarded,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{accept_copies, notification_body_numbered, placed_copy, register_copy_source, register_numbered_copy_source, relay},
    source_request::SourceRequest,
    wire::{andromeda_uri, api_uri},
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{
        UncheckedDocument,
        headers::{Via, ViaEntry},
        operation::{RegisterContextSource, UpdateSubscription},
    },
    model::{APPLICATION_LD_JSON, Entity, NgsiLdMediaType, RawJson},
    query::{EntitySplitting, Locality},
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationInfo, RegistrationManagementInfo},
    scripted::Strictness,
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment, SubscriptionId},
};

/// Pins: a Subscription the hub created on v1.0.0, whose copy it placed at a context source naming the receiver v1.0.0
/// served (`/ngsi-ld/v1/notifications`), reaches its subscriber once the hub runs the working tree over the same
/// database: the hub updates the copy at the source to name the receiver it serves (`/ngsi-ld/andromeda/v1/notifications`)
/// and relays what the source sends under it, and its companion has a source registered after the upgrade take a copy
/// naming that receiver, whose notification is relayed too
///
/// The copy v1.0.0 placed at a source registered with `localOnly` is updated to be `localOnly` itself, by a request with
/// no query string
///
/// Two further Subscriptions a peer created on v1.0.0 through a request whose Via header names the `contextSourceAlias`
/// of the peer's registration, one notifying the receiver of the peer and one another address, are not placed at the
/// peer after the upgrade, nor by an update whose Via header names the peer
/// Clause: 5.8.1.4, 5.8.6, 5.2.34, 5.5.13, 6.3.18
/// Recorded: the receiver is a route of Andromeda's own, so the hub updates every copy and companion a release placed
/// with another receiver; the update falls due when the upgraded hub first opens the tenant and is sent by the
/// background pass within a minute. No release recorded the brokers a Subscription came through, and one placed back
/// where it came from has every change there delivered twice
#[gtest]
#[tokio::test]
async fn a_upg_rcv_0001_a_subscription_placed_at_a_source_before_the_upgrade_still_reaches_its_subscriber() -> Result<()> {
    let namespace = Namespace::fresh();
    let hub = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    register_copy_source(&hub, &source, &namespace, "s1").await?;
    accept_copies(&source, "s4").await?;
    let local_only = CSourceRegistration::builder(source.endpoint("s4")?)
        .id(namespace.registration_id(4)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .operations([OperationGroup::FederationOps])
        .management(RegistrationManagementInfo::builder().locality(Locality::Local).build()?)
        .build()?;
    hub.registrations().register(&local_only).send().await?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .split_entities(EntitySplitting::Whole)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    hub.subscriptions().create(&subscription).send().await?;
    let placed = forwarded_body::subscription(&placed_copy(&source, "s1", &vehicle_type).await?)?;
    let copy_id = placed.id().clone();
    placed_copy(&source, "s4", &vehicle_type).await?;
    expect_that!(placed.notification().endpoint().uri().as_str(), eq(api_uri(&hub, "notifications")?.to_string()));
    let peer = Peer::register(&hub, &source, &namespace).await?;
    let notifying_peer = format!("{}notifications", source.api_root("peer")?);
    for (number, endpoint) in [(2, notifying_peer), (3, sink.endpoint(2)?.to_string())] {
        peer.place(&hub, &namespace, number, &endpoint).await?;
    }

    BrokerProcess::of(BrokerRole::Front)?.upgrade().await?;
    // Read before the upgraded hub opens the tenant, so what v1.0.0 placed there itself is in it.
    let returned_before = peer.returned(&source).await?;
    hub.subscriptions().retrieve(&subscription_id).send().await?;
    let receiver = andromeda_uri(&hub, "notifications")?.to_string();
    let updated = source
        .wait_for_matching(&SourceRequest::matching(Method::PATCH, "/s1/ngsi-ld/v1/subscriptions/.+"), 1)
        .await?;
    let retargeted = SubscriptionFragment::builder()
        .notification(NotificationParams::builder(Endpoint::builder(receiver.as_str()).build()?).build()?)
        .build()?;
    let update = UpdateSubscription::builder().id(&copy_id).fragment(&retargeted).build();
    expect_that!(expect_forwarded(source.api_root("s1")?, &update, Strictness::Partial, &updated), ok(anything()));
    relay_vehicle(&hub, &sink, &namespace, &copy_id, 1).await?;
    let scoped = source
        .wait_for_matching(&SourceRequest::matching(Method::PATCH, "/s4/ngsi-ld/v1/subscriptions/.+"), 1)
        .await?;
    let scoped = scoped.first().or_fail()?;
    expect_that!(scoped.body.as_slice(), json_equals("$.localOnly", true));
    expect_that!(scoped.url.query(), none());

    register_numbered_copy_source(&hub, &source, &namespace, "s2", 2).await?;
    let placed_after = forwarded_body::subscription(&placed_copy(&source, "s2", &vehicle_type).await?)?;
    expect_that!(placed_after.notification().endpoint().uri().as_str(), eq(&receiver));
    relay_vehicle(&hub, &sink, &namespace, placed_after.id(), 2).await?;

    let described = SubscriptionFragment::builder().description("marker-two").build()?;
    peer.of(&hub)?.subscriptions().update(&namespace.subscription_id(3)?, &described).send().await?;
    verify_that!(peer.returned(&source).await?, eq(returned_before))
}

/// A broker the hub has registered under an alias, and that placed copies of its Subscriptions at the hub.
struct Peer {
    /// The `contextSourceAlias` its registration names it by.
    alias: String,
}

impl Peer {
    /// Registers `source`, beneath `/peer`, with the hub as a broker holding the test's `Truck`s.
    async fn register(hub: &BrokerClient, source: &ContextSource, namespace: &Namespace) -> Result<Peer> {
        accept_copies(source, "peer").await?;
        let alias = format!("cs-{namespace}");
        let registration = CSourceRegistration::builder(source.endpoint("peer")?)
            .id(namespace.registration_id(3)?)
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(namespace.entity_type("Truck")?).with_id_pattern(namespace.id_pattern("Truck")?)])
                .build()?])
            .operations([OperationGroup::FederationOps])
            .build()?;
        // The model refuses it (a registration contextSourceAlias), so `contextSourceAlias` is written as text.
        let named: RawJson = format!(r#""{alias}""#).parse()?;
        let document = UncheckedDocument::try_from(registration.render())?.set_member("contextSourceAlias", &named);
        let request = hub
            .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
            .document(&document);
        expect_that!(&hub.send_unchecked(request).await, answered(StatusCode::CREATED));
        Ok(Peer { alias })
    }

    /// The hub as the peer sends it requests, naming itself in the Via header of each.
    fn of(&self, hub: &BrokerClient) -> Result<BrokerClient> {
        Ok(hub.with_header(Via::try_from_entries([format!("1.1 {}", self.alias).parse::<ViaEntry>()?])?)?)
    }

    /// Creates the Subscription numbered `number` to `Truck`s on the hub, notifying `endpoint`, as the peer places a
    /// copy there.
    async fn place(&self, hub: &BrokerClient, namespace: &Namespace, number: u32, endpoint: &str) -> Result<()> {
        let subscription = Subscription::builder()
            .id(namespace.subscription_id(number)?)
            .entities([namespace.entity_type("Truck")?.as_str()])
            .notification(NotificationParams::builder(Endpoint::builder(endpoint).accept(NgsiLdMediaType::Json).build()?).build()?)
            .build()?;
        self.of(hub)?.subscriptions().create(&subscription).send().await?;
        Ok(())
    }

    /// How many copies the hub has placed at the peer.
    async fn returned(&self, source: &ContextSource) -> Result<usize> {
        Ok(source.received_on(Method::POST, "/peer/ngsi-ld/v1/subscriptions").await?.len())
    }
}

/// Relays a notification of the Vehicle numbered `number` under the copy `copy_id`, as its source sends it, and waits
/// for the subscriber to be sent it.
async fn relay_vehicle(hub: &BrokerClient, sink: &NotificationSink, namespace: &Namespace, copy_id: &SubscriptionId, number: u32) -> Result<()> {
    let vehicle_id = namespace.urn("Vehicle", number)?;
    let vehicle = Entity::output_builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .property("speed", 40)
        .build()?;
    let body = notification_body_numbered(namespace, number, copy_id, vec![vehicle], core_context()?)?;
    let answer = relay(hub, &APPLICATION_LD_JSON, &body).await?;
    expect_that!(&answer, answered(StatusCode::OK));
    let relayed = sink
        .wait_for_at_least_where(1, &[BodyPattern::Selects(format!("$.data[?(@.id == '{vehicle_id}')]").parse()?)], 1)
        .await?;
    verify_that!(relayed, len(eq(1)))
}
