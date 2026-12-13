//! Every instance and every sub-attribute written as a geometry string reads back as its object.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    geometry_strings::gate,
    json_literal_probes::Probe,
    json_literal_reads::{Call, Form, Reading, read},
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::CreateEntity},
    model::{Entity, Lossless, RawJson},
};
use sonic_rs::json;

/// Pins: Create Entity with a `location` holding a default instance and an instance with a `datasetId`, each a Point
/// written as its clause 4.7.2 string, and a Property `site` with a `GeoProperty` sub-attribute `outline` holding a
/// Polygon with a `bbox`, foreign members and an `id` written as its string, answers 201, and Retrieve Entity and Query
/// Entities in the normalized representation answer each geometry as its object, the sub-attribute's members and `id`
/// included
/// Clause: 4.5.5, 4.7.2, 5.2.7
#[gtest]
#[tokio::test]
async fn n_ent_cre_9078_every_instance_and_sub_attribute_written_as_a_geometry_string_reads_back_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    let dataset = namespace.urn_text("Dataset", "a");
    let default_point = json!({"type": "Point", "coordinates": [1.5, 2.5]});
    let dataset_point = json!({"type": "Point", "coordinates": [3.5, 4.5]});
    let outline = gate(&namespace)?;
    let raw = |member: sonic_rs::Value| member.to_string().parse::<RawJson>();
    let location = raw(json!([
        {"type": "GeoProperty", "value": default_point.to_string()},
        {"type": "GeoProperty", "value": dataset_point.to_string(), "datasetId": dataset}
    ]))?;
    let site = raw(json!({"type": "Property", "value": "north gate", "outline": {"type": "GeoProperty", "value": outline.to_string()}}))?;
    let entity = Entity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
    let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized)
        .set_member("location", &location)
        .set_member("site", &site);
    let request = broker.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    for (call, root) in [(Call::Retrieve, "$"), (Call::Query, "$[0]")] {
        let body = read(&broker, &probe, Reading { call, form: Form::Normalized }).await?;
        expect_that!(
            body,
            json_equals(&format!("{root}.location[?(@.datasetId == '{dataset}')].value"), &dataset_point),
            "{call:?}"
        );
        expect_that!(
            body,
            json_equals(&format!("{root}.location[?(@.value.coordinates[0] == 1.5)].value"), &default_point),
            "{call:?}"
        );
        expect_that!(body, json_equals(&format!("{root}.site.outline.value"), &outline), "{call:?}");
    }
    Ok(())
}
