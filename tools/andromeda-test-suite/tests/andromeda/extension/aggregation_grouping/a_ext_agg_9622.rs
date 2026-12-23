//! A String and a vocabulary term that read as one text key one group.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Room, WINDOW},
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: over a Room whose speeds are 10 at 07:00, 20 at 09:00 and 30 at 11:00 and whose zone is a String holding an IRI
/// from 06:00 and a `VocabProperty` of the same IRI, for which the `@context` has no term, from 10:00, Retrieve and Query
/// as `groupedValues` by zone answer the one group of that IRI: avg 20, max 30, totalCount 3 and distinctCount 3. A Query
/// that selects a second Room too, whose zone is the String alone, answers both Rooms so
/// Clause: 4.5.19, 4.5.20, 5.5.7, 6.18.3.2, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. An IRI without a term is answered as
/// it is, which is the text the String has, and the groups are the members of a JSON object, whose names are unique (IETF
/// RFC 8259 section 4)
#[gtest]
#[tokio::test]
async fn a_ext_agg_9622_a_string_and_a_vocabulary_term_that_read_alike_key_one_group() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (mixed, plain) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    let iri = format!("https://example.org/{namespace}/red");
    let text = format!(r#"{{"type": "Property", "value": "{iri}", "observedAt": "2026-11-06T06:00:00Z"}}"#);
    let term = format!(r#"{{"type": "VocabProperty", "vocab": "{iri}", "observedAt": "2026-11-06T10:00:00Z"}}"#);
    hold(&broker, &mixed, &format!(r#"{SPEEDS}, "zone": [{text}, {term}]"#)).await?;
    hold(&broker, &plain, &format!(r#"{SPEEDS}, "zone": [{text}]"#)).await?;
    let grouped = [
        WINDOW.as_slice(),
        &[
            ("attrs", "speed"),
            ("format", "groupedValues"),
            ("aggrMethods", "avg,max,totalCount,distinctCount"),
            ("aggrGroupBy", "zone"),
        ],
    ]
    .concat();
    let both = raw_temporal::query(&broker, &[&[("type", mixed.entity_type.as_str())], grouped.as_slice()].concat()).await?;
    let mut answers = vec![(both.clone(), "$[0]"), (both, "$[1]")];
    answers.extend(mixed.read(&broker, &grouped).await?);
    for (answer, answered) in answers {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}: {:?}", answer.body());
        for (method, value) in [("avg", 20), ("max", 30), ("totalCount", 3), ("distinctCount", 3)] {
            let groups = format!("{answered}.speed.{method}");
            expect_that!(answer.body(), json_count(&groups, 1), "{groups}");
            expect_that!(answer.body(), json_equals(&format!("{groups}['{iri}'][0][0]"), value), "{groups}");
        }
    }
    Ok(())
}
