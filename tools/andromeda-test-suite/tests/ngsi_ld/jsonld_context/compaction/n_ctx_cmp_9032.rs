//! An identifier under a prefix of the core context is answered as stored.

use andromeda_test_suite::{body_json::json_equals, broker, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use iri_rs::{Iri, iri};
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{DatasetId, Entity, EntityId, Lossless, NgsiLdMediaType, Relationship},
};
use sonic_rs::json;

/// The object of `owner`, under the IRI the core @context defines the prefix `ngsi-ld` for.
const CORE_OBJECT: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/null");

/// Pins: Retrieve Entity and Query Entities by POST in the concise representation, under the core @context alone, over
/// an Entity created under it whose Relationship `owner` has the object `https://uri.etsi.org/ngsi-ld/null` and the
/// `datasetId` `https://purl.org/geojson/vocab#<namespace>`, under the IRIs the core @context defines the prefixes
/// `ngsi-ld` and `geojson` for, answer 200 with both as stored, byte for byte
/// Clause: 5.2.6, 5.5.7, 5.7.1, 5.7.2
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9032_an_identifier_under_a_prefix_of_the_core_context_is_answered_as_stored() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let entity_type = namespace.entity_type("Repro")?;
    let id: EntityId = format!("urn:ngsi-ld:Repro:{namespace}:core").parse()?;
    let dataset = format!("https://purl.org/geojson/vocab#{namespace}");
    let entity = Entity::builder()
        .id(id.clone())
        .entity_type(entity_type.clone())
        .relationship(
            "owner",
            Relationship::builder(CORE_OBJECT.as_str().parse::<EntityId>()?).dataset_id(dataset.parse::<DatasetId>()?),
        )
        .build()?;
    broker.entities().create(&entity).send().await?.done()?;
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    let retrieved = json.entities().retrieve(&id).send().await?;
    expect_that!(&retrieved.body, json_equals("$.owner.object", CORE_OBJECT.as_str()));
    expect_that!(&retrieved.body, json_equals("$.owner.datasetId", dataset.as_str()));
    let concise = json
        .entities()
        .query()
        .form(Lossless::Concise)
        .method(QueryMethod::Post)
        .entity_type(&entity_type)
        .ids(vec![id])
        .send()
        .await?;
    expect_that!(
        &concise.body,
        json_equals("$[0].owner", json!({"object": CORE_OBJECT.as_str(), "datasetId": dataset}))
    );
    Ok(())
}
