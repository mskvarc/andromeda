//! An Entity of both types of a type expression is notified once per change.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    notification_sink::NotificationSink,
    nth::nth,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Attribute,
        AttributeName,
        Entity,
        Lossless,
        NgsiLdMediaType,
        Property,
        geometry::{Position, Shape},
    },
    query::{EntitySelector, SelectorType, geoquery, type_selection},
    subscription::{Endpoint, NotificationParams, Subscription},
};
use std::time::Duration;

/// How long the endpoint is watched for a notification beyond the two owed.
const QUIET_WINDOW: Duration = Duration::from_secs(3);

/// Pins: a Subscription on `A|B` with `geoQ` near;maxDistance==200 around (13.4, 52.52) is notified of the creation
/// of an Entity typed both A and B at (13.4, 52.52) and then of the update of its `name`, once each: the second
/// notification it receives carries the updated `name`, and no third one follows
/// Clause: 4.10, 4.17, 5.8.6
///
/// Notifications of one Subscription arrive in order, so a second notification of the creation would arrive before
/// the one of the update.
#[gtest]
#[tokio::test]
async fn n_ntf_trg_9047_an_entity_of_both_types_of_a_type_expression_is_notified_once_per_change() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let first_type = namespace.entity_type("A")?;
    let second_type = namespace.entity_type("B")?;
    let entity_id = namespace.urn("AB", 1)?;
    let subscription_id = namespace.subscription_id(1)?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([EntitySelector::new(SelectorType::Selection(
            type_selection::entity_type(&first_type).or(&second_type).build()?,
        ))])
        .geo_q(geoquery::near_max(200, Shape::Point(Position::try_new(13.4, 52.52)?)).build()?)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let entity = Entity::builder()
        .id(entity_id.clone())
        .entity_type(vec![first_type, second_type])
        .property("name", "created")
        .geo_property("location", Shape::Point(Position::try_new(13.4, 52.52)?))
        .build()?;
    broker.entities().create(&entity).send().await?.done()?;
    let patch = Attribute::from(Property::builder("updated").build()?).into_patch();
    broker
        .entities()
        .update_attribute(&entity_id, &"name".parse::<AttributeName>()?, patch)
        .send()
        .await?
        .done()?;
    let notifications = sink.wait_for_at_least(1, 2).await?;
    let first = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(first.data().as_slice(), nth(0, has_attribute("name", property().value("created"))));
    let second = notifications.get(1).or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(second.data().as_slice(), nth(0, has_attribute("name", property().value("updated"))));
    expect_that!(sink.count_after(1, QUIET_WINDOW).await?, eq(2));
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
