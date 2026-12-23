//! What a source of a split query is asked of the datasets the query names.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_query::query_values,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::model::{Input, evolution::TemporalEntity};

/// The `datasetId` and the `lastN` one request names.
type Asked<'r> = (Option<&'r str>, Option<&'r str>);

/// The parameters a query adds, and what its requests to the source name, in turn.
type Case<'r> = (&'r [(&'r str, &'r str)], &'r [Asked<'r>]);

/// Pins: Query Temporal Evolution under `splitEntities` naming the `datasetId` a and no filter sends a source one request
/// naming it, normalized, with lastN=2 and as `aggregatedValues`; with attrs=temperature beside each of them it sends
/// that request and one naming no `datasetId` and lastN=1
/// Clause: 5.7.4.4, 5.12
/// Recorded: the filters and the Attributes of the query read every dataset of the aggregated entities, and the instances
/// of the named ones are kept afterwards (step S8). Without a filter the source keeps them itself, as it does the last two
/// of them; the Attributes select by the latest instance of any dataset, which is asked for apart
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7518_a_source_keeps_the_datasets_nothing_else_reads() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let nothing: [TemporalEntity<Input>; 0] = [];
    source.answer(Method::GET, path, source_answer::temporal_entities(&nothing)).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let room = Room::of(&namespace, 1)?;
    let dataset = namespace.urn_text("Dataset", "a");
    let mut selecting = WINDOW.to_vec();
    selecting.extend([("type", room.entity_type.as_str()), ("datasetId", &dataset), ("splitEntities", "true")]);
    let named = Some(dataset.as_str());
    let selection = (None, Some("1"));
    let cases: [Case<'_>; 6] = [
        (&[], &[(named, None)]),
        (&[("lastN", "2")], &[(named, Some("2"))]),
        (&[("format", "aggregatedValues"), ("aggrMethods", "totalCount")], &[(named, None)]),
        (&[("attrs", "temperature")], &[(named, None), selection]),
        (&[("attrs", "temperature"), ("lastN", "2")], &[(named, Some("2")), selection]),
        (
            &[("attrs", "temperature"), ("format", "aggregatedValues"), ("aggrMethods", "totalCount")],
            &[(named, None), selection],
        ),
    ];
    let mut before = 0;
    for (parameters, expected) in cases {
        let answer = raw_temporal::query(&broker, &[selecting.as_slice(), parameters].concat()).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{parameters:?}");
        let received = source.received_on(Method::GET, path).await?;
        let asked: Vec<(Option<String>, Option<String>)> = received
            .iter()
            .skip(before)
            .map(|request| (query_values(request, "datasetId").pop(), query_values(request, "lastN").pop()))
            .collect();
        let asked: Vec<Asked<'_>> = asked.iter().map(|(dataset, last)| (dataset.as_deref(), last.as_deref())).collect();
        expect_that!(asked, eq(expected), "{parameters:?}");
        before = received.len();
    }
    Ok(())
}
