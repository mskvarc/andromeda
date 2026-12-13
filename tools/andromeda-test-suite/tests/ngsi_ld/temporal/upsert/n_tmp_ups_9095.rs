//! Every temporal write records a geometry written as a JSON string as its object with its members.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    evolution_matcher::instance_id_at,
    geometry_strings::gate,
    json_literal_probes::Probe,
    json_literal_reads::{Call, Form, Reading, read},
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        UncheckedDocument,
        headers::Accept,
        operation::{AddTemporalAttributes, CreateOrUpdateTemporalEvolution, ModifyAttributeInstance},
    },
    model::{
        Attribute,
        AttributeName,
        GeoProperty,
        Lossless,
        NgsiLdMediaType,
        RawJson,
        evolution::TemporalEntity,
        geometry::{Position, Shape},
    },
};
use sonic_rs::{Value, json};

/// The instant the instances are observed at, inside the window every read asks for.
const OBSERVED: &str = "2022-08-09T18:25:02Z";

/// A later instant, inside the same window.
const LATER: &str = "2022-08-09T18:26:02Z";

/// The member writing `instances`, each a `GeoProperty` value as written and the instant it is observed at.
fn instances_member(instances: &[(Value, &str)]) -> Result<RawJson> {
    let written: Vec<Value> = instances
        .iter()
        .map(|(value, observed)| json!({"type": "GeoProperty", "value": value, "observedAt": observed}))
        .collect();
    Ok(json!(written).to_string().parse::<RawJson>()?)
}

/// Pins: Create or Update Temporal Evolution writing a `GeoProperty` with two instances as clause 4.7.2 strings, a
/// Polygon carrying a `bbox`, foreign members and an `id`, and a Point, answers 201; Add Attributes writing a new
/// `GeoProperty` instance as the Polygon's string answers 204; Modify Attribute instance replacing an instance by the
/// Polygon's string answers 204; and Retrieve and Query Temporal Evolution in the normalized and `temporalValues`
/// representations answer every such instance as the geometry object written, members and `id` included
/// Clause: 4.5.7, 4.5.9, 4.7.2, 5.6.11, 5.6.12, 5.6.14
#[gtest]
#[tokio::test]
async fn n_tmp_ups_9095_every_temporal_write_records_a_geometry_written_as_a_json_string_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    let footprint = namespace.suffixed("footprint");
    let outline = namespace.suffixed("outline");
    let marker = namespace.suffixed("marker");
    let polygon = gate(&namespace)?;
    let point = json!({"type": "Point", "coordinates": [1.5, 2.5]});
    let evolution = TemporalEntity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
    let document = UncheckedDocument::try_from(evolution.render(Lossless::Normalized))?
        .set_member(
            &footprint,
            &instances_member(&[(json!(polygon.to_string()), OBSERVED), (json!(point.to_string()), LATER)])?,
        )
        .set_member(&marker, &instances_member(&[(point.clone(), OBSERVED)])?);
    let request = broker
        .unchecked(&CreateOrUpdateTemporalEvolution::builder().entity(&evolution).build())?
        .document(&document);
    expect_that!(
        &broker.send_unchecked(request).await,
        answered(StatusCode::CREATED),
        "Create or Update Temporal Evolution"
    );
    let added = UncheckedDocument::try_from(evolution.attributes.render(Lossless::Normalized))?
        .set_member(&outline, &instances_member(&[(json!(polygon.to_string()), OBSERVED)])?);
    let request_2 = broker
        .unchecked(&AddTemporalAttributes::builder().id(&probe.id).attributes(&evolution.attributes).build())?
        .document(&added);
    expect_that!(&broker.send_unchecked(request_2).await, answered(StatusCode::NO_CONTENT), "Add Attributes");
    let marker_name = marker.parse::<AttributeName>()?;
    let json_reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let instance_id = instance_id_at(json_reader.temporal().retrieve(&probe.id).send().await?.body(), &marker_name, 0)?;
    let modified =
        UncheckedDocument::try_from(evolution.render(Lossless::Normalized))?.set_member(&marker, &instances_member(&[(json!(polygon.to_string()), OBSERVED)])?);
    let placeholder = Attribute::from(GeoProperty::builder(Shape::Point(Position::try_new(2.35, 48.85)?)).build()?);
    let request_3 = broker
        .unchecked(
            &ModifyAttributeInstance::builder()
                .id(&probe.id)
                .name(&marker_name)
                .instance_id(&instance_id)
                .instance(&placeholder)
                .build(),
        )?
        .document(&modified);
    expect_that!(
        &broker.send_unchecked(request_3).await,
        answered(StatusCode::NO_CONTENT),
        "Modify Attribute instance"
    );
    for (call, root) in [(Call::Retrieve, "$"), (Call::Query, "$[0]")] {
        let normalized = read(
            &broker,
            &probe,
            Reading {
                call,
                form: Form::EvolutionNormalized,
            },
        )
        .await?;
        let polygon_instance = format!("{root}.{footprint}[?(@.value.type == 'Polygon')].value");
        expect_that!(normalized, json_equals(&polygon_instance, &polygon), "{call:?}");
        expect_that!(
            normalized,
            json_equals(&format!("{root}.{footprint}[?(@.value.type == 'Point')].value"), &point),
            "{call:?}"
        );
        expect_that!(normalized, json_equals(&format!("{root}.{outline}[0].value"), &polygon), "{call:?}");
        expect_that!(normalized, json_equals(&format!("{root}.{marker}[0].value"), &polygon), "{call:?}");
        let values = read(
            &broker,
            &probe,
            Reading {
                call,
                form: Form::EvolutionValues,
            },
        )
        .await?;
        expect_that!(
            values,
            json_equals(&format!("{root}.{footprint}.values[?(@[0].type == 'Polygon')][0]"), &polygon),
            "{call:?}"
        );
        expect_that!(values, json_equals(&format!("{root}.{outline}.values[0][0]"), &polygon), "{call:?}");
    }
    Ok(())
}
