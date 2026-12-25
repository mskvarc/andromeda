//! No notification is sent of an Entity a pick or an omit leaves no member of.

use andromeda_test_suite::{
    attribute_matcher::property,
    body_json::{json_absent, json_count, json_exists},
    broker,
    broker::BrokerClient,
    cleanup::Cleanup,
    entity_matcher::has_attribute,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Input, Lossless, NgsiLdMediaType, Property},
    query::projection::Projection,
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};

/// Creates `subscription` on `broker`, deleted again when the answer is dropped.
async fn subscribed(broker: &BrokerClient, subscription: &Subscription<Input>) -> Result<Cleanup> {
    broker.subscriptions().create(subscription).send().await?;
    Ok(Cleanup::of(broker).subscription_of(subscription))
}

/// Pins: after the creation of Room 1, which has a level without a `datasetId`, and of Room 2, which has a humidity and a
/// level in the dataset a, a Subscription with pick humidity, one with omit id, type and level, one with pick level and
/// the `datasetId` a and one with pick humidity and `throttling` 3600 are each notified once, of Room 2, and one with pick
/// id and humidity twice, of Room 1 by its id alone. A periodic one with pick humidity carries Room 2 alone. The deletion
/// of Room 1 is notified with `deletedAt` to one with pick humidity and the trigger `entityDeleted`
/// Clause: 5.8.6, 4.21, 5.2.12, 5.2.14
/// Recorded: clause 5.8.6 reduces every notified Entity "down to only contain the defined entity members listed", as
/// clause 5.7.2.5 does for a Query, and "If there are no matching Entities, no Notification is sent". A notification that
/// is not sent opens no `throttling` window
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9866_an_entity_a_list_leaves_empty_is_not_notified() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let (room_type, dataset) = (namespace.entity_type("Room")?, namespace.dataset_id("Dataset", "a")?);
    let (level_room, humid_room) = (namespace.urn("Room", 1)?, namespace.urn("Room", 2)?);
    let endpoint = |name: &str| -> Result<_> { Ok(Endpoint::builder(sink.endpoint(name)?).accept(NgsiLdMediaType::Json).build()?) };
    let picking = |name: &str, pick: &str| -> Result<_> { Ok(NotificationParams::builder(endpoint(name)?).pick(pick.parse::<Projection>()?).build()?) };
    let rooms = |name: &str| -> Result<_> { Ok(Subscription::builder().id(namespace.subscription_id(name)?).entities([room_type.as_str()])) };
    let omitting = NotificationParams::builder(endpoint("omit")?)
        .omit("id,type,level".parse::<Projection>()?)
        .build()?;
    let mut cleanups = Vec::new();
    for subscription in [
        rooms("pick")?.notification(picking("pick", "humidity")?).build()?,
        rooms("omit")?.notification(omitting).build()?,
        rooms("dataset")?
            .dataset_ids([dataset.clone()])
            .notification(picking("dataset", "level")?)
            .build()?,
        rooms("throttled")?.throttling(3600).notification(picking("throttled", "humidity")?).build()?,
        rooms("id")?.notification(picking("id", "id,humidity")?).build()?,
        rooms("deleted")?
            .notification_triggers([NotificationTrigger::EntityDeleted])
            .notification(picking("deleted", "humidity")?)
            .build()?,
    ] {
        cleanups.push(subscribed(&broker, &subscription).await?);
    }

    let room = |id| Entity::builder().id(id).entity_type(room_type.clone());
    let leveled = room(level_room.clone()).property("level", 1).build()?;
    broker.entities().create(&leveled).send().await?.done()?;
    let humid = room(humid_room)
        .property("humidity", 60)
        .property("level", Property::builder(2).dataset_id(dataset.clone()))
        .build()?;
    broker.entities().create(&humid).send().await?.done()?;

    let identified = sink.wait_for_at_least("id", 2).await?;
    expect_that!(identified, len(eq(2)));
    // Notifications of two Entities arrive in either order.
    let mut of_level_room = Vec::new();
    for received in &identified {
        if received.projected_entities(Lossless::Normalized)?.data().first().or_fail()?.id.as_ref() == Some(&level_room) {
            of_level_room.push(&received.body);
        }
    }
    expect_that!(of_level_room, len(eq(1)));
    expect_that!(*of_level_room.first().or_fail()?, json_count("$.data[0].*", 1));
    for (name, member, value) in [
        ("pick", "humidity", 60),
        ("omit", "humidity", 60),
        ("dataset", "level", 2),
        ("throttled", "humidity", 60),
    ] {
        let notified = sink.wait_for_at_least(name, 1).await?;
        expect_that!(notified, len(eq(1)), "{name}");
        let notification = notified.first().or_fail()?.projected_entities(Lossless::Normalized)?;
        expect_that!(
            notification.data().as_slice(),
            elements_are![has_attribute(member, property().value(value))],
            "{name}"
        );
    }

    let periodic = rooms("periodic")?.time_interval(1).notification(picking("periodic", "id,humidity")?).build()?;
    let bare_periodic = rooms("bare")?.time_interval(1).notification(picking("bare", "humidity")?).build()?;
    let _periodic_cleanup = [subscribed(&broker, &periodic).await?, subscribed(&broker, &bare_periodic).await?];
    expect_that!(&sink.wait_for("periodic", 1).await?.body, json_count("$.data[*]", 2));
    expect_that!(&sink.wait_for("bare", 1).await?.body, json_count("$.data[*]", 1));

    broker.entities().delete(&level_room).send().await?.done()?;
    let deleted = sink.wait_for("deleted", 1).await?;
    expect_that!(&deleted.body, json_exists("$.data[0].deletedAt"));
    expect_that!(&deleted.body, json_absent("$.data[0].level"));
    Ok(())
}
