//! A String and a vocabulary term that read as one text key one group, whichever broker holds them.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    grouped_averages::expect_averages,
    namespace::Namespace,
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::{SPEEDS, answer_alone, hold, source},
};
use googletest::prelude::*;

/// Pins: over a Room whose speeds 10 at 07:00, 20 at 09:00 and 30 at 11:00 the broker holds, together with a zone that is
/// a String holding an IRI from 06:00, and whose zone a source holds as a `VocabProperty` of the same IRI, for which the
/// `@context` has no term, from 10:00, Retrieve and Query as `groupedValues` avg by zone answer 20 under that IRI alone
/// Clause: 4.5.19, 4.5.20, 5.5.7, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The groups are the members of a JSON
/// object, whose names are unique (IETF RFC 8259 section 4)
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9622_keys_of_two_brokers_that_read_alike_are_one_group() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = source().await?;
    let room = Room::of(&namespace, 1)?;
    let iri = format!("https://example.org/{namespace}/red");
    let text = format!(r#""zone": [{{"type": "Property", "value": "{iri}", "observedAt": "2026-11-06T06:00:00Z"}}]"#);
    let term = format!(r#""zone": [{{"type": "VocabProperty", "vocab": "{iri}", "observedAt": "2026-11-06T10:00:00Z"}}]"#);
    hold(&broker, &room, &format!("{SPEEDS}, {text}")).await?;
    answer_alone(&source, &room, "zone", &term).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    expect_averages(&broker, &room, "zone", &[(&iri, 20.0)]).await
}
