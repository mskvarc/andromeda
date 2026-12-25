//! A type of a registration entry is asked for by the `idPattern` of that entry alone.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    header_matcher::absent,
    namespace::Namespace,
    problem::answered,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{
        UncheckedDocument,
        headers::{Accept, NgsiLdEntityMap},
        operation::{EntityMapRequest, RegisterContextSource},
    },
    model::{Entity, NgsiLdMediaType, Property, RawJson, evolution::TemporalEntity},
    query::{EntitySplitting, q, temporal_query, type_selection},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: with Bus 1, Van 1 and Car 1 at a Context Source registered by one information block, the Buses and the Vans each by
/// an `idPattern` of their own and the Cars by none, Query Entities and Query Temporal Evolution of Entities by each type, by
/// two together and by an Attribute alone answer the Entities of the types asked for, without an `NGSILD-Warning`. The
/// source is asked once for each constraint the types are registered under, with `splitEntities` false and true, and the
/// `EntityMap` of a query lists the same Entities
/// Clause: 5.12, 5.2.8, 4.3.6.1, 5.7.2.4, 5.7.4.4, 5.5.14
/// Recorded: clause 5.12 matches an `EntityInfo` by its type and its `id` or `idPattern` together
#[gtest]
#[tokio::test]
async fn n_fed_qry_9907_each_type_is_asked_for_by_its_own_pattern() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let level = namespace.attribute("level")?;
    let kinds = ["Bus", "Van", "Car"];
    let types = [namespace.entity_type("Bus")?, namespace.entity_type("Van")?, namespace.entity_type("Car")?];
    let ids = [namespace.urn("Bus", 1)?, namespace.urn("Van", 1)?, namespace.urn("Car", 1)?];
    let mut entries = Vec::new();
    for (index, kind) in kinds.into_iter().enumerate() {
        let pattern = (kind != "Car").then(|| namespace.id_pattern(kind)).transpose()?;
        let current = Entity::output_builder()
            .id(ids[index].clone())
            .entity_type(types[index].clone())
            .property(level.clone(), 1)
            .build()?;
        let evolution = TemporalEntity::builder()
            .id(ids[index].clone())
            .entity_type(types[index].clone())
            .property(level.clone(), Property::builder(1).observed_at("2026-11-06T08:00:00Z".parse()?))
            .build()?;
        for (path, answer) in [
            ("/ngsi-ld/v1/entities", source_answer::entities(&[current])),
            ("/ngsi-ld/v1/temporal/entities", source_answer::temporal_entities(&[evolution])),
        ] {
            let asked = SourceRequest::new(Method::GET, path).query_containing("type", &types[index]);
            let asked = match &pattern {
                Some(pattern) => asked.query("idPattern", pattern),
                None => asked.without_query("idPattern"),
            };
            source.answer_when(asked, answer).await?;
        }
        let entry = EntityInfo::new(types[index].clone());
        entries.push(match pattern {
            Some(pattern) => entry.with_id_pattern(pattern),
            None => entry,
        });
    }
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities(entries).build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity, DistributedOperation::QueryTemporal])
        .build()?;
    // The model refuses a registration property, so it is written as text. A query that names no type matches every
    // registration of the tenant, and the csf over the property leaves this one alone.
    let own = namespace.attribute("tier")?;
    let property: RawJson = r#"{"type": "Property", "value": "own"}"#.parse()?;
    let document = UncheckedDocument::try_from(registration.render())?.set_member(own.as_str(), &property);
    let request = broker
        .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
        .document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);

    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let (entities, temporal) = (reading.entities(), reading.temporal());
    let from = "2026-11-06T00:00:00Z".parse()?;
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        for asked in [&[0][..], &[1], &[2], &[0, 1], &[1, 2], &[]] {
            let case = format!("{splitting:?} {asked:?}");
            let selection = match asked {
                [] => None,
                [first, rest @ ..] => Some(
                    rest.iter()
                        .fold(type_selection::entity_type(&types[*first]), |selected, next| selected.or(&types[*next]))
                        .build()?,
                ),
            };
            let expected: Vec<_> = match asked {
                [] => ids.to_vec(),
                _ => asked.iter().map(|index| ids[*index].clone()).collect(),
            };

            let before = source.received().await?.len();
            let page = entities
                .query()
                .maybe_entity_type(selection.clone())
                .attrs(vec![level.clone()])
                .csf(q::attr(&own).eq("own"))
                .split_entities(splitting)
                .entity_map(&EntityMapRequest::returned())
                .send()
                .await?;
            let mut answered: Vec<_> = page.items().iter().map(|entity| entity.id.clone()).collect();
            answered.sort_unstable_by_key(|id| ids.iter().position(|known| known == id));
            expect_that!(answered, container_eq(expected.clone()), "{case}");
            expect_that!(page.warnings(), absent(), "{case}");
            expect_that!(source.received().await?.len() - before, eq(expected.len()), "{case}");
            let map_id = page.entity_map().valid().and_then(NgsiLdEntityMap::id).or_fail()?;
            let listed = reading.entity_maps().retrieve(&map_id).send().await?;
            for id in &ids {
                expect_that!(listed.entity_map.contains_key(id), eq(expected.contains(id)), "{case} {id}");
            }

            let before = source.received().await?.len();
            let page = temporal
                .query(temporal_query::after(from))
                .maybe_entity_type(selection.clone())
                .attrs(vec![level.clone()])
                .csf(q::attr(&own).eq("own"))
                .split_entities(splitting)
                .send()
                .await?;
            let mut answered: Vec<_> = page.items().iter().map(|entity| entity.id.clone()).collect();
            answered.sort_unstable_by_key(|id| ids.iter().position(|known| known == id));
            expect_that!(answered, container_eq(expected.clone()), "temporal {case}");
            expect_that!(page.warnings(), absent(), "temporal {case}");
            expect_that!(source.received().await?.len() - before, eq(expected.len()), "temporal {case}");
        }
    }
    Ok(())
}
