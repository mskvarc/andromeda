//! A temporal join limited to the local scope asks no Context Source for the history of a linked Entity.

use andromeda_test_suite::{
    body_json::{json_absent, json_equals, json_exists},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    linked_temporal_fixtures::send_joined,
    namespace::Namespace,
    outcome::Upserted,
    source_answer,
    temporal_page_body::entities,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::operation::{NormalizedTemporal, QueryTemporalEvolution, RetrieveTemporalEvolution, TemporalSelection, WithLocality},
    model::{Property, Relationship, VocabTerm, evolution::TemporalEntity},
    query::{Join, Locality, builders::SelectorTypeBuilder, temporal_query},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: under `temporal_linked_retrieval` broker E holds the history of a Sensor whose `room` names Room 1, which a
/// Context Source registered for it alone holds, and whose `office` names Room 2, which broker E holds. With `local` true
/// a Query Temporal Evolution and a Retrieve Temporal Evolution of the Sensor show Room 2 alone, with join inline and
/// flat, the `room` keeps its `object`, no `NGSILD-Warning` is written and the source isn't asked for Room 1. With
/// `local` false each shows both Rooms and asks the source for Room 1 once
/// Clause: 5.5.13, 6.3.18, 4.5.23, 5.7.3, 5.7.4
/// Recorded: Andromeda extension, not v1.9.1: clauses 5.7.3.4 and 5.7.4.4 admit no Linked Entity retrieval on the
/// temporal operations; the `temporal_linked_retrieval` extension, on broker E alone, admits it under the Core rules
/// of clause 4.5.23 over the window of the request, the local scope of clause 5.5.13 among them
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9905_a_temporal_join_limited_to_the_local_scope_asks_no_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_e = broker::client(BrokerRole::E)?;
    let source = ContextSource::start().await?;
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let (sensor_id, there_id, here_id) = (namespace.urn("Sensor", 1)?, namespace.urn("Room", 1)?, namespace.urn("Room", 2)?);
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id(there_id.clone())])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveTemporal])
        .build()?;
    broker_e.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker_e).registration(&registration_id);
    let observed = "2026-11-06T08:00:00Z";
    let [there, here] = [&there_id, &here_id].map(|id| -> Result<_> {
        Ok(TemporalEntity::builder()
            .id(id.clone())
            .entity_type(room_type.clone())
            .property("temperature", Property::builder(20).observed_at(observed.parse()?))
            .build()?)
    });
    // The source is asked for its identity too, which it answers with 404 and which is no request for a history.
    let room_path = format!("/ngsi-ld/v1/temporal/entities/{there_id}");
    source.answer(Method::GET, &room_path, source_answer::temporal_entity(&there?)).await?;
    broker_e.temporal().create_or_update(&here?).send().await?.created()?;
    let link = |id| -> Result<_> {
        Ok(Relationship::builder(id)
            .object_type(VocabTerm::from(&room_type))
            .observed_at(observed.parse()?))
    };
    let sensor = TemporalEntity::builder()
        .id(sensor_id.clone())
        .entity_type(sensor_type.clone())
        .relationship("room", link(there_id.clone())?)
        .relationship("office", link(here_id.clone())?)
        .build()?;
    broker_e.temporal().create_or_update(&sensor).send().await?.created()?;

    let window = temporal_query::after("2026-11-06T00:00:00Z".parse()?).build()?;
    let selector = SelectorTypeBuilder::from(&sensor_type).build()?;
    let retrieval = RetrieveTemporalEvolution::builder()
        .id(&sensor_id)
        .selection(TemporalSelection::Query(&window))
        .format(NormalizedTemporal)
        .build();
    let mut asked = 0;
    for locality in [Locality::Local, Locality::Distributed] {
        let query = QueryTemporalEvolution::builder()
            .temporal_q(&window)
            .entity_type(&selector)
            .locality(locality)
            .format(NormalizedTemporal)
            .build();
        let retrieval = WithLocality::new(locality, &retrieval);
        for join in [Join::Inline, Join::Flat] {
            // The temporal operations write no `join`, so the parameters follow the query they write.
            let queried = send_joined(&broker_e, &query, join, 1).await?;
            let retrieved = send_joined(&broker_e, &retrieval, join, 1).await?;
            // An inline join leaves the retrieval one Entity, where every other answer is an array.
            let root = if join == Join::Inline { "$" } else { "$[0]" };
            for (operation, answer, root) in [("query", &queried, "$[0]"), ("retrieval", &retrieved, root)] {
                let case = format!("{operation} {join:?} {locality:?}");
                expect_that!(answer.status(), eq(StatusCode::OK), "{case}");
                if locality == Locality::Local {
                    expect_that!(answer.headers().get("ngsild-warning"), none(), "{case}");
                }
                let named = format!("{root}.room[0].object");
                expect_that!(answer.body(), json_equals(&named, there_id.to_string()), "{case}");
                if join == Join::Inline {
                    let nested = |name: &str| format!("{root}.{name}[0].entity.temperature");
                    expect_that!(answer.body(), json_exists(&nested("office")), "{case}");
                    if locality == Locality::Distributed {
                        expect_that!(answer.body(), json_exists(&nested("room")), "{case}");
                    } else {
                        expect_that!(answer.body(), json_absent(&nested("room")), "{case}");
                    }
                } else {
                    let answered: Vec<_> = entities(answer)?.into_iter().map(|entity| entity.id).collect();
                    let mut expected = vec![sensor_id.clone(), here_id.clone()];
                    expected.extend((locality == Locality::Distributed).then(|| there_id.clone()));
                    expect_that!(answered, container_eq(expected), "{case}");
                }
            }
            asked += if locality == Locality::Distributed { 2 } else { 0 };
            expect_that!(source.received_on(Method::GET, &room_path).await?, len(eq(asked)), "{join:?} {locality:?}");
        }
    }
    Ok(())
}
