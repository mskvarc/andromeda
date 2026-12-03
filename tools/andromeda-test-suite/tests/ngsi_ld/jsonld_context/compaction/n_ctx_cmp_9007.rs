//! A list relationship reads back under a context aliasing has object.

use andromeda_test_suite::{
    attribute_matcher::{AttributeMatcher, attribute_of, relationship},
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
    model::{AttributeKind, Context, Entity, ListRelationship, NgsiLdMediaType, Relationship},
    query::temporal_query,
};

/// The user @contexts the Entities are written and read under, by the path each is served at.
const CONTEXTS: [(&str, &str); 2] = [
    (
        "ctx/object-alias.jsonld",
        r#"{"@context": {"o": {"@id": "https://uri.etsi.org/ngsi-ld/hasObject", "@type": "@id"}}}"#,
    ),
    (
        "ctx/object-alias-set.jsonld",
        r#"{"@context": {"objs": {"@id": "https://uri.etsi.org/ngsi-ld/hasObject", "@type": "@id", "@container": "@set"}}}"#,
    ),
];

/// Pins: Create Entity under a user @context defining a term typed `@id` for `ngsi-ld:hasObject` (plain and with a
/// `@set` container), and Retrieve Entity, Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution
/// under each of those @contexts answer each `objectList` entry with its target under `object`, as the object of a
/// Relationship
/// Clause: 4.5.3.2, 4.5.22.2, 5.5.7, 5.6.1, 5.7.1.4, 5.7.2.4, 5.7.3.4, 5.7.4.4
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9007_a_list_relationship_reads_back_under_a_context_aliasing_has_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    for (path, body) in CONTEXTS {
        contexts.serve(path, body, Some("application/ld+json")).await?;
    }
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let owner_id = namespace.urn("Person", 0)?;
    let first_id = namespace.urn("Person", 1)?;
    let second_id = namespace.urn("Person", 2)?;
    let observed_at = "2024-01-01T00:00:00Z".parse()?;
    let vehicle = |id| {
        Entity::builder()
            .id(id)
            .entity_type(vehicle_type.clone())
            .relationship("owner", Relationship::builder(owner_id.clone()).observed_at(observed_at))
            .list_relationship(
                "passengers",
                ListRelationship::builder(vec![first_id.clone(), second_id.clone()]).observed_at(observed_at),
            )
            .build()
    };
    let core_id = namespace.urn("Vehicle", 0)?;
    broker.entities().create(&vehicle(core_id.clone())?).send().await?.done()?;
    let mut ids = vec![core_id];
    for (index, (path, _)) in CONTEXTS.iter().enumerate() {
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
    let owner = || -> AttributeMatcher { relationship().object(owner_id.clone()).observed_at(observed_at).sub_attribute_count(0) };
    let passengers = || -> AttributeMatcher {
        attribute_of(AttributeKind::ListRelationship)
            .list_length(2)
            .list_object(0, first_id.clone())
            .list_object(1, second_id.clone())
            .observed_at(observed_at)
            .sub_attribute_count(0)
    };
    for (path, _) in CONTEXTS {
        let json = broker
            .with_context(Context::Single(contexts.reference(path)?))?
            .with_accept(Accept::new(NgsiLdMediaType::Json));
        for id in &ids {
            let retrieved = json.entities().retrieve(id).send().await?;
            expect_that!(retrieved.body(), has_attribute("owner", owner()), "{path} {id}");
            expect_that!(retrieved.body(), has_attribute("passengers", passengers()), "{path} {id}");
            let evolution = json.temporal().retrieve(id).send().await?;
            expect_that!(evolution.body(), has_evolution("passengers", nth(0, passengers())), "{path} {id}");
        }
        let queried = json.entities().query().entity_type(&vehicle_type).send().await?;
        expect_that!(queried.items().len(), eq(ids.len()), "{path}");
        for entity in queried.items() {
            expect_that!(entity, has_attribute("passengers", passengers()), "{path}");
        }
        let evolutions = json
            .temporal()
            .query(temporal_query::after("2023-01-01T00:00:00Z".parse()?))
            .entity_type(&vehicle_type)
            .send()
            .await?;
        expect_that!(evolutions.items().len(), eq(ids.len()), "{path}");
        for evolution in evolutions.items() {
            expect_that!(evolution, has_evolution("passengers", nth(0, passengers())), "{path}");
        }
    }
    Ok(())
}
