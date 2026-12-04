//! A geojson answer under a body base holds the stored feature id.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    body_json::json_equals,
    broker::{self, BrokerClient},
    geometry_matcher::geometry,
    link_matcher::link_value,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    client::Received,
    http::{
        ContextDelivery,
        Page,
        headers::{Accept, GeoJsonBody, Link, Prefer, RelationType},
        operation::QueryMethod,
    },
    model::{Entity, Feature, NgsiLdMediaType, Output, Value},
};

/// Query Entities by POST for the shared entity through `client`, answered as `GeoJSON`, with every identifier
/// required as stored.
async fn queried(ids: &BaseIdentifiers, client: &BrokerClient, label: &str) -> Result<Received<Page<Feature<Entity<Output>>>>> {
    let received = client
        .with_responses()
        .entities()
        .query_geo_json()
        .method(QueryMethod::Post)
        .entity_type(&ids.entity_type)
        .ids(vec![ids.e1.clone()])
        .send()
        .await?;
    expect_that!(received.outcome.items(), len(eq(1)), "{label}");
    let feature = received.outcome.items().first().or_fail()?;
    ids.expect_entity(&feature.entity, label);
    expect_that!(
        feature.geometry.as_ref(),
        some(
            geometry()
                .of_type("Point")
                .ordinate([0], Value::Number("17.1".parse()?))
                .ordinate([1], Value::Number("48.1".parse()?))
        ),
        "{label}"
    );
    expect_that!(&received.body, json_equals("$.features[0].id", ids.e1.as_str()), "{label}");
    ids.expect_attributes(&received.body, "$.features[0].properties", label);
    Ok(received)
}

/// Pins: Query Entities by POST as `application/geo+json` under a body @context `[{"@base": <base>}, core]` answers
/// 200 with a `FeatureCollection` of one Feature whose `id`, `properties.owner.object` and `properties.owner.datasetId`
/// are the stored URIs byte for byte and whose geometry is the Point of `location`, carrying the request's @context in
/// the body, its `@base` entry included, and with `Prefer: body=json` the same values, no `@context` member and a Link
/// header naming the JSON-LD context
/// Clause: 4.5.16.2, 5.2.29, 5.5.7, 6.3.6
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9012_a_geojson_answer_under_a_body_base_holds_the_stored_feature_id() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let body_context = broker
        .with_context(ids.body_context()?)?
        .with_context_delivery(ContextDelivery::LdJsonBody)
        .with_accept(Accept::new(NgsiLdMediaType::GeoJson));
    let collection = queried(&ids, &body_context, "body").await?;
    expect_that!(collection.outcome.context(), some(eq(&ids.body_context()?)));
    let linked = body_context.with_prefer(Prefer::builder().geo_json_body(GeoJsonBody::Json).build()?);
    let named = queried(&ids, &linked, "Prefer body=json").await?;
    expect_that!(named.outcome.context(), none());
    expect_that!(named.outcome.items().first().and_then(|feature| feature.context.as_ref()), none());
    expect_that!(named.head.typed::<Link>().valid(), some(link_value(RelationType::JsonLdContext)));
    Ok(())
}
