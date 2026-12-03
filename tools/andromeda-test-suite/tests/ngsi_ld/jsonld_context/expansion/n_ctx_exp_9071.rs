//! Every write operation reads a geometry's type written at type.

use andromeda_test_suite::{
    attribute_matcher::geo_property,
    broker::{self, BrokerClient},
    entity_matcher::has_attribute,
    evolution_matcher::{has_evolution, instance_id_at},
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    problem::answered,
    written_json::json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{
        UncheckedDocument,
        headers::Accept,
        operation::{BatchCreate, BatchMerge, BatchUpdate, BatchUpsert, SystemAttributes},
    },
    model::{
        DateTime,
        Entity,
        EntityFragment,
        EntityId,
        GeoProperty,
        Lossless,
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, Position, Shape},
    },
    query::temporal_query,
};

/// The `location` `GeoProperty` every write carries, its geometry's type written `@type`.
const LOCATION: &str = r#"{"type": "GeoProperty", "value": {"@type": "Point", "coordinates": [1.5, 2.5]}}"#;

/// The instant the seeded `location` is observed at.
const FIRST_OBSERVED_AT: &str = "2024-01-01T00:00:00Z";

/// The instant the temporal writes observe the geometry at.
const SECOND_OBSERVED_AT: &str = "2024-01-02T00:00:00Z";

/// The operations that rewrite `location` of an existing Entity: the name, method, target below the Entity and body,
/// with `{{type}}` and `{{location}}` filled in.
const WRITES: [(&str, Method, &str, &str); 6] = [
    ("Replace Entity", Method::PUT, "", r#"{"type": "{{type}}", "location": {{location}}}"#),
    ("Update Attributes", Method::PATCH, "/attrs", r#"{"location": {{location}}}"#),
    ("Append Attributes", Method::POST, "/attrs", r#"{"location": {{location}}}"#),
    ("Partial Attribute Update", Method::PATCH, "/attrs/location", "{{location}}"),
    ("Replace Attribute", Method::PUT, "/attrs/location", "{{location}}"),
    ("Merge Entity", Method::PATCH, "", r#"{"location": {{location}}}"#),
];

/// The Point `[longitude, latitude]` as a geometry.
fn point(longitude: f64, latitude: f64) -> Result<Geometry> {
    Ok(Geometry::from(Shape::Point(Position::try_new(longitude, latitude)?)))
}

/// Creates the Vehicle `name` with `location` at the origin, observed at the first instant, and answers its id.
async fn seeded(broker: &BrokerClient, namespace: &Namespace, name: &str) -> Result<EntityId> {
    let id = namespace.urn("Vehicle", name)?;
    let vehicle = Entity::builder()
        .id(id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .geo_property(
            "location",
            GeoProperty::builder(point(0.0, 0.0)?).observed_at(FIRST_OBSERVED_AT.parse::<DateTime>()?),
        )
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    Ok(id)
}

/// Checks that Retrieve Entity answers `location` of `id` as the Point `[1.5, 2.5]`.
async fn expect_written_location(broker: &BrokerClient, id: &EntityId, operation: &str) -> Result<()> {
    let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(id).send().await?;
    expect_that!(
        retrieved.body(),
        has_attribute("location", geo_property().geometry(point(1.5, 2.5)?)),
        "{operation}"
    );
    Ok(())
}

/// Checks that the Temporal Evolution of `id` holds an instance of `location` observed at `observed_at` with the
/// Point `[1.5, 2.5]`.
async fn expect_written_instance(broker: &BrokerClient, id: &EntityId, observed_at: &str, operation: &str) -> Result<()> {
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(id)
        .temporal_q(temporal_query::after("2000-01-01T00:00:00Z".parse()?))
        .send()
        .await?;
    expect_that!(
        retrieved.body(),
        has_evolution(
            "location",
            contains(geo_property().geometry(point(1.5, 2.5)?).observed_at(observed_at.parse::<DateTime>()?))
        ),
        "{operation}"
    );
    Ok(())
}

/// Pins: Replace Entity, Update Attributes, Append Attributes, Partial Attribute Update, Replace Attribute, Merge
/// Entity, Batch Entity Creation, Upsert, Update and Merge, Create or Update Temporal Evolution, Add Attributes to a
/// Temporal Evolution and Partial Attribute Instance Update, each writing a geometry's type as `@type` under the Core
/// @context, answer their success status (204, and 201 for the creations), and Retrieve Entity or Retrieve Temporal
/// Evolution answers `location` as the Point written
/// Clause: 4.4, 4.7.1, 5.6.2, 5.6.3, 5.6.4, 5.6.7, 5.6.8, 5.6.9, 5.6.11, 5.6.12, 5.6.14, 5.6.17, 5.6.18, 5.6.19, 5.6.20
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9071_every_write_operation_reads_a_geometrys_type_written_at_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    for (name, method, target, body) in WRITES {
        let id = seeded(&broker, &namespace, &name.replace(' ', "-")).await?;
        let body = body.replace("{{type}}", vehicle_type.as_ref()).replace("{{location}}", LOCATION);
        // A geometry's type is written `type` by the model, so each write is sent as written.
        let request = json_request_to(&broker, method, &format!("entities/{id}{target}"), &body)?;
        expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT), "{name}");
        expect_written_location(&broker, &id, name).await?;
    }
    let location: RawJson = LOCATION.parse()?;

    let created_id = namespace.urn("Vehicle", "batch-create")?;
    let created = Entity::builder().id(created_id.clone()).entity_type(vehicle_type.clone()).build()?;
    let created_document = UncheckedDocument::from_entity(&created, Lossless::Normalized).set_member("location", &location);
    let created_entities = [created];
    let request = broker
        .unchecked(&BatchCreate::builder().entities(&created_entities).build())?
        .documents(&[created_document]);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED), "Batch Entity Creation");
    expect_written_location(&broker, &created_id, "Batch Entity Creation").await?;

    let upserted_id = seeded(&broker, &namespace, "batch-upsert").await?;
    let upserted = Entity::builder().id(upserted_id.clone()).entity_type(vehicle_type.clone()).build()?;
    let upserted_document = UncheckedDocument::from_entity(&upserted, Lossless::Normalized).set_member("location", &location);
    let upserted_entities = [upserted];
    let request = broker
        .unchecked(&BatchUpsert::builder().entities(&upserted_entities).build())?
        .documents(&[upserted_document]);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT), "Batch Entity Upsert");
    expect_written_location(&broker, &upserted_id, "Batch Entity Upsert").await?;

    let updated_id = seeded(&broker, &namespace, "batch-update").await?;
    let updated = EntityFragment::for_entity(updated_id.clone(), vehicle_type.clone()).build()?;
    let updated_document = UncheckedDocument::try_from(updated.render(Lossless::Normalized))?.set_member("location", &location);
    let updated_fragments = [updated];
    let request = broker
        .unchecked(&BatchUpdate::builder().fragments(&updated_fragments).build())?
        .documents(&[updated_document]);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT), "Batch Entity Update");
    expect_written_location(&broker, &updated_id, "Batch Entity Update").await?;

    let merged_id = seeded(&broker, &namespace, "batch-merge").await?;
    let merged = EntityFragment::for_entity(merged_id.clone(), vehicle_type.clone()).build()?;
    let merged_document = UncheckedDocument::try_from(merged.render(Lossless::Normalized))?.set_member("location", &location);
    let merged_fragments = [merged];
    let request = broker
        .unchecked(&BatchMerge::builder().fragments(&merged_fragments).build())?
        .documents(&[merged_document]);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT), "Batch Entity Merge");
    expect_written_location(&broker, &merged_id, "Batch Entity Merge").await?;

    let temporal_id = namespace.urn("Vehicle", "temporal-create")?;
    let instance = format!(r#"{{"type": "GeoProperty", "value": {{"@type": "Point", "coordinates": [1.5, 2.5]}}, "observedAt": "{FIRST_OBSERVED_AT}"}}"#);
    let request = json_request_to(
        &broker,
        Method::POST,
        "temporal/entities",
        &format!(r#"{{"id": "{temporal_id}", "type": "{vehicle_type}", "location": [{instance}]}}"#),
    )?;
    expect_that!(
        &broker.send_unchecked(request).await,
        answered(StatusCode::CREATED),
        "Create or Update Temporal Evolution"
    );
    expect_written_instance(&broker, &temporal_id, FIRST_OBSERVED_AT, "Create or Update Temporal Evolution").await?;

    let added_id = seeded(&broker, &namespace, "temporal-add").await?;
    let instance = format!(r#"{{"type": "GeoProperty", "value": {{"@type": "Point", "coordinates": [1.5, 2.5]}}, "observedAt": "{SECOND_OBSERVED_AT}"}}"#);
    let request = json_request_to(
        &broker,
        Method::POST,
        &format!("temporal/entities/{added_id}/attrs"),
        &format!(r#"{{"location": [{instance}]}}"#),
    )?;
    expect_that!(
        &broker.send_unchecked(request).await,
        answered(StatusCode::NO_CONTENT),
        "Add Attributes to Temporal Evolution"
    );
    expect_written_instance(&broker, &added_id, SECOND_OBSERVED_AT, "Add Attributes to Temporal Evolution").await?;

    let modified_id = seeded(&broker, &namespace, "temporal-modify").await?;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&modified_id)
        .temporal_q(temporal_query::after("2000-01-01T00:00:00Z".parse()?))
        .system_attributes(SystemAttributes::Include)
        .send()
        .await?;
    let instance_id = instance_id_at(retrieved.body(), &"location".parse()?, 0)?;
    expect_that!(retrieved.body(), has_evolution("location", nth(0, geo_property().geometry(point(0.0, 0.0)?))));
    let instance = format!(r#"{{"type": "GeoProperty", "value": {{"@type": "Point", "coordinates": [1.5, 2.5]}}, "observedAt": "{FIRST_OBSERVED_AT}"}}"#);
    let request = json_request_to(
        &broker,
        Method::PATCH,
        &format!("temporal/entities/{modified_id}/attrs/location/{instance_id}"),
        &format!(r#"{{"location": [{instance}]}}"#),
    )?;
    expect_that!(
        &broker.send_unchecked(request).await,
        answered(StatusCode::NO_CONTENT),
        "Partial Attribute Instance Update"
    );
    expect_written_instance(&broker, &modified_id, FIRST_OBSERVED_AT, "Partial Attribute Instance Update").await?;
    Ok(())
}
