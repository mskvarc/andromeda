//! The `jsonKeys` of a subscription reach the source with the `q` they qualify.

use andromeda_test_suite::{
    body_json::{json_absent, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    notification_sink::NotificationSink,
    relayed_copy::{accept_copies, placed_copy_id},
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    model::NgsiLdMediaType,
    query::{EntitySplitting, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: Create Subscription by type with q payload[city]=="Berlin" and `jsonKeys` payload, over an inclusive
/// registration that offers `createSubscription`, sends the source a copy with the q and `jsonKeys` the IRI of payload when
/// `splitEntities` is false, and one with neither when it is true
/// Clause: 5.8.1.4, 4.9, 5.2.12
/// Recorded: clause 5.8.1.4 removes `q`, `geoQ` and `scopeQ` from the copy under split entities alone and names no other
/// filter member, so `jsonKeys`, without which the source expands the key city, stays with the q
#[gtest]
#[tokio::test]
async fn n_sub_cre_7588_the_json_keys_reach_the_source_with_the_q_they_qualify() -> Result<()> {
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let sink = NotificationSink::start().await?;
        let source = ContextSource::start().await?;
        let parcel_type = namespace.entity_type("Parcel")?;
        let subscription_id = namespace.subscription_id(1)?;
        accept_copies(&source, "s1").await?;
        let registration = CSourceRegistration::builder(source.endpoint("s1")?)
            .id(namespace.registration_id(1)?)
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(parcel_type.clone()).with_id_pattern(namespace.id_pattern("Parcel")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::CreateSubscription])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let _cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?).subscription(&subscription_id);
        let subscription = Subscription::builder()
            .id(subscription_id.clone())
            .entities([parcel_type.as_str()])
            .q(q::attr("payload").member("city").eq("Berlin"))
            .json_keys(["payload"])
            .split_entities(splitting)
            .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
            .build()?;
        broker.subscriptions().create(&subscription).send().await?;
        placed_copy_id(&source, "s1", &parcel_type).await?;
        let copies = source.received_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions").await?;
        verify_that!(copies, len(eq(1)))?;
        let copy = copies[0].body.as_slice();
        if splitting == EntitySplitting::Whole {
            expect_that!(copy, not(json_absent("$.q")));
            expect_that!(copy, json_equals("$.jsonKeys", "https://uri.etsi.org/ngsi-ld/default-context/payload"));
        } else {
            expect_that!(copy, json_absent("$.q"));
            expect_that!(copy, json_absent("$.jsonKeys"));
        }
    }
    Ok(())
}
