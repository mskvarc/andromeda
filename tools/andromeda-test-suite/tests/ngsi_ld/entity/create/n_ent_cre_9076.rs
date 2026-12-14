//! A geometry written as a JSON string reads back as the geometry object it encodes in every representation.

use andromeda_test_suite::{
    broker,
    geometry_matcher::geometry,
    geometry_members::{bbox, foreign_member},
    geometry_strings::{Written, create_with_geometry, expect_geometry_everywhere, gate},
    json_literal_probes::Probe,
    namespace::Namespace,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeName, NgsiLdMediaType},
};
use sonic_rs::json;

/// Pins: three Entities whose `GeoProperty` holds a Polygon with a `bbox`, a string, an object and an array foreign
/// member and an `id`, written as the object, as its clause 4.7.2 string and as that string in a value object, each
/// observed, answer 201; Retrieve Entity and Query Entities in the normalized, concise and simplified representations,
/// and Retrieve and Query Temporal Evolution in the normalized and `temporalValues` ones, each query by GET and by
/// POST, answer the value of each as the object written, members and `id` included and never as a string; and
/// Retrieve Entity and Query Entities by GET and by POST in the `GeoJSON` representation, naming the `GeoProperty` as
/// `geometryProperty` and holding the normalized, concise or simplified Entity, answer it as the Feature's `geometry`
/// and as the `GeoProperty` among its `properties`, members and `id` included
/// Clause: 4.7.1, 4.7.2, 4.5.7, 4.5.16, 4.5.17, Table 5.2.7-1, 6.23.3.1, 6.24.3.1
#[gtest]
#[tokio::test]
async fn n_ent_cre_9076_a_geometry_written_as_a_json_string_reads_back_as_its_object_in_every_representation() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let footprint = namespace.suffixed("footprint");
    let written_gate = gate(&namespace)?;
    let geo_json = broker.with_accept(Accept::new(NgsiLdMediaType::GeoJson));
    for (index, written) in [Written::Object, Written::Text, Written::ValueObject].into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        create_with_geometry(&broker, &probe, &footprint, &written_gate, written).await?;
        expect_geometry_everywhere(&broker, &probe, &footprint, &written_gate, &format!("{written:?}")).await?;
        let feature = geo_json
            .entities()
            .retrieve_geo_json(&probe.id)
            .geometry_property(&footprint.parse::<AttributeName>()?)
            .send()
            .await?;
        let area = feature.body().geometry.as_ref();
        expect_that!(area, some(geometry().of_type("Polygon").length([0], 5)), "{written:?}");
        expect_that!(
            area.and_then(bbox),
            some(elements_are![eq(&13.3), eq(&52.4), eq(&13.5), eq(&52.6)]),
            "{written:?}"
        );
        expect_that!(
            area.and_then(|area| foreign_member(area, "survey")),
            some(eq(&json!({"by": "drone"}))),
            "{written:?}"
        );
        expect_that!(
            area.and_then(|area| foreign_member(area, "tags")),
            some(eq(&json!(["north", "gate"]))),
            "{written:?}"
        );
    }
    Ok(())
}
