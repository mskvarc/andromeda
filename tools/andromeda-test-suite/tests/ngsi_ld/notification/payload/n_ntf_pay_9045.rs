//! A geometry written as a JSON string is notified as its object in every format.

use andromeda_test_suite::{
    body_json::{json_equals, json_exists},
    broker,
    geometry_strings::{Written, create_with_geometry, gate, geo_member},
    json_literal_probes::Probe,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
};
use googletest::{matcher::MatcherResult, prelude::*};
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::UpdateAttributes},
    model::{
        AttributeName,
        EntityFragment,
        NgsiLdMediaType,
        Representation,
        geometry::{Position, Shape},
    },
    query::geoquery,
    subscription::{ChangeReporting, Endpoint, NotificationParams, Subscription},
};
use sonic_rs::json;

/// Pins: Subscriptions to an Entity type, notified in the normalized, concise and simplified formats, to an endpoint
/// accepting `application/geo+json`, with `showChanges`, and with a `geoQ` on the `GeoProperty` inside and outside its
/// geometry; creating an Entity whose `GeoProperty` holds a Polygon with a `bbox`, foreign members and an `id` written
/// as its clause 4.7.2 string notifies that Polygon as the object in every format and to the `geoQ` inside it, and
/// nothing to the `geoQ` outside it; and updating it to a Point written as its string notifies `value` as the Point
/// object and `previousValue` as the Polygon object
/// Clause: 4.7.2, 4.5.0, 5.8.1, 5.8.6, 4.10
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9045_a_geometry_written_as_a_json_string_is_notified_as_its_object_in_every_format() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let probe = Probe::numbered(&namespace, 0)?;
    let footprint = namespace.suffixed("footprint");
    let footprint_name = footprint.parse::<AttributeName>()?;
    let polygon = gate(&namespace)?;
    let point = json!({"type": "Point", "coordinates": [1.5, 2.5]});
    let inside = geoquery::intersects(Shape::Point(Position::try_new(13.4, 52.5)?))
        .geoproperty(footprint_name.clone())
        .build()?;
    let outside = geoquery::intersects(Shape::Point(Position::try_new(0.0, 0.0)?))
        .geoproperty(footprint_name)
        .build()?;
    let mut subscriptions = Vec::new();
    for (endpoint, format, accept, changes, geo_q) in [
        (
            "normalized",
            Representation::Normalized,
            NgsiLdMediaType::Json,
            ChangeReporting::default(),
            None,
        ),
        ("concise", Representation::Concise, NgsiLdMediaType::Json, ChangeReporting::default(), None),
        (
            "simplified",
            Representation::Simplified,
            NgsiLdMediaType::Json,
            ChangeReporting::default(),
            None,
        ),
        ("geo", Representation::Normalized, NgsiLdMediaType::GeoJson, ChangeReporting::default(), None),
        (
            "changes",
            Representation::Normalized,
            NgsiLdMediaType::Json,
            ChangeReporting::WithPrevious,
            None,
        ),
        (
            "inside",
            Representation::Normalized,
            NgsiLdMediaType::Json,
            ChangeReporting::default(),
            Some(inside),
        ),
        (
            "outside",
            Representation::Normalized,
            NgsiLdMediaType::Json,
            ChangeReporting::default(),
            Some(outside),
        ),
    ] {
        let id = namespace.subscription_id(endpoint)?;
        let subscription = Subscription::builder()
            .id(id.clone())
            .entities([probe.entity_type.as_str()])
            .maybe_geo_q(geo_q)
            .notification(
                NotificationParams::builder(Endpoint::builder(sink.endpoint(endpoint)?).accept(accept).build()?)
                    .format(format)
                    .show_changes(changes)
                    .build()?,
            )
            .build()?;
        broker.subscriptions().create(&subscription).send().await?;
        subscriptions.push(id);
    }
    create_with_geometry(&broker, &probe, &footprint, &polygon, Written::Text).await?;
    // The answer is read as received: the typed model reads a string as the geometry it encodes.
    for (endpoint, path) in [
        ("normalized", format!("$.data[0].{footprint}.value")),
        ("concise", format!("$.data[0].{footprint}.value")),
        ("simplified", format!("$.data[0].{footprint}")),
        ("geo", format!("$.data.features[0].properties.{footprint}.value")),
        ("inside", format!("$.data[0].{footprint}.value")),
    ] {
        let notifications = sink.wait_for_at_least(endpoint, 1).await?;
        let body = &notifications.first().or_fail()?.body;
        expect_that!(body, json_equals(&path, &polygon), "{endpoint}");
    }
    let fragment = EntityFragment::builder().build()?;
    let update = broker
        .unchecked(&UpdateAttributes::builder().id(&probe.id).fragment(&fragment).build())?
        .document(&UncheckedDocument::empty().set_member(&footprint, &geo_member(&point, Written::Text)?));
    expect_that!(&broker.send_unchecked(update).await, answered(StatusCode::NO_CONTENT), "Update Attributes");
    let changes = sink.wait_for_at_least("changes", 2).await?;
    let previous_path = format!("$.data[0].{footprint}.previousValue");
    let updated = changes
        .iter()
        .find(|notification| matches!(json_exists(&previous_path).matches(&&notification.body), MatcherResult::Match));
    let updated_body = &updated.or_fail()?.body;
    expect_that!(updated_body, json_equals(&previous_path, &polygon));
    expect_that!(updated_body, json_equals(&format!("$.data[0].{footprint}.value"), &point));
    expect_that!(sink.received("outside").await?, is_empty());
    for id in &subscriptions {
        broker.subscriptions().delete(id).send().await?;
    }
    Ok(())
}
