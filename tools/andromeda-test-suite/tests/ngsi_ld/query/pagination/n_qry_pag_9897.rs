//! A query under an `EntityMap` is answered with the mapped Entities its own idPattern matches.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, QueryMethod, ResultsCount},
    },
    model::{Entity, NgsiLdMediaType},
    query::{EntitySelector, builders::SelectorTypeBuilder},
};

/// Pins: Query Entities under an `EntityMap` of Buildings a-1, a-2 and b-1, with an `idPattern` that names the a or the b
/// ones, answers and counts the mapped Buildings it matches, and none for one that matches no Building, and with no
/// `idPattern` then answers all three, through GET and through POST. A POST whose `EntitySelector`s name an `idPattern`
/// each answers what either matches. A Building b-2 created after the map is never answered
/// Clause: 5.5.14, 5.2.33, 5.7.2.4, 6.23.3.1, 6.3.13
/// Recorded: clause 5.5.14 excepts "the specification of Entity identifiers" from what a request under a map repeats
#[gtest]
#[tokio::test]
async fn n_qry_pag_9897_a_follow_up_naming_a_pattern_is_answered_with_the_mapped_entities_it_matches() -> Result<()> {
    let reading = broker::front()?.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reading.entities();
    for method in [QueryMethod::Get, QueryMethod::Post] {
        let namespace = Namespace::fresh();
        let building_type = namespace.entity_type("Building")?;
        let building = |name: &str| -> Result<_> {
            Ok(Entity::builder()
                .id(namespace.urn("Building", name)?)
                .entity_type(building_type.clone())
                .build()?)
        };
        entities
            .batch_create(&[building("a-1")?, building("a-2")?, building("b-1")?])
            .send()
            .await?
            .done()?;
        let query = || entities.query().method(method).entity_type(&building_type).count(ResultsCount::Include);
        let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
        expect_that!(created.items(), len(eq(3)), "{method:?}");
        let reused = EntityMapRequest::reuse(created.entity_map().valid().or_fail()?.clone());
        entities.create(&building("b-2")?).send().await?.done()?;

        for (pattern, named) in [
            (Some("a-.*"), vec!["a-1", "a-2"]),
            (Some("b-.*"), vec!["b-1"]),
            (Some("c-.*"), vec![]),
            (None, vec!["a-1", "a-2", "b-1"]),
        ] {
            let id_pattern = pattern.map(|tail| namespace.id_pattern_ending("Building", tail)).transpose()?;
            let page = query().maybe_id_pattern(id_pattern).entity_map(&reused).send().await?;
            let answered: Vec<_> = page.items().iter().map(|building| building.id.clone()).collect();
            let expected = named.iter().map(|name| Ok(namespace.urn("Building", name)?)).collect::<Result<Vec<_>>>()?;
            expect_that!(answered, container_eq(expected), "{method:?}, {pattern:?}");
            expect_that!(page.total(), some(eq(u64::try_from(named.len())?)), "{method:?}, {pattern:?}");
        }

        match method {
            QueryMethod::Get => {}
            QueryMethod::Post => {
                let selector = EntitySelector::new(SelectorTypeBuilder::from(&building_type).build()?);
                let page = query()
                    .id_pattern(namespace.id_pattern_ending("Building", "a-1")?)
                    .selectors(vec![selector.with_id_pattern(namespace.id_pattern_ending("Building", "b-.*")?)])
                    .entity_map(&reused)
                    .send()
                    .await?;
                let answered: Vec<_> = page.items().iter().map(|building| building.id.clone()).collect();
                expect_that!(answered, container_eq([namespace.urn("Building", "a-1")?, namespace.urn("Building", "b-1")?]));
            }
        }
    }
    Ok(())
}
