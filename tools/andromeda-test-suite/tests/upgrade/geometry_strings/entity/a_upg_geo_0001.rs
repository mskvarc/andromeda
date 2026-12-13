//! The geometry strings the release stored read back as their objects once the hub is upgraded.

use andromeda_test_suite::{
    body_json::json_equals,
    broker::{self, BrokerClient},
    broker_process::BrokerProcess,
    broker_role::BrokerRole,
    geometry_strings::{Written, create_with_geometry, gate},
    identity_matcher::has_id,
    json_literal_probes::Probe,
    json_literal_reads::{Call, Form, Reading, read},
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        UncheckedDocument,
        headers::Accept,
        operation::{CreateEntity, RetrieveEntity, SystemAttributes},
    },
    model::{
        AttributeName,
        Entity,
        EntityId,
        Lossless,
        NgsiLdMediaType,
        RawJson,
        geometry::{Position, Shape},
    },
    query::{geoquery, type_selection},
    subscription::{Endpoint, NotificationParams, Subscription},
};
use sonic_rs::{JsonValueTrait, Value, json};

/// The read of one Entity in the normalized representation.
const NORMALIZED: Reading = Reading {
    call: Call::Retrieve,
    form: Form::Normalized,
};

/// The member `attribute` of the Entity `id` as `client` answers it in the normalized representation with its system
/// attributes, read as received.
async fn member_with_system_attributes(client: &BrokerClient, id: &EntityId, attribute: &str) -> Result<Value> {
    let request = client.unchecked(
        &RetrieveEntity::builder()
            .id(id)
            .format(Lossless::Normalized)
            .system_attributes(SystemAttributes::Include)
            .build(),
    )?;
    let body: Value = sonic_rs::from_slice(&client.send_unchecked(request).await?.into_body())?;
    Ok(body.get(attribute).cloned().unwrap_or_default())
}

/// The value the temporal evolution of `probe` holds for the first instance of `attribute`, read as received.
async fn first_instance(client: &BrokerClient, probe: &Probe, attribute: &str) -> Result<Value> {
    let body: Value = sonic_rs::from_slice(
        &read(
            client,
            probe,
            Reading {
                call: Call::Retrieve,
                form: Form::EvolutionNormalized,
            },
        )
        .await?,
    )?;
    Ok(body
        .get(attribute)
        .and_then(|instances| instances.get(0))
        .and_then(|instance| instance.get("value"))
        .cloned()
        .unwrap_or_default())
}

/// Pins: on the release, Entities whose `GeoProperty` values are written as clause 4.7.2 strings, a Polygon with a
/// valid `bbox`, a string `id` and foreign members, a Point with a `bbox` and the `id` 7, a default `location`, a
/// `location` with a `datasetId`, a sub-attribute and the `LineString` from `[-30,60]` to `[30,60]`, each observed, are
/// created and notified to a Subscription; once the hub runs the working tree, each reads back as its geometry object
/// with the `bbox` kept, the string `id` kept, the `id` 7 and every other foreign member left out, each is selected by
/// `intersects`, the `LineString` by `near;maxDistance==1000` at `[0,63.434]`, beside the apex its great-circle arc
/// reaches at 63.4349 north and north of its vertices' box, the temporal evolution and `modifiedAt` read as before the
/// upgrade, and the upgrade sends no notification
/// Clause: 4.7.2, 4.8, 4.10, 5.8.1
/// Recorded: every release stored such a value as its text; the upgrade rewrites each into the geometry it encodes,
/// keeping its `bbox` and a string `id`, as the temporal evolution never kept another member
#[gtest]
#[tokio::test]
async fn a_upg_geo_0001_the_geometry_strings_the_release_stored_read_back_as_their_objects() -> Result<()> {
    let namespace = Namespace::fresh();
    let hub = broker::client(BrokerRole::GeometryHub)?;
    let sink = NotificationSink::start().await?;
    let footprint = namespace.suffixed("footprint");
    let route = namespace.suffixed("route");
    let probes = (0..4).map(|index| Probe::numbered(&namespace, index)).collect::<Result<Vec<_>, _>>()?;
    let subscription = Subscription::builder()
        .id(namespace.subscription_id(1)?)
        .entities(probes.iter().map(|probe| probe.entity_type.as_str()))
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    hub.subscriptions().create(&subscription).send().await?;
    let polygon = gate(&namespace)?;
    let kept_polygon = json!({
        "type": "Polygon",
        "coordinates": polygon["coordinates"],
        "bbox": polygon["bbox"],
        "id": polygon["id"]
    });
    let point = json!({"type": "Point", "coordinates": [1.5, 2.5], "bbox": [1.5, 2.5, 1.5, 2.5], "id": 7});
    let kept_point = json!({"type": "Point", "coordinates": [1.5, 2.5], "bbox": [1.5, 2.5, 1.5, 2.5]});
    let line = json!({"type": "LineString", "coordinates": [[-30, 60], [30, 60]]});
    let dataset = namespace.urn_text("Dataset", "a");
    let default_location = json!({"type": "Point", "coordinates": [10, 10]});
    let dataset_location = json!({"type": "Point", "coordinates": [20, 20]});
    create_with_geometry(&hub, &probes[0], &footprint, &polygon, Written::Text).await?;
    create_with_geometry(&hub, &probes[1], &footprint, &point, Written::Text).await?;
    create_with_geometry(&hub, &probes[3], &route, &line, Written::Text).await?;
    let raw = |member: Value| member.to_string().parse::<RawJson>();
    let located = Entity::builder().id(probes[2].id.clone()).entity_type(probes[2].entity_type.clone()).build()?;
    let document = UncheckedDocument::from_entity(&located, Lossless::Normalized)
        .set_member(
            "location",
            &raw(json!([
                {"type": "GeoProperty", "value": default_location.to_string()},
                {"type": "GeoProperty", "value": dataset_location.to_string(), "datasetId": dataset}
            ]))?,
        )
        .set_member(
            "site",
            &raw(json!({"type": "Property", "value": "gate", "outline": {"type": "GeoProperty", "value": polygon.to_string()}}))?,
        );
    let request = hub.unchecked(&CreateEntity::builder().entity(&located).build())?.document(&document);
    expect_that!(
        &hub.send_unchecked(request).await,
        answered(StatusCode::CREATED),
        "Create Entity of the locations"
    );
    sink.wait_for_at_least(1, probes.len()).await?;
    let notified = sink.received(1).await?.len();
    let modified = member_with_system_attributes(&hub, &probes[0].id, &footprint).await?.get("modifiedAt").cloned();
    let recorded = first_instance(&hub, &probes[0], &footprint).await?;

    BrokerProcess::of(BrokerRole::GeometryHub)?.upgrade().await?;
    expect_that!(
        read(&hub, &probes[0], NORMALIZED).await?,
        json_equals(&format!("$.{footprint}.value"), &kept_polygon)
    );
    expect_that!(
        read(&hub, &probes[1], NORMALIZED).await?,
        json_equals(&format!("$.{footprint}.value"), &kept_point)
    );
    expect_that!(read(&hub, &probes[3], NORMALIZED).await?, json_equals(&format!("$.{route}.value"), &line));
    let locations = read(&hub, &probes[2], NORMALIZED).await?;
    expect_that!(
        locations,
        json_equals(&format!("$.location[?(@.datasetId == '{dataset}')].value"), &dataset_location)
    );
    expect_that!(locations, json_equals("$.location[?(@.value.coordinates[0] == 10)].value", &default_location));
    expect_that!(locations, json_equals("$.site.outline.value", &kept_polygon));
    let json_reader = hub.with_accept(Accept::new(NgsiLdMediaType::Json));
    let point_at = |longitude: f64, latitude: f64| -> Result<Shape> { Ok(Shape::Point(Position::try_new(longitude, latitude)?)) };
    let footprint_name = footprint.parse::<AttributeName>()?;
    let selections = [
        (&probes[0], geoquery::intersects(point_at(13.4, 52.5)?).geoproperty(footprint_name.clone())),
        (&probes[1], geoquery::intersects(point_at(1.5, 2.5)?).geoproperty(footprint_name)),
        (&probes[2], geoquery::intersects(point_at(10.0, 10.0)?)),
        (&probes[2], geoquery::intersects(point_at(20.0, 20.0)?)),
        (
            &probes[3],
            geoquery::near_max(1000, point_at(0.0, 63.434)?).geoproperty(route.parse::<AttributeName>()?),
        ),
    ];
    for (probe, query) in selections {
        let page = json_reader
            .entities()
            .query()
            .entity_type(type_selection::entity_type(&probe.entity_type).build()?)
            .geo_q(query)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(1)), "{}", probe.id);
        expect_that!(page.items(), contains(has_id(&probe.id)), "{}", probe.id);
    }
    let upgraded = member_with_system_attributes(&hub, &probes[0].id, &footprint).await?;
    expect_that!(upgraded.get("modifiedAt").cloned(), eq(&modified));
    expect_that!(first_instance(&hub, &probes[0], &footprint).await?, eq(&recorded));
    expect_that!(sink.received(1).await?.len(), eq(notified));
    hub.subscriptions().delete(&namespace.subscription_id(1)?).send().await?;
    Ok(())
}
