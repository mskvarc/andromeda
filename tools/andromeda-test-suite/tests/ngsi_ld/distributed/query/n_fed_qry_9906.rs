//! A pattern under an `EntityMap` asks a Context Source for the mapped Entities it matches, and for nothing where it matches none.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    header_matcher::present,
    namespace::Namespace,
    outcome::Done,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, ResultsCount},
    },
    model::{Entity, EntityId, NgsiLdMediaType, Property, evolution::TemporalEntity},
    query::temporal_query,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// The path of the current Entities.
const ENTITIES: &str = "/ngsi-ld/v1/entities";

/// The path of the Temporal Evolutions.
const EVOLUTIONS: &str = "/ngsi-ld/v1/temporal/entities";

/// The `verb` requests over the Vehicles of `namespace` that the source gets on `path`.
fn asked(namespace: &Namespace, verb: Method, path: &str) -> SourceRequest {
    SourceRequest::new(verb, path).query_containing("type", format!("Vehicle_{namespace}"))
}

/// The Entities each of the requests `request` describes names by `id`, but for the first `skipped`.
async fn named_past(source: &ContextSource, request: &SourceRequest, skipped: usize) -> Result<Vec<Vec<EntityId>>> {
    let received = source.received_matching(request).await?;
    received
        .iter()
        .skip(skipped)
        .map(|request| {
            let ids = request.url.query_pairs().find(|(name, _)| name == "id").or_fail()?.1;
            let mut ids = ids.split(',').map(|id| Ok(id.parse()?)).collect::<Result<Vec<EntityId>>>()?;
            ids.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
            Ok(ids)
        })
        .collect()
}

/// Pins: over Vehicles a-1, a-2 and b-1 of one Context Source, Query Entities, Query Temporal Evolution of Entities and Purge
/// Entities under an `EntityMap` of the three, with an `idPattern` that names the a ones, each ask the source once, for those
/// two by `id`. The queries answer and count them. With an `idPattern` that names no mapped Vehicle the source gets no
/// request, the queries answer nothing with a count of 0 and the map, and the purge succeeds
/// Clause: 5.5.14, 5.7.2.4, 5.7.4.4, 5.6.21.4, 6.3.13
/// Recorded: clause 5.5.14 has an `EntityMap` fix "the Entities to be considered", so a request left considering none has
/// nothing to ask a source for
#[gtest]
#[tokio::test]
async fn n_fed_qry_9906_a_pattern_under_a_map_asks_a_source_for_the_mapped_entities_it_matches_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicles = [
        namespace.urn("Vehicle", "a-1")?,
        namespace.urn("Vehicle", "a-2")?,
        namespace.urn("Vehicle", "b-1")?,
    ];
    let mut there = Vec::new();
    let mut evolutions = Vec::new();
    for id in &vehicles {
        there.push(
            Entity::output_builder()
                .id(id.clone())
                .entity_type(vehicle_type.clone())
                .property("speed", 50)
                .build()?,
        );
        evolutions.push(
            TemporalEntity::builder()
                .id(id.clone())
                .entity_type(vehicle_type.clone())
                .property("speed", Property::builder(50).observed_at("2026-11-06T08:00:00Z".parse()?))
                .build()?,
        );
    }
    let queried = asked(&namespace, Method::GET, ENTITIES);
    let queried_history = asked(&namespace, Method::GET, EVOLUTIONS);
    let purged = asked(&namespace, Method::DELETE, ENTITIES);
    // A request naming Vehicle a-1 by `id` is answered with the a ones, and one that names none with all three.
    for (request, whole, named) in [
        (&queried, source_answer::entities(&there), source_answer::entities(&there[..2])),
        (
            &queried_history,
            source_answer::temporal_entities(&evolutions),
            source_answer::temporal_entities(&evolutions[..2]),
        ),
    ] {
        source.answer_when(request.clone().priority(5), whole).await?;
        let by_id = request.clone().query_containing("id", vehicles[0].as_str()).priority(1);
        source.answer_when(by_id, named).await?;
    }
    source.answer_when(purged.clone(), source_answer::status(StatusCode::NO_CONTENT)).await?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([
            DistributedOperation::QueryEntity,
            DistributedOperation::QueryTemporal,
            DistributedOperation::PurgeEntity,
        ])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);

    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let (entities, temporal) = (reading.entities(), reading.temporal());
    let from = "2026-11-06T00:00:00Z".parse()?;
    let query = || entities.query().entity_type(&vehicle_type).count(ResultsCount::Include);
    let query_history = || {
        temporal
            .query(temporal_query::after(from))
            .entity_type(&vehicle_type)
            .count(ResultsCount::Include)
    };
    let created = query().entity_map(&EntityMapRequest::returned()).send().await?;
    expect_that!(created.items(), len(eq(3)));
    let map = created.entity_map().valid().or_fail()?;
    let created_of_histories = query_history().entity_map(&EntityMapRequest::returned()).send().await?;
    expect_that!(created_of_histories.items(), len(eq(3)));
    let map_of_histories = created_of_histories.entity_map().valid().or_fail()?;

    for (tail, matched) in [("a-.*", &vehicles[..2]), ("c-.*", &[])] {
        let id_pattern = namespace.id_pattern_ending("Vehicle", tail)?;
        let (total, requests) = match matched {
            [] => (0, vec![]),
            _ => (2, vec![matched.to_vec()]),
        };

        let before = source.received_matching(&queried).await?.len();
        let page = query()
            .id_pattern(id_pattern.clone())
            .entity_map(&EntityMapRequest::reuse(map.clone()))
            .send()
            .await?;
        let answered: Vec<_> = page.items().iter().map(|vehicle| vehicle.id.clone()).collect();
        expect_that!(answered, container_eq(matched.to_vec()), "the query, {tail}");
        expect_that!(page.total(), some(eq(total)), "the query, {tail}");
        expect_that!(page.entity_map(), present(), "the query, {tail}");
        expect_that!(named_past(&source, &queried, before).await?, eq(&requests), "the query, {tail}");

        let before = source.received_matching(&queried_history).await?.len();
        let page = query_history()
            .id_pattern(id_pattern.clone())
            .entity_map(&EntityMapRequest::reuse(map_of_histories.clone()))
            .send()
            .await?;
        let answered: Vec<_> = page.items().iter().map(|vehicle| vehicle.id.clone()).collect();
        expect_that!(answered, container_eq(matched.to_vec()), "the temporal query, {tail}");
        expect_that!(page.total(), some(eq(total)), "the temporal query, {tail}");
        expect_that!(page.entity_map(), present(), "the temporal query, {tail}");
        expect_that!(
            named_past(&source, &queried_history, before).await?,
            eq(&requests),
            "the temporal query, {tail}"
        );

        let before = source.received_matching(&purged).await?.len();
        entities
            .purge()
            .entity_type(&vehicle_type)
            .id_pattern(id_pattern)
            .entity_map(map)
            .send()
            .await?
            .done()?;
        expect_that!(named_past(&source, &purged, before).await?, eq(&requests), "the purge, {tail}");
    }
    Ok(())
}
