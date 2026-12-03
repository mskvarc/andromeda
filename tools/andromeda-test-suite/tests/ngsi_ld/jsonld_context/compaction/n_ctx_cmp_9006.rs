//! A geo property reads back under a context aliasing type or geojson terms.

use andromeda_test_suite::{
    attribute_matcher::{AttributeMatcher, geo_property},
    broker,
    entity_matcher::has_attribute,
    evolution_matcher::has_evolution,
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Context,
        Entity,
        GeoProperty,
        NgsiLdMediaType,
        geometry::{BoundingBox, Geometry, Position, Shape},
    },
    query::temporal_query,
};

/// The user @contexts the Entities are read under, by the path each is served at.
const CONTEXTS: [(&str, &str); 3] = [
    ("ctx/type-alias.jsonld", r#"{"@context": {"tps": "@type"}}"#),
    ("ctx/type-alias-set.jsonld", r#"{"@context": {"tps": {"@id": "@type", "@container": "@set"}}}"#),
    (
        "ctx/geojson-terms.jsonld",
        r#"{"@context": {"Pt": "https://purl.org/geojson/vocab#Point", "c": {"@id": "https://purl.org/geojson/vocab#coordinates", "@container": "@list"}}}"#,
    ),
];

/// Pins: Create Entity under a user @context aliasing `@type` (plain and with a `@set` container), and Retrieve
/// Entity, Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution under each of those @contexts and
/// under one defining its own terms for the Core @context's `Point` and `coordinates`, answer every `GeoProperty`
/// value as the `GeoJSON` geometry written, a `bbox` included, its type under `type` and its positions under
/// `coordinates`
/// Clause: 4.4, 4.7.1, 4.7.3, 5.5.7, 5.6.1, 5.7.1.4, 5.7.2.4, 5.7.3.4, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9006_a_geo_property_reads_back_under_a_context_aliasing_type_or_geojson_terms() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    for (path, body) in CONTEXTS {
        contexts.serve(path, body, Some("application/ld+json")).await?;
    }
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let location = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?));
    let area = Geometry::from(Shape::Point(Position::try_new(3.5, 4.5)?))
        .with_bbox(BoundingBox::try_new(Position::try_new(3.0, 4.0)?, Position::try_new(4.0, 5.0)?)?)?;
    let observed_at = "2024-01-01T00:00:00Z".parse()?;
    let vehicle = |id| {
        Entity::builder()
            .id(id)
            .entity_type(vehicle_type.clone())
            .geo_property("location", GeoProperty::builder(location.clone()).observed_at(observed_at))
            .geo_property("area", GeoProperty::builder(area.clone()).observed_at(observed_at))
            .build()
    };
    let core_id = namespace.urn("Vehicle", 0)?;
    broker.entities().create(&vehicle(core_id.clone())?).send().await?.done()?;
    let mut ids = vec![core_id];
    for (index, (path, _)) in CONTEXTS.iter().take(2).enumerate() {
        let id = namespace.urn("Vehicle", index + 1)?;
        broker
            .with_context(Context::Single(contexts.reference(path)?))?
            .entities()
            .create(&vehicle(id.clone())?)
            .send()
            .await?
            .done()?;
        ids.push(id);
    }
    let written = |geometry: &Geometry| -> AttributeMatcher { geo_property().geometry(geometry.clone()).observed_at(observed_at).sub_attribute_count(0) };
    for (path, _) in CONTEXTS {
        let json = broker
            .with_context(Context::Single(contexts.reference(path)?))?
            .with_accept(Accept::new(NgsiLdMediaType::Json));
        for id in &ids {
            let retrieved = json.entities().retrieve(id).send().await?;
            expect_that!(retrieved.body(), has_attribute("location", written(&location)), "{path} {id}");
            expect_that!(retrieved.body(), has_attribute("area", written(&area)), "{path} {id}");
            let evolution = json.temporal().retrieve(id).send().await?;
            expect_that!(evolution.body(), has_evolution("location", nth(0, written(&location))), "{path} {id}");
            expect_that!(evolution.body(), has_evolution("area", nth(0, written(&area))), "{path} {id}");
        }
        let queried = json.entities().query().entity_type(&vehicle_type).send().await?;
        expect_that!(queried.items().len(), eq(ids.len()), "{path}");
        for entity in queried.items() {
            expect_that!(entity, has_attribute("location", written(&location)), "{path}");
            expect_that!(entity, has_attribute("area", written(&area)), "{path}");
        }
        let evolutions = json
            .temporal()
            .query(temporal_query::after("2023-01-01T00:00:00Z".parse()?))
            .entity_type(&vehicle_type)
            .send()
            .await?;
        expect_that!(evolutions.items().len(), eq(ids.len()), "{path}");
        for evolution in evolutions.items() {
            expect_that!(evolution, has_evolution("location", nth(0, written(&location))), "{path}");
            expect_that!(evolution, has_evolution("area", nth(0, written(&area))), "{path}");
        }
    }
    Ok(())
}
