//! A registration listing other datasets than the query names is contacted only for what the query reads of them.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_call::{call, target},
    source_answer,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo};

/// Pins: Query Temporal Evolution under `splitEntities` naming the `datasetId` a does not contact the source of a registration
/// listing the `datasetId` b, without a filter and with pick=id,type,temperature, and contacts it with attrs=temperature
/// and with q=humidity==40; without `splitEntities` it never does
/// Clause: 5.12, 5.7.4.4
/// Recorded: clause 5.12 should match a registration only when it shares a `datasetId` with the request. Under
/// `splitEntities` the filters and the Attributes of the query are applied to the aggregated entities, whose instances of
/// any dataset meet them, so the source holds what they read
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7521_a_registration_of_another_dataset_is_contacted_for_a_filter_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    source
        .answer(
            Method::GET,
            path,
            source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), "[]"),
        )
        .await?;
    let room_type = namespace.entity_type("Room")?;
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .dataset_ids([namespace.dataset_id("Dataset", "b")?])
        .operations([DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let dataset = namespace.urn_text("Dataset", "a");
    let selecting = [
        ("type", room_type.as_str()),
        ("datasetId", &dataset),
        ("timerel", "after"),
        ("timeAt", "2026-11-06T00:00:00Z"),
    ];
    let cases: [(&[(&str, &str)], usize); 4] = [
        (&[], 0),
        (&[("pick", "id,type,temperature")], 0),
        (&[("attrs", "temperature")], 1),
        (&[("q", "humidity==40")], 1),
    ];
    let mut contacted = 0;
    for (parameters, contacts) in cases {
        for (split, contacts) in [("true", contacts), ("false", 0)] {
            let asking = [selecting.as_slice(), parameters, &[("splitEntities", split)]].concat();
            let answer = call(
                &broker,
                Method::GET,
                &target("temporal/entities", &asking),
                &[("Accept", "application/json")],
                None,
            )
            .await?;
            expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
            contacted += contacts;
            expect_that!(source.received_on(Method::GET, path).await?, len(eq(contacted)), "{asking:?}");
        }
    }
    Ok(())
}
