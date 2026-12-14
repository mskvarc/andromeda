//! Every temporal write records a geometry written as a JSON string as its object with its members.

use andromeda_test_suite::{
    body_json::json_equals,
    broker::{self, BrokerClient},
    core_context::under_inline_context,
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
use sonic_rs::{JsonValueMutTrait, Value, json};

/// The instant the instances are observed at, inside the window every read asks for.
const OBSERVED: &str = "2022-08-09T18:25:02Z";

/// A later instant, inside the same window.
const LATER: &str = "2022-08-09T18:26:02Z";

/// The body @context defining `v` as an alias of `hasValue` typed `@id`: a `GeoProperty` instance writing its value
/// under `v` redefines a core term, so the typed walk hands the instance to the JSON-LD processor as written.
const REDEFINED_VALUE: &str = r#"{"v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "@id"}}"#;

/// The member writing `instances`, each a `GeoProperty` value written under the member `key` and the instant it is
/// observed at.
fn instances_member(key: &str, instances: &[(Value, &str)]) -> Result<RawJson> {
    let written = instances
        .iter()
        .map(|(value, observed)| {
            let mut instance = json!({"type": "GeoProperty", "observedAt": observed});
            instance.as_object_mut().or_fail()?.insert(key, value.clone());
            Ok(instance)
        })
        .collect::<Result<Vec<Value>>>()?;
    Ok(json!(written).to_string().parse::<RawJson>()?)
}

/// Pins: Create or Update Temporal Evolution writing a `GeoProperty` with two instances as clause 4.7.2 strings, a
/// Polygon carrying a `bbox`, foreign members and an `id`, and a Point, answers 201; Add Attributes writing a new
/// `GeoProperty` instance as the Polygon's string answers 204; Modify Attribute instance replacing an instance by the
/// Polygon's string answers 204; and Retrieve and Query Temporal Evolution, the query by GET and by POST, in the
/// normalized and `temporalValues` representations answer every such instance as the geometry object written, members
/// and `id` included; the same holds when every write carries a body @context defining `v` as an alias of `hasValue`
/// typed `@id` and each string instance writes its value under `v`, which hands the instance to the JSON-LD processor
/// Clause: 4.5.7, 4.5.9, 4.7.2, 5.5.7, 5.6.11, 5.6.12, 5.6.14, 6.24.3.1, JSON-LD 1.1 section 4.2.2
#[gtest]
#[tokio::test]
async fn n_tmp_ups_9095_every_temporal_write_records_a_geometry_written_as_a_json_string_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let redefined = under_inline_context(&broker, REDEFINED_VALUE)?;
    for (index, (writer, key)) in [(&broker, "value"), (&redefined, "v")].into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        expect_each_write_recorded(&broker, writer, &namespace, &probe, key).await?;
    }
    Ok(())
}

/// Writes `probe` through `writer` with every temporal write, each string instance under the member `key`, and records
/// a failure for each answer of `reader`, under the Core @context, that does not hold the geometry objects written.
async fn expect_each_write_recorded(reader: &BrokerClient, writer: &BrokerClient, namespace: &Namespace, probe: &Probe, key: &str) -> Result<()> {
    let footprint = namespace.suffixed("footprint");
    let outline = namespace.suffixed("outline");
    let marker = namespace.suffixed("marker");
    let polygon = gate(namespace)?;
    let point = json!({"type": "Point", "coordinates": [1.5, 2.5]});
    let evolution = TemporalEntity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
    let document = UncheckedDocument::try_from(evolution.render(Lossless::Normalized))?
        .set_member(
            &footprint,
            &instances_member(key, &[(json!(polygon.to_string()), OBSERVED), (json!(point.to_string()), LATER)])?,
        )
        .set_member(&marker, &instances_member("value", &[(point.clone(), OBSERVED)])?);
    let request = writer
        .unchecked(&CreateOrUpdateTemporalEvolution::builder().entity(&evolution).build())?
        .document(&document);
    expect_that!(
        &writer.send_unchecked(request).await,
        answered(StatusCode::CREATED),
        "Create or Update Temporal Evolution, {key}"
    );
    let added = UncheckedDocument::try_from(evolution.attributes.render(Lossless::Normalized))?
        .set_member(&outline, &instances_member(key, &[(json!(polygon.to_string()), OBSERVED)])?);
    let request_2 = writer
        .unchecked(&AddTemporalAttributes::builder().id(&probe.id).attributes(&evolution.attributes).build())?
        .document(&added);
    expect_that!(
        &writer.send_unchecked(request_2).await,
        answered(StatusCode::NO_CONTENT),
        "Add Attributes, {key}"
    );
    let marker_name = marker.parse::<AttributeName>()?;
    let json_reader = reader.with_accept(Accept::new(NgsiLdMediaType::Json));
    let instance_id = instance_id_at(json_reader.temporal().retrieve(&probe.id).send().await?.body(), &marker_name, 0)?;
    let modified = UncheckedDocument::try_from(evolution.render(Lossless::Normalized))?
        .set_member(&marker, &instances_member(key, &[(json!(polygon.to_string()), OBSERVED)])?);
    let placeholder = Attribute::from(GeoProperty::builder(Shape::Point(Position::try_new(2.35, 48.85)?)).build()?);
    let request_3 = writer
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
        &writer.send_unchecked(request_3).await,
        answered(StatusCode::NO_CONTENT),
        "Modify Attribute instance, {key}"
    );
    for (call, root) in [(Call::Retrieve, "$"), (Call::Query, "$[0]"), (Call::QueryPosted, "$[0]")] {
        let normalized = read(
            reader,
            probe,
            Reading {
                call,
                form: Form::EvolutionNormalized,
            },
        )
        .await?;
        let polygon_instance = format!("{root}.{footprint}[?(@.value.type == 'Polygon')].value");
        expect_that!(normalized, json_equals(&polygon_instance, &polygon), "{key}, {call:?}");
        expect_that!(
            normalized,
            json_equals(&format!("{root}.{footprint}[?(@.value.type == 'Point')].value"), &point),
            "{key}, {call:?}"
        );
        expect_that!(normalized, json_equals(&format!("{root}.{outline}[0].value"), &polygon), "{key}, {call:?}");
        expect_that!(normalized, json_equals(&format!("{root}.{marker}[0].value"), &polygon), "{key}, {call:?}");
        let values = read(
            reader,
            probe,
            Reading {
                call,
                form: Form::EvolutionValues,
            },
        )
        .await?;
        expect_that!(
            values,
            json_equals(&format!("{root}.{footprint}.values[?(@[0].type == 'Polygon')][0]"), &polygon),
            "{key}, {call:?}"
        );
        expect_that!(values, json_equals(&format!("{root}.{outline}.values[0][0]"), &polygon), "{key}, {call:?}");
    }
    Ok(())
}
