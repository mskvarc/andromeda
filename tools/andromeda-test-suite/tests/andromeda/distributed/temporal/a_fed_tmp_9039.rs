//! A page names what it misses of an entity whose stored history does not read back, and leaves the rest to other pages.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    context_source::ContextSource,
    damaged_history::damage_instances_holding,
    eventually::retried,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    tenant_management::database_of,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::http::{
    ResponseHead,
    headers::{NgsiLdWarnings, WarningCode},
};

/// Pins: over a private tenant whose Rooms 1, 2 and 3 hold temperatures, those of Rooms 1 and 2 given a unit code no unit
/// has, and a source holding another part of Room 1, Query Temporal Evolution as `temporalValues` and as
/// `aggregatedValues` avg answers one Room a page: Room 1 with the source's 22 and one `NGSILD-Warning` of code 299 saying
/// the part of it stored here is left out, then Room 3 with one saying Room 2 is left out, and nothing after it
/// Clause: 5.7.4.4, 6.3.10, 6.3.17
/// Tenant: private (the subject is a damaged row of the tenant's database)
/// Recorded: Andromeda, not v1.9.1: no clause covers stored data the broker cannot read; clause 6.3.17 gives the header the
/// role of telling a client that data is missing
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9039_a_page_names_what_it_misses_of_an_entity_that_does_not_read_back() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let source = ContextSource::start().await?;
    let part = Room::of(&namespace, 1)?.evolution(&[Reading::new("temperature", 22, 9)])?;
    source
        .answer(Method::GET, "/a/ngsi-ld/v1/temporal/entities", source_answer::temporal_entities(&[part]))
        .await?;
    for (number, temperature) in [(1, 21), (2, 21), (3, 23)] {
        Room::of(&namespace, number)?
            .hold(&tenant, &[Reading::new("temperature", temperature, 8)])
            .await?;
    }
    tenant
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    // A recorded instance reaches the history table after the write is answered, and the two damaged ones share a value.
    let room_type = namespace.entity_type("Room")?;
    let mut listing = WINDOW.to_vec();
    listing.push(("type", room_type.as_str()));
    retried(async || {
        damage_instances_holding(BrokerRole::Durable, &database, 21).await?;
        let sound = raw_temporal::query(&tenant, &[listing.as_slice(), &[("local", "true")]].concat()).await?;
        verify_that!(sound.body(), json_count("$", 1))
    })
    .await?;
    let values = [("format", "temporalValues")];
    let averages = [("format", "aggregatedValues"), ("aggrMethods", "avg")];
    for (representation, member) in [(values.as_slice(), "values"), (averages.as_slice(), "avg")] {
        for (offset, answered, missing) in [
            ("0", Some((1, 22)), Some((1, "the part of the entity"))),
            ("1", Some((3, 23)), Some((2, "the stored entity"))),
            ("2", None, None),
        ] {
            let page = raw_temporal::query(&tenant, &[listing.as_slice(), representation, &[("limit", "1"), ("offset", offset)]].concat()).await?;
            expect_that!(page.status(), eq(StatusCode::OK), "{member} at {offset}");
            expect_that!(page.body(), json_count("$", usize::from(answered.is_some())), "{member} at {offset}");
            if let Some((number, temperature)) = answered {
                expect_that!(page.body(), json_equals("$[0].id", namespace.urn_text("Room", number)), "{member} at {offset}");
                expect_that!(
                    page.body(),
                    json_equals(&format!("$[0].temperature.{member}[0][0]"), temperature),
                    "{member} at {offset}"
                );
            }
            let warnings: Vec<(WarningCode, String)> = ResponseHead::new(page.headers().clone())
                .typed::<NgsiLdWarnings>()
                .into_valid()
                .iter()
                .flat_map(NgsiLdWarnings::iter)
                .map(|warning| (warning.code(), warning.text().to_string()))
                .collect();
            let expected: Vec<(WarningCode, String)> = missing
                .iter()
                .map(|(number, what)| {
                    (
                        WarningCode::MiscellaneousPersistentWarning,
                        format!("{what} {}", namespace.urn_text("Room", number)),
                    )
                })
                .collect();
            expect_that!(warnings, len(eq(expected.len())), "{member} at {offset}");
            for ((code, text), (expected_code, opening)) in warnings.iter().zip(&expected) {
                expect_that!(code, eq(expected_code), "{member} at {offset}");
                expect_that!(text, contains_substring(opening.as_str()), "{member} at {offset}");
            }
        }
    }
    Ok(())
}
