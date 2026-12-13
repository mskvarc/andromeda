//! A geometry written as a JSON string is selected by geo-queries as its object is.

use andromeda_test_suite::{
    broker,
    geometry_round_trip::rectangle,
    geometry_strings::gate,
    identity_matcher::has_id,
    json_literal_probes::Probe,
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{
        AttributeName,
        Entity,
        Lossless,
        NgsiLdMediaType,
        RawJson,
        geometry::{Position, Shape},
    },
    query::{
        geoquery::{self, builders::GeoQueryBuilder},
        temporal_query,
        type_selection,
    },
};
use sonic_rs::json;

/// Pins: a Building whose default `location` is the Point `[10,10]`, whose `location` with a `datasetId` is the Point
/// `[20,20]` and whose `footprint` is a Polygon around `[13.4,52.5]`, each written as its clause 4.7.2 string and
/// observed, is selected by Query Entities with `intersects` at each `location` Point and at a point inside the
/// `footprint`, by `within` a box around the `footprint` and by `near;maxDistance==1000` at a point about 340 m east of
/// it, and not by `intersects` at `[0,0]`; and Query Temporal Evolution with `intersects` inside the `footprint`
/// selects it
/// Clause: 4.7.2, 4.10, 5.7.2, 5.7.4
#[gtest]
#[tokio::test]
async fn n_qry_geo_9014_a_geometry_written_as_a_json_string_is_selected_by_geo_queries_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let probe = Probe::numbered(&namespace, 0)?;
    let footprint = namespace.suffixed("footprint");
    let footprint_name = footprint.parse::<AttributeName>()?;
    let observed = "2022-08-09T18:25:02Z";
    let text = |value: sonic_rs::Value| value.to_string();
    let location: RawJson = json!([
        {"type": "GeoProperty", "value": text(json!({"type": "Point", "coordinates": [10, 10]})), "observedAt": observed},
        {"type": "GeoProperty", "value": text(json!({"type": "Point", "coordinates": [20, 20]})), "observedAt": observed, "datasetId": namespace.urn_text("Dataset", "a")}
    ])
    .to_string()
    .parse()?;
    let area: RawJson = json!({"type": "GeoProperty", "value": text(gate(&namespace)?), "observedAt": observed})
        .to_string()
        .parse()?;
    let entity = Entity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
    let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized)
        .set_member("location", &location)
        .set_member(&footprint, &area);
    let request = broker.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let json_reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let selected_type = type_selection::entity_type(&probe.entity_type).build()?;
    let point = |longitude: f64, latitude: f64| -> Result<Shape> { Ok(Shape::Point(Position::try_new(longitude, latitude)?)) };
    let selecting: [(GeoQueryBuilder, usize, &str); 6] = [
        (geoquery::intersects(point(10.0, 10.0)?), 1, "the default location"),
        (geoquery::intersects(point(20.0, 20.0)?), 1, "the location with a datasetId"),
        (
            geoquery::intersects(point(13.4, 52.5)?).geoproperty(footprint_name.clone()),
            1,
            "inside the footprint",
        ),
        (
            geoquery::within(rectangle(13.0, 52.0, 14.0, 53.0)?).geoproperty(footprint_name.clone()),
            1,
            "a box around the footprint",
        ),
        (
            geoquery::near_max(1000, point(13.505, 52.5)?).geoproperty(footprint_name.clone()),
            1,
            "beside the footprint",
        ),
        (geoquery::intersects(point(0.0, 0.0)?), 0, "far from every geometry"),
    ];
    for (query, expected, label) in selecting {
        let page = json_reader.entities().query().entity_type(selected_type.clone()).geo_q(query).send().await?;
        expect_that!(page.items(), len(eq(expected)), "{label}");
        if expected == 1 {
            expect_that!(page.items(), contains(has_id(&probe.id)), "{label}");
        }
    }
    let evolutions = json_reader
        .temporal()
        .query(temporal_query::after("2000-01-01T00:00:00Z".parse()?))
        .geo_q(geoquery::intersects(point(13.4, 52.5)?).geoproperty(footprint_name))
        .entity_type(&probe.entity_type)
        .send()
        .await?;
    expect_that!(evolutions.items(), len(eq(1)));
    expect_that!(evolutions.items(), contains(has_id(&probe.id)));
    Ok(())
}
