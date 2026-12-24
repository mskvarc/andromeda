//! A capture of one dataset stores no instance whose current version is in another, on whichever page a source answers it.

use andromeda_test_suite::{
    broker,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::Room,
    shared_averages::numbered_rooms_at,
    shared_instance::HeldTemperatures,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method};
use ngsi_ld::{http::headers::Accept, model::DatasetId, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: two sources disregard `datasetId` and page their answers. The first has a temperature of Room 1 as 1 in the
/// dataset a at 08:00, and one of 5 at 09:00 and at 16:00. The second has the same instance, by its `instanceId`, as 2 in
/// the dataset b at 15:00, and one of 6 in the dataset a at 07:00. Forwards neither shows the instance of b in its first
/// answer. A Snapshot with one temporal query for the dataset a, without and with `lastN`, holds 6, 5 and 5, and neither
/// the 1 nor the 2
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.5.3, 6.3.10
/// Recorded: clause 5.7.4.4 merges what the sources answer and keeps the named datasets afterwards, so the version of
/// 15:00 replaces the one of 08:00 before it is left out
#[gtest]
#[tokio::test]
async fn n_snp_cre_9545_a_version_in_another_dataset_on_a_later_page_replaces_the_one_in_the_named_dataset() -> Result<()> {
    let broker = broker::front()?;
    let path = |source: &str| format!("/{source}/ngsi-ld/v1/temporal/entities");
    let whole = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let forwards = HeaderValue::from_static("DateTime 2026-11-06T00:00:00Z-2026-11-06T10:00:00Z/*");
    let backwards = HeaderValue::from_static("DateTime 2026-11-06T16:00:00Z-2026-11-06T10:00:00Z/9");
    for (label, query, range, resumed_by, morning_first) in [
        ("forwards", whole.clone(), &forwards, "timeAt", true),
        (
            "lastN",
            whole.clone().with_last_n(NonZeroU64::new(9).or_fail()?),
            &backwards,
            "endTimeAt",
            false,
        ),
    ] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        let [named, other] = ["a", "b"].map(|dataset| namespace.urn_text("Dataset", dataset));
        let (named, other) = (named.parse::<DatasetId>()?, other.parse::<DatasetId>()?);
        let held = HeldTemperatures::default;
        let source = ContextSource::start().await?;
        for (number, at, morning, evening) in [
            (
                1,
                "a",
                held().shared(&namespace, 1, 8)?.within(&named).at(5, 9)?.within(&named),
                held().at(5, 16)?.within(&named),
            ),
            (2, "b", held().at(6, 7)?.within(&named), held().shared(&namespace, 2, 15)?.within(&other)),
        ] {
            let (first, rest) = if morning_first { (&morning, &evening) } else { (&evening, &morning) };
            let asked = |priority| SourceRequest::new(Method::GET, &path(at)).priority(priority);
            let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1");
            for (request, answer) in [
                (
                    asked(1).query("datasetId", &snapshot_id),
                    source_answer::temporal_entities(&[evening.evolution(&room)?]),
                ),
                (
                    asked(2).query_containing(resumed_by, "2026-11-06T10"),
                    source_answer::temporal_entities(&[rest.evolution(&room)?]),
                ),
                (
                    asked(3).without_query("offset"),
                    source_answer::partial_temporal_entities(&[first.evolution(&room)?], range.clone()),
                ),
                (asked(4), source_answer::temporal_entities(&[])),
            ] {
                source.answer_when(request, answer).await?;
            }
            broker
                .registrations()
                .register(&numbered_rooms_at(&namespace, number, source.endpoint(at)?, None)?)
                .send()
                .await?;
        }
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker)
            .registration(&namespace.registration_id(1)?)
            .registration(&namespace.registration_id(2)?);
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(query)
                .entities([room.entity_type.as_str()])
                .dataset_ids([named.clone()])
                .build()?],
        )
        .await?;
        let reader = broker.with_accept(Accept::any());
        let captured = values(reader.on_snapshot(&snapshot_id).temporal(), &room.entity_type, "temperature", whole.clone()).await?;
        expect_that!(captured, eq(&[(room.id.clone(), vec![6, 5, 5])]), "{label}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
